//! Windows restricted-token sandbox: per-workspace capability SID + ACL grant,
//! per-launch private desktop and temporary directory with a session SID, and
//! `CreateProcessAsUserW` with explicit stdio pipes.

mod winsec;

use std::{
    collections::HashMap,
    ffi::{OsString, c_void},
    io::{Read, Write},
    mem::size_of,
    os::windows::io::FromRawHandle,
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};

use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, HANDLE_FLAG_INHERIT, HLOCAL, LocalFree, WAIT_TIMEOUT},
    Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW,
    Storage::FileSystem::CreateFileW,
    System::{
        Pipes::CreatePipe,
        StationsAndDesktops::{CloseDesktop, CreateDesktopW, HDESK},
        Threading::{
            CREATE_UNICODE_ENVIRONMENT, CreateProcessAsUserW, GetExitCodeProcess, INFINITE,
            PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOW, TerminateProcess,
            WaitForSingleObject,
        },
    },
};

use crate::{SandboxMode, ShellError};
use winsec::{
    TokenGuard, grant_directory_write, random_sid_string, user_sid_string, workspace_capability_sid,
};

const DISABLE_MAX_PRIVILEGE: u32 = 0x01;
const LUA_TOKEN: u32 = 0x04;
const WRITE_RESTRICTED: u32 = 0x08;
const WAIT_OBJECT_0: u32 = 0;
const DETACHED_PROCESS: u32 = 0x0000_0008;
const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const GENERIC_EXECUTE: u32 = 0x2000_0000;
const FILE_SHARE_READ: u32 = 0x1;
const FILE_SHARE_WRITE: u32 = 0x2;
const OPEN_EXISTING: u32 = 3;
const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
const INVALID_HANDLE_VALUE: HANDLE = -1isize as HANDLE;
const MODIFY_MASK: u32 = 0x0013_01BF;
const OBJECT_INHERIT_ACE: u32 = 0x1;
const CONTAINER_INHERIT_ACE: u32 = 0x2;
const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;
const DESKTOP_ALL_ACCESS: u32 = 0x000F_01FF;
const DESKTOP_PARTICIPANT_ACCESS: u32 =
    DESKTOP_ALL_ACCESS & !(0x0004_0000 | 0x0008_0000 | 0x0001_0000);
const SE_FILE_OBJECT: i32 = 1;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn desktop_names() -> &'static Mutex<HashMap<usize, String>> {
    static NAMES: OnceLock<Mutex<HashMap<usize, String>>> = OnceLock::new();
    NAMES.get_or_init(|| Mutex::new(HashMap::new()))
}

type ChildIo = (
    Option<Box<dyn Write + Send>>,
    Option<Box<dyn Read + Send>>,
    Option<Box<dyn Read + Send>>,
);

pub(crate) struct SandboxedSpawn {
    pub child: WindowsChild,
    pub stdin: Option<Box<dyn Write + Send>>,
    pub stdout: Option<Box<dyn Read + Send>>,
    pub stderr: Option<Box<dyn Read + Send>>,
}

pub(crate) struct WindowsChild {
    process: HANDLE,
    pub pid: u32,
    desktop: Option<HDESK>,
    cleanup_dir: Option<PathBuf>,
}

// SAFETY: the handles are owned exclusively by this value and only used
// through &mut methods or Drop.
unsafe impl Send for WindowsChild {}

impl Drop for WindowsChild {
    fn drop(&mut self) {
        if !self.process.is_null() {
            // SAFETY: valid owned process handle.
            unsafe {
                CloseHandle(self.process);
            }
        }
        if let Some(desktop) = self.desktop.take()
            && !desktop.is_null()
        {
            // SAFETY: valid owned desktop handle, closed after the process ends.
            unsafe {
                CloseDesktop(desktop);
            }
        }
        if let Some(dir) = self.cleanup_dir.take() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

impl WindowsChild {
    pub(crate) fn try_wait(&mut self) -> std::io::Result<Option<i32>> {
        // SAFETY: valid process handle.
        let wait = unsafe { WaitForSingleObject(self.process, 0) };
        if wait == WAIT_TIMEOUT {
            return Ok(None);
        }
        if wait != WAIT_OBJECT_0 {
            return Err(std::io::Error::last_os_error());
        }
        self.exit_code().map(Some)
    }

    pub(crate) fn wait(&mut self) -> std::io::Result<i32> {
        // SAFETY: valid process handle.
        let wait = unsafe { WaitForSingleObject(self.process, INFINITE) };
        if wait != WAIT_OBJECT_0 {
            return Err(std::io::Error::last_os_error());
        }
        self.exit_code()
    }

    fn exit_code(&self) -> std::io::Result<i32> {
        let mut code = 0u32;
        // SAFETY: valid process handle and out pointer.
        if unsafe { GetExitCodeProcess(self.process, &mut code) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(code as i32)
    }

    pub(crate) fn kill(&mut self) {
        // SAFETY: valid process handle.
        unsafe {
            TerminateProcess(self.process, 1);
        }
    }
}

pub(crate) struct WindowsSpawnSpec<'a> {
    pub program: &'a Path,
    pub args: &'a [OsString],
    pub cwd: &'a Path,
    pub stdin_pipe: bool,
    pub stdout_pipe: bool,
    pub stderr_pipe: bool,
    pub mode: SandboxMode,
    pub workspace: &'a Path,
}

pub(crate) fn spawn(spec: &WindowsSpawnSpec<'_>) -> Result<SandboxedSpawn, ShellError> {
    let workspace = spec
        .workspace
        .canonicalize()
        .unwrap_or_else(|_| spec.workspace.to_path_buf());
    let workspace_cap = workspace_capability_sid(&workspace);
    let session_sid = random_sid_string();
    let temp_dir = create_temp_dir()?;
    let cleanup = TempCleanup(temp_dir.clone());
    if spec.mode == SandboxMode::WorkspaceWrite {
        grant_directory_write(&workspace, &workspace_cap)?;
        grant_directory_write(&temp_dir, &session_sid)?;
    }
    let env_block = make_env_block(&temp_dir, spec.mode);
    let token = TokenGuard::create(spec.mode, &workspace_cap, &session_sid)?;
    let desktop = PrivateDesktop::create(&session_sid)?;
    let result = launch(spec, token.0, &env_block, temp_dir, &desktop);
    match result {
        Ok((mut child, (stdin, stdout, stderr))) => {
            child.desktop = Some(desktop.0);
            child.cleanup_dir = Some(cleanup.0.clone());
            std::mem::forget(cleanup);
            Ok(SandboxedSpawn {
                child,
                stdin,
                stdout,
                stderr,
            })
        }
        Err(error) => {
            drop(desktop);
            Err(error)
        }
    }
}

struct TempCleanup(PathBuf);

impl Drop for TempCleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct PrivateDesktop(HDESK);

impl PrivateDesktop {
    fn create(session_sid: &str) -> Result<Self, ShellError> {
        let user_sid = user_sid_string()?;
        let sddl = format!(
            "D:P(A;;0x{DESKTOP_ALL_ACCESS:x};;;{user_sid})(A;;0x{DESKTOP_PARTICIPANT_ACCESS:x};;;{session_sid})"
        );
        let sddl_wide = wide(&sddl);
        let mut descriptor = null_mut();
        // SAFETY: valid SDDL string and out pointer.
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl_wide.as_ptr(),
                1,
                &mut descriptor,
                null_mut(),
            )
        };
        if ok == 0 {
            return Err(ShellError::Io(format!(
                "ConvertStringSecurityDescriptor failed: {}",
                std::io::Error::last_os_error()
            )));
        }
        let name = format!(
            "GraphiteSandboxDesktop-{}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        );
        let name_wide = wide(&name);
        let attributes = windows_sys::Win32::Security::SECURITY_ATTRIBUTES {
            nLength: size_of::<windows_sys::Win32::Security::SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        // SAFETY: valid name, attributes and descriptor.
        let desktop = unsafe {
            CreateDesktopW(
                name_wide.as_ptr(),
                null(),
                null_mut(),
                0,
                DESKTOP_ALL_ACCESS,
                &attributes,
            )
        };
        // SAFETY: descriptor allocated by ConvertStringSecurityDescriptor.
        unsafe {
            LocalFree(descriptor as HLOCAL);
        }
        if desktop.is_null() {
            return Err(ShellError::Io(format!(
                "CreateDesktopW failed: {}",
                std::io::Error::last_os_error()
            )));
        }
        // Keep the name alongside the handle in a thread-local side table not
        // needed: `launch` rebuilds the name via a clone stored in a static map.
        desktop_names()
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(desktop as usize, name);
        Ok(Self(desktop))
    }
}

impl Drop for PrivateDesktop {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: valid desktop handle.
            unsafe {
                CloseDesktop(self.0);
            }
            desktop_names()
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .remove(&(self.0 as usize));
        }
    }
}

fn desktop_name(desktop: HDESK) -> String {
    desktop_names()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(&(desktop as usize))
        .cloned()
        .unwrap_or_default()
}

fn launch(
    spec: &WindowsSpawnSpec<'_>,
    token: HANDLE,
    env_block: &[u16],
    temp_dir: PathBuf,
    desktop: &PrivateDesktop,
) -> Result<(WindowsChild, ChildIo), ShellError> {
    let inherit_sa = security_attributes(true);
    let (stdin_child, stdin_parent) = if spec.stdin_pipe {
        let (child, parent) = pipe_in(&inherit_sa)?;
        (child, Some(parent))
    } else {
        (open_nul(GENERIC_READ, &inherit_sa)?, None)
    };
    let (stdout_child, stdout_parent) = if spec.stdout_pipe {
        let (child, parent) = pipe_out(&inherit_sa)?;
        (child, Some(parent))
    } else {
        (open_nul(GENERIC_WRITE, &inherit_sa)?, None)
    };
    let (stderr_child, stderr_parent) = if spec.stderr_pipe {
        let (child, parent) = pipe_out(&inherit_sa)?;
        (child, Some(parent))
    } else {
        (open_nul(GENERIC_WRITE, &inherit_sa)?, None)
    };
    let mut argv: Vec<OsString> = Vec::with_capacity(spec.args.len() + 1);
    argv.push(spec.program.to_path_buf().into_os_string());
    argv.extend(spec.args.iter().cloned());
    let command_line = argv_to_command_line(&argv);
    let mut cmdline = wide(&command_line);
    let cwd_wide = wide(&spec.cwd.to_string_lossy());
    let desktop_wide = wide(&format!("WinSta0\\{}", desktop_name(desktop.0)));
    let mut startup: STARTUPINFOW = unsafe { std::mem::zeroed() };
    startup.cb = size_of::<STARTUPINFOW>() as u32;
    startup.lpDesktop = desktop_wide.as_ptr() as *mut u16;
    startup.dwFlags = STARTF_USESTDHANDLES;
    startup.hStdInput = stdin_child;
    startup.hStdOutput = stdout_child;
    startup.hStdError = stderr_child;
    let mut info: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: all pointers reference live values for the duration of the call.
    let ok = unsafe {
        CreateProcessAsUserW(
            token,
            null(),
            cmdline.as_mut_ptr(),
            null(),
            null(),
            1,
            DETACHED_PROCESS | CREATE_UNICODE_ENVIRONMENT,
            env_block.as_ptr() as *const c_void,
            cwd_wide.as_ptr(),
            &startup,
            &mut info,
        )
    };
    let error = if ok == 0 {
        Some(std::io::Error::last_os_error())
    } else {
        None
    };
    // SAFETY: close child-side handles; parent ends wrapped on success.
    unsafe {
        CloseHandle(stdin_child);
        CloseHandle(stdout_child);
        CloseHandle(stderr_child);
    }
    if let Some(error) = error {
        for handle in [stdin_parent, stdout_parent, stderr_parent]
            .into_iter()
            .flatten()
        {
            // SAFETY: closing created parent handles on failure.
            unsafe {
                CloseHandle(handle);
            }
        }
        let _ = std::fs::remove_dir_all(&temp_dir);
        return Err(ShellError::Spawn(format!(
            "CreateProcessAsUserW failed: {error}"
        )));
    }
    // SAFETY: thread handle no longer needed; process handle owned below.
    unsafe {
        CloseHandle(info.hThread);
    }
    let stdin = stdin_parent.map(|handle| {
        // SAFETY: parent write end owned here.
        let file = unsafe { std::fs::File::from_raw_handle(handle) };
        Box::new(file) as Box<dyn Write + Send>
    });
    let stdout = stdout_parent.map(|handle| {
        // SAFETY: parent read end owned here.
        let file = unsafe { std::fs::File::from_raw_handle(handle) };
        Box::new(file) as Box<dyn Read + Send>
    });
    let stderr = stderr_parent.map(|handle| {
        // SAFETY: parent read end owned here.
        let file = unsafe { std::fs::File::from_raw_handle(handle) };
        Box::new(file) as Box<dyn Read + Send>
    });
    Ok((
        WindowsChild {
            process: info.hProcess,
            pid: info.dwProcessId,
            desktop: None,
            cleanup_dir: None,
        },
        (stdin, stdout, stderr),
    ))
}

fn create_temp_dir() -> Result<PathBuf, ShellError> {
    let dir = std::env::temp_dir().join(format!(
        "graphite-sandbox-{}-{}",
        std::process::id(),
        NEXT_ID.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir)
        .map_err(|error| ShellError::Io(format!("cannot create sandbox temp dir: {error}")))?;
    Ok(dir)
}

fn make_env_block(temp_dir: &Path, mode: SandboxMode) -> Vec<u16> {
    let mut entries: Vec<(String, String)> = std::env::vars().collect();
    entries.retain(|(key, _)| {
        !key.eq_ignore_ascii_case("TEMP")
            && !key.eq_ignore_ascii_case("TMP")
            && !key.eq_ignore_ascii_case("TMPDIR")
    });
    let temp = temp_dir.to_string_lossy().into_owned();
    entries.push(("TEMP".into(), temp.clone()));
    entries.push(("TMP".into(), temp.clone()));
    entries.push(("TMPDIR".into(), temp));
    if mode == SandboxMode::ReadOnly {
        entries.push(("GIT_OPTIONAL_LOCKS".into(), "0".into()));
    }
    entries.sort_by(|left, right| {
        left.0
            .to_uppercase()
            .cmp(&right.0.to_uppercase())
            .then(left.0.cmp(&right.0))
    });
    entries.dedup_by(|left, right| left.0.eq_ignore_ascii_case(&right.0));
    let mut block: Vec<u16> = Vec::new();
    for (key, value) in entries {
        let mut entry = wide(&format!("{key}={value}"));
        entry.pop();
        block.extend_from_slice(&entry);
        block.push(0);
    }
    block.push(0);
    block
}

fn security_attributes(inherit: bool) -> windows_sys::Win32::Security::SECURITY_ATTRIBUTES {
    windows_sys::Win32::Security::SECURITY_ATTRIBUTES {
        nLength: size_of::<windows_sys::Win32::Security::SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: null_mut(),
        bInheritHandle: i32::from(inherit),
    }
}

fn pipe_in(
    inherit_sa: &windows_sys::Win32::Security::SECURITY_ATTRIBUTES,
) -> Result<(HANDLE, HANDLE), ShellError> {
    let mut read: HANDLE = null_mut();
    let mut write: HANDLE = null_mut();
    // SAFETY: valid out pointers; child read end inheritable.
    if unsafe { CreatePipe(&mut read, &mut write, inherit_sa, 0) } == 0 {
        return Err(ShellError::Io(format!(
            "CreatePipe failed: {}",
            std::io::Error::last_os_error()
        )));
    }
    // SAFETY: parent write end must not be inherited.
    if unsafe {
        windows_sys::Win32::Foundation::SetHandleInformation(write, HANDLE_FLAG_INHERIT, 0)
    } == 0
    {
        // SAFETY: close on failure.
        unsafe {
            CloseHandle(read);
            CloseHandle(write);
        }
        return Err(ShellError::Io("SetHandleInformation failed".into()));
    }
    Ok((read, write))
}

fn pipe_out(
    inherit_sa: &windows_sys::Win32::Security::SECURITY_ATTRIBUTES,
) -> Result<(HANDLE, HANDLE), ShellError> {
    let mut read: HANDLE = null_mut();
    let mut write: HANDLE = null_mut();
    // SAFETY: valid out pointers; child write end inheritable.
    if unsafe { CreatePipe(&mut read, &mut write, inherit_sa, 0) } == 0 {
        return Err(ShellError::Io(format!(
            "CreatePipe failed: {}",
            std::io::Error::last_os_error()
        )));
    }
    // SAFETY: parent read end must not be inherited.
    if unsafe { windows_sys::Win32::Foundation::SetHandleInformation(read, HANDLE_FLAG_INHERIT, 0) }
        == 0
    {
        // SAFETY: close on failure.
        unsafe {
            CloseHandle(read);
            CloseHandle(write);
        }
        return Err(ShellError::Io("SetHandleInformation failed".into()));
    }
    Ok((write, read))
}

fn open_nul(
    access: u32,
    inherit_sa: &windows_sys::Win32::Security::SECURITY_ATTRIBUTES,
) -> Result<HANDLE, ShellError> {
    let name = wide("NUL");
    // SAFETY: valid name and attributes.
    let handle = unsafe {
        CreateFileW(
            name.as_ptr(),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            inherit_sa,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE || handle.is_null() {
        return Err(ShellError::Io(format!(
            "CreateFileW(NUL) failed: {}",
            std::io::Error::last_os_error()
        )));
    }
    Ok(handle)
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

fn argv_to_command_line(argv: &[OsString]) -> String {
    argv.iter()
        .map(|arg| quote_arg(&arg.to_string_lossy()))
        .collect::<Vec<_>>()
        .join(" ")
}

fn quote_arg(arg: &str) -> String {
    let needs_quotes = arg.is_empty()
        || arg
            .chars()
            .any(|ch| matches!(ch, ' ' | '\t' | '\n' | '\r' | '"'));
    if !needs_quotes {
        return arg.to_owned();
    }
    let mut quoted = String::from("\"");
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                quoted.push_str(&"\\".repeat(backslashes * 2 + 1));
                quoted.push('"');
                backslashes = 0;
            }
            _ => {
                quoted.push_str(&"\\".repeat(backslashes));
                quoted.push(ch);
                backslashes = 0;
            }
        }
    }
    quoted.push_str(&"\\".repeat(backslashes * 2));
    quoted.push('"');
    quoted
}
