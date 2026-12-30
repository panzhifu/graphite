/**
 * Pi Task Notify
 *
 * Sends a desktop notification when a Pi run settles, i.e. when the agent is
 * done and waiting for input. Shows the project, session, duration and a
 * preview of the last assistant reply.
 *
 * - Windows: Windows Runtime toast via powershell.exe; clicking the toast (or
 *   its "回到终端" action) activates the terminal window that owns this run
 *   through a per-user `pi-task-notify://` protocol handler. The handler is a
 *   `wscript.exe` launcher that starts the focus helper hidden, so no console
 *   window appears when the toast is clicked.
 * - Kitty: OSC 99
 * - Other terminals: OSC 777
 *
 * Commands:
 *   /task-notify            show status
 *   /task-notify on|off     enable or disable notifications (persisted)
 *   /task-notify test       send a test notification
 */

import { execFile, execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { basename, dirname, join } from "node:path";

import type { ExtensionAPI, ExtensionContext } from "@earendil-works/pi-coding-agent";

const CONFIG_DIR = join(homedir(), ".pi", "agent");
const CONFIG_PATH = join(CONFIG_DIR, "pi-task-notify.json");
const FOCUS_SCRIPT_PATH = join(CONFIG_DIR, "pi-task-notify-focus.ps1");
const FOCUS_LAUNCHER_PATH = join(CONFIG_DIR, "pi-task-notify-focus.vbs");
const FOCUS_PROTOCOL = "pi-task-notify";
const PREVIEW_LIMIT = 120;

function windowsPaths(): { powershell: string; wscript: string } {
	const systemRoot = process.env.SystemRoot ?? "C:\\Windows";
	return {
		powershell: join(systemRoot, "System32", "WindowsPowerShell", "v1.0", "powershell.exe"),
		wscript: join(systemRoot, "System32", "wscript.exe"),
	};
}

interface NotifyConfig {
	enabled: boolean;
}

function loadConfig(): NotifyConfig {
	let enabled = process.env.PI_TASK_NOTIFY?.toLowerCase() !== "off";
	try {
		const raw = readFileSync(CONFIG_PATH, "utf8");
		const parsed = JSON.parse(raw) as Partial<NotifyConfig>;
		if (typeof parsed.enabled === "boolean") enabled = parsed.enabled;
	} catch {
		// Missing or unreadable config keeps the default.
	}
	return { enabled };
}

function saveConfig(config: NotifyConfig): void {
	try {
		writeFileSync(CONFIG_PATH, `${JSON.stringify(config, null, 2)}\n`, "utf8");
	} catch {
		// A read-only config dir must not break notifications for this session.
	}
}

function formatDuration(ms: number): string {
	const totalSeconds = Math.max(0, Math.round(ms / 1000));
	if (totalSeconds < 60) return `${totalSeconds}s`;
	const minutes = Math.floor(totalSeconds / 60);
	const seconds = totalSeconds % 60;
	return `${minutes}m${String(seconds).padStart(2, "0")}s`;
}

function oneLine(text: string, limit: number): string {
	const collapsed = text.replace(/\s+/g, " ").trim();
	const chars = Array.from(collapsed);
	if (chars.length <= limit) return collapsed;
	return `${chars.slice(0, limit - 1).join("")}…`;
}

let windowsFocusReady: boolean | null = null;

function focusScript(): string {
	return String.raw`param([string]$Uri = "")

$ErrorActionPreference = "SilentlyContinue"

Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;

public static class PiTaskNotifyFocus
{
    private delegate bool EnumWindowsProc(IntPtr hWnd, IntPtr lParam);

    [DllImport("user32.dll")] private static extern bool IsWindow(IntPtr hWnd);
    [DllImport("user32.dll")] private static extern bool IsWindowVisible(IntPtr hWnd);
    [DllImport("user32.dll")] private static extern bool IsIconic(IntPtr hWnd);
    [DllImport("user32.dll")] private static extern bool ShowWindowAsync(IntPtr hWnd, int nCmdShow);
    [DllImport("user32.dll")] private static extern bool SetForegroundWindow(IntPtr hWnd);
    [DllImport("user32.dll")] private static extern bool BringWindowToTop(IntPtr hWnd);
    [DllImport("user32.dll")] private static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint processId);
    [DllImport("user32.dll")] private static extern bool AttachThreadInput(uint idAttach, uint idAttachTo, bool fAttach);
    [DllImport("user32.dll")] private static extern bool EnumWindows(EnumWindowsProc callback, IntPtr lParam);
    [DllImport("user32.dll")] private static extern void keybd_event(byte bVk, byte bScan, uint dwFlags, UIntPtr dwExtraInfo);
    [DllImport("user32.dll")] private static extern void SwitchToThisWindow(IntPtr hWnd, bool fAltTab);
    [DllImport("user32.dll")] private static extern bool SetWindowPos(IntPtr hWnd, IntPtr hWndInsertAfter, int X, int Y, int cx, int cy, uint uFlags);
    [DllImport("kernel32.dll")] private static extern uint GetCurrentThreadId();

    private const uint SWP_NOSIZE = 0x0001;
    private const uint SWP_NOMOVE = 0x0002;
    private const uint SWP_SHOWWINDOW = 0x0040;
    private const byte VK_MENU = 0x12;
    private const uint KEYEVENTF_KEYUP = 0x0002;

    public static long FindWindowForPid(int pid)
    {
        long found = 0;
        EnumWindows(delegate(IntPtr hWnd, IntPtr lParam)
        {
            uint windowPid;
            GetWindowThreadProcessId(hWnd, out windowPid);
            if ((int)windowPid == pid && IsWindowVisible(hWnd))
            {
                found = hWnd.ToInt64();
                return false;
            }
            return true;
        }, IntPtr.Zero);
        return found;
    }

    public static bool Activate(long value)
    {
        if (value == 0) return false;
        IntPtr hwnd = new IntPtr(value);
        if (!IsWindow(hwnd)) return false;
        if (IsIconic(hwnd)) ShowWindowAsync(hwnd, 9);
        else ShowWindowAsync(hwnd, 5);
        if (GetForegroundWindow() == hwnd) return true;

        bool ok = ForceForeground(hwnd);
        if (!ok)
        {
            keybd_event(VK_MENU, 0, 0, UIntPtr.Zero);
            keybd_event(VK_MENU, 0, KEYEVENTF_KEYUP, UIntPtr.Zero);
            ok = ForceForeground(hwnd);
        }
        if (!ok)
        {
            SwitchToThisWindow(hwnd, true);
            ok = GetForegroundWindow() == hwnd;
        }
        return ok;
    }

    private static bool ForceForeground(IntPtr hwnd)
    {
        IntPtr foreground = GetForegroundWindow();
        uint foregroundPid;
        uint foregroundThread = GetWindowThreadProcessId(foreground, out foregroundPid);
        uint currentThread = GetCurrentThreadId();
        AttachThreadInput(currentThread, foregroundThread, true);
        BringWindowToTop(hwnd);
        SetWindowPos(hwnd, IntPtr.Zero, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW);
        bool ok = SetForegroundWindow(hwnd);
        AttachThreadInput(currentThread, foregroundThread, false);
        return ok && GetForegroundWindow() == hwnd;
    }
}
"@

$hwndValue = 0L
$targetPid = 0
if ($Uri -match "hwnd=(\d+)") { $hwndValue = [long]$Matches[1] }
if ($Uri -match "pid=(\d+)") { $targetPid = [int]$Matches[1] }

$activated = $false
if ($hwndValue -ne 0) { $activated = [PiTaskNotifyFocus]::Activate($hwndValue) }
if (-not $activated -and $targetPid -gt 0) {
    $windowHandle = [PiTaskNotifyFocus]::FindWindowForPid($targetPid)
    if ($windowHandle -ne 0) { $activated = [PiTaskNotifyFocus]::Activate($windowHandle) }
}
if (-not $activated -and $targetPid -gt 0) {
    $target = Get-Process -Id $targetPid -ErrorAction SilentlyContinue
    if ($target -and $target.MainWindowHandle -ne 0) {
        $activated = [PiTaskNotifyFocus]::Activate([long]$target.MainWindowHandle)
    }
}
if (-not $activated -and $targetPid -gt 0) {
    try {
        $shell = New-Object -ComObject WScript.Shell
        $activated = [bool]$shell.AppActivate($targetPid)
    } catch {}
}
if ($activated) { exit 0 }
exit 1
`;
}

function vbsString(value: string): string {
	return `"${value.replace(/"/g, '""')}"`;
}

function focusLauncherScript(powershell: string): string {
	return [
		"Option Explicit",
		"Dim sh, ps, helper, uri, command",
		'Set sh = CreateObject("WScript.Shell")',
		"If WScript.Arguments.Count = 0 Then WScript.Quit 0",
		"uri = WScript.Arguments(0)",
		`ps = ${vbsString(powershell)}`,
		`helper = ${vbsString(FOCUS_SCRIPT_PATH)}`,
		'command = Chr(34) & ps & Chr(34) & " -NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -File " & Chr(34) & helper & Chr(34) & " " & Chr(34) & uri & Chr(34)',
		"sh.Run command, 0, False",
		"",
	].join("\r\n");
}

function registerWindowsFocusIntegration(): boolean {
	if (process.platform !== "win32") return false;
	if (windowsFocusReady !== null) return windowsFocusReady;
	try {
		mkdirSync(dirname(FOCUS_SCRIPT_PATH), { recursive: true });
		writeFileSync(FOCUS_SCRIPT_PATH, focusScript(), "utf8");
		const { powershell, wscript } = windowsPaths();
		let command: string;
		if (existsSync(wscript)) {
			writeFileSync(FOCUS_LAUNCHER_PATH, focusLauncherScript(powershell), "utf8");
			command = `"${wscript}" //nologo "${FOCUS_LAUNCHER_PATH}" "%1"`;
		} else {
			command = `"${powershell}" -NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -File "${FOCUS_SCRIPT_PATH}" "%1"`;
		}
		const key = `HKCU\\Software\\Classes\\${FOCUS_PROTOCOL}`;
		const reg = (args: string[]) => {
			execFileSync("reg.exe", args, { windowsHide: true, timeout: 5000, stdio: "ignore" });
		};
		reg(["add", key, "/ve", "/d", "URL:Pi Task Notify Focus", "/f"]);
		reg(["add", key, "/v", "URL Protocol", "/d", "", "/f"]);
		reg(["add", `${key}\\shell\\open\\command`, "/ve", "/d", command, "/f"]);
		windowsFocusReady = true;
	} catch {
		windowsFocusReady = false;
	}
	return windowsFocusReady;
}

function windowsToastScript(): string {
	return [
		"$ErrorActionPreference = 'Stop'",
		"[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] > $null",
		"$windowByPid = @{}",
		"Get-Process | Where-Object { $_.MainWindowHandle -ne 0 } | ForEach-Object { $windowByPid[[int]$_.Id] = [long]$_.MainWindowHandle }",
		"$parents = @{}",
		"Get-CimInstance Win32_Process | ForEach-Object { $parents[[int]$_.ProcessId] = [int]$_.ParentProcessId }",
		"$probe = $PID",
		"$targetHwnd = 0",
		"$targetPid = 0",
		"for ($i = 0; $i -lt 16 -and $parents.ContainsKey($probe); $i++) { if ($windowByPid.ContainsKey($probe)) { $targetHwnd = $windowByPid[$probe]; $targetPid = $probe; break }; $next = $parents[$probe]; if ($next -le 0 -or $next -eq $probe) { break }; $probe = $next }",
		"$xml = [Windows.UI.Notifications.ToastNotificationManager]::GetTemplateContent([Windows.UI.Notifications.ToastTemplateType]::ToastText02)",
		"$texts = $xml.GetElementsByTagName('text')",
		"$texts.Item(0).AppendChild($xml.CreateTextNode($env:PI_NOTIFY_TITLE)) > $null",
		"$texts.Item(1).AppendChild($xml.CreateTextNode($env:PI_NOTIFY_BODY)) > $null",
		"if ($targetHwnd -ne 0) { $launch = 'pi-task-notify://focus?hwnd=' + $targetHwnd + '&pid=' + $targetPid; $root = $xml.DocumentElement; $root.SetAttribute('activationType', 'protocol'); $root.SetAttribute('launch', $launch); $actions = $xml.CreateElement('actions'); $action = $xml.CreateElement('action'); $action.SetAttribute('content', '回到终端'); $action.SetAttribute('activationType', 'protocol'); $action.SetAttribute('arguments', $launch); $actions.AppendChild($action) > $null; $root.AppendChild($actions) > $null }",
		"$toast = [Windows.UI.Notifications.ToastNotification]::new($xml)",
		"[Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('Pi').Show($toast)",
	].join("; ");
}

function notifyWindows(title: string, body: string): void {
	registerWindowsFocusIntegration();
	const script = Buffer.from(windowsToastScript(), "utf16le").toString("base64");
	execFile(
		"powershell.exe",
		["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-EncodedCommand", script],
		{
			windowsHide: true,
			timeout: 20_000,
			env: { ...process.env, PI_NOTIFY_TITLE: title, PI_NOTIFY_BODY: body },
		},
		(error) => {
			if (error) process.stdout.write("\x07");
		},
	);
}

function notifyOSC(title: string, body: string): void {
	if (process.env.KITTY_WINDOW_ID) {
		process.stdout.write(`\x1b]99;i=1:d=0;${title}\x1b\\`);
		process.stdout.write(`\x1b]99;i=1:p=body;${body}\x1b\\`);
		return;
	}
	process.stdout.write(`\x1b]777;notify;${title};${body}\x07`);
}

function notify(title: string, body: string): void {
	if (process.platform === "win32") {
		notifyWindows(title, body);
		return;
	}
	notifyOSC(title, body);
}

interface RunState {
	startedAt: number | null;
	lastReply: string;
}

function assistantText(message: unknown): string {
	if (!message || typeof message !== "object") return "";
	const { role, content } = message as { role?: string; content?: unknown };
	if (role !== "assistant" || !Array.isArray(content)) return "";
	return content
		.filter(
			(block): block is { type: string; text?: string } => !!block && typeof block === "object",
		)
		.filter((block) => block.type === "text" && typeof block.text === "string")
		.map((block) => block.text as string)
		.join("\n");
}

function completionBody(state: RunState, ctx: ExtensionContext): string {
	const lines: string[] = [];
	const parts: string[] = [basename(ctx.cwd) || ctx.cwd];
	if (state.startedAt !== null) parts.push(formatDuration(Date.now() - state.startedAt));
	const sessionName = ctx.sessionManager.getSessionName();
	if (sessionName) parts.push(sessionName);
	lines.push(parts.join(" · "));
	if (state.lastReply) lines.push(oneLine(state.lastReply, PREVIEW_LIMIT));
	return lines.join("\n");
}

export default function (pi: ExtensionAPI) {
	const config = loadConfig();
	const state: RunState = { startedAt: null, lastReply: "" };

	pi.on("agent_start", async () => {
		state.startedAt = Date.now();
		state.lastReply = "";
	});

	pi.on("turn_end", async (event) => {
		const text = assistantText(event.message);
		if (text.trim()) state.lastReply = text;
	});

	pi.on("agent_settled", async (event, ctx) => {
		// Reset the run tracker even when notifications are disabled.
		const settled = { ...state };
		state.startedAt = null;
		state.lastReply = "";
		if (!config.enabled || process.env.PI_TASK_NOTIFY?.toLowerCase() === "off") return;
		const title = event.aborted ? "Pi · 已中止" : "Pi · 任务完成";
		notify(title, completionBody(settled, ctx));
	});

	pi.registerCommand("task-notify", {
		description: "任务完成通知：on | off | test | status",
		handler: async (args, ctx) => {
			const action = args.trim().toLowerCase();
			switch (action) {
				case "on":
					config.enabled = true;
					saveConfig(config);
					ctx.ui.notify("任务完成通知已开启", "info");
					break;
				case "off":
					config.enabled = false;
					saveConfig(config);
					ctx.ui.notify("任务完成通知已关闭", "info");
					break;
				case "test":
					notify("Pi · 通知测试", `${basename(ctx.cwd)} · 任务完成时会像这样通知你`);
					ctx.ui.notify("已发送测试通知（Windows 下点击通知可回到终端）", "info");
					break;
				case "":
				case "status":
					ctx.ui.notify(`任务完成通知：${config.enabled ? "已开启" : "已关闭"}`, "info");
					break;
				default:
					ctx.ui.notify("用法：/task-notify [on|off|test|status]", "warning");
			}
		},
	});
}
