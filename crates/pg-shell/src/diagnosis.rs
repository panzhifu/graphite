//! Failure classification for shell output text.
//!
//! Turns recurring environment failures (sandbox restrictions, blocked
//! network) into structured facts with a short hint so an agent stops
//! retrying with different arguments and reports the real cause instead.

/// A classified environment or policy failure found in command output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Diagnosis {
    /// Stable machine-readable kind (`sandbox-tls`, `sandbox-shell`,
    /// `sandbox-denied`, `network`, `policy-denied`).
    pub kind: &'static str,
    /// Short user/agent-facing explanation and next action.
    pub hint: &'static str,
}

const SANDBOX_TLS_HINT: &str = "Windows Schannel 在当前受限令牌沙箱中不可用（不是命令写错）。不要更换 credential.helper、sslBackend 或写临时脚本反复重试；改用应用内 GitHub/项目工具，或向用户说明限制。";
const SANDBOX_SHELL_HINT: &str = "MSYS/Cygwin 子进程（sh/bash）在当前沙箱令牌下无法创建共享内存，git 凭据助手无法运行。不要在沙箱里继续尝试 git push；改用 gh api 等可用路径，或向用户说明限制。";
const SANDBOX_DENIED_HINT: &str =
    "命令被沙箱文件策略拒绝（只允许写工作区）。不要换路径或换命令重试；说明需要用户调整沙箱模式。";
const NETWORK_HINT: &str = "无法连接远端（网络或代理不可达）。重试不超过 1 次；确认网络/代理后仍失败就停下说明原因，不要反复更换参数或凭据方式。";
const POLICY_DENIED_HINT: &str = "命令被 shell 策略确定性拒绝。不要变换写法绕过；向用户说明原因。";

/// Classify known environment failures in a shell output. Returns `None` when
/// the text does not match a known signature.
pub fn diagnose_failure(text: &str) -> Option<Diagnosis> {
    if text.contains("SEC_E_NO_CREDENTIALS") || text.contains("AcquireCredentialsHandle failed") {
        return Some(Diagnosis {
            kind: "sandbox-tls",
            hint: SANDBOX_TLS_HINT,
        });
    }
    if text.contains("CreateFileMapping") && text.contains("Win32 error 5") {
        return Some(Diagnosis {
            kind: "sandbox-shell",
            hint: SANDBOX_SHELL_HINT,
        });
    }
    if text.contains("SHELL_POLICY_DENIED") {
        return Some(Diagnosis {
            kind: "policy-denied",
            hint: POLICY_DENIED_HINT,
        });
    }
    if text.contains("sandbox: file access denied")
        || text.contains("read-only sandbox mode only allows")
    {
        return Some(Diagnosis {
            kind: "sandbox-denied",
            hint: SANDBOX_DENIED_HINT,
        });
    }
    if text.contains("Failed to connect")
        || text.contains("Could not connect")
        || text.contains("Connection timed out")
        || text.contains("Connection refused")
        || text.contains("Could not resolve host")
        || text.contains("Operation timed out")
        || text.contains("schannel: failed to receive handshake")
    {
        return Some(Diagnosis {
            kind: "network",
            hint: NETWORK_HINT,
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_sandbox_tls_and_msys_failures() {
        let tls = diagnose_failure(
            "fatal: unable to access 'https://github.com/x.git/': schannel: AcquireCredentialsHandle failed: SEC_E_NO_CREDENTIALS (0x8009030e)",
        )
        .unwrap();
        assert_eq!(tls.kind, "sandbox-tls");
        let msys = diagnose_failure(
            "0 [main] sh: *** fatal error - CreateFileMapping S-1-5-21.1, Win32 error 5. Terminating.",
        )
        .unwrap();
        assert_eq!(msys.kind, "sandbox-shell");
    }

    #[test]
    fn classifies_network_policy_and_ignores_plain_errors() {
        let network =
            diagnose_failure("Failed to connect to github.com port 443 after 21087 ms").unwrap();
        assert_eq!(network.kind, "network");
        assert_eq!(
            diagnose_failure("SHELL_POLICY_DENIED: command denied by shell policy")
                .unwrap()
                .kind,
            "policy-denied"
        );
        assert_eq!(
            diagnose_failure("[sandbox: file access denied under workspace-write mode]")
                .unwrap()
                .kind,
            "sandbox-denied"
        );
        assert!(diagnose_failure("fatal: not a git repository").is_none());
    }
}
