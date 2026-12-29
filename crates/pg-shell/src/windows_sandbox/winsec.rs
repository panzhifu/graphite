//! Windows security helpers: SIDs, restricted token and file ACL grants.

use std::{
    ffi::c_void,
    mem::size_of,
    path::Path,
    ptr::{null, null_mut},
    sync::atomic::Ordering,
};

use crate::{SandboxMode, ShellError};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree},
    Security::{
        ACL, AdjustTokenPrivileges,
        Authorization::{
            ConvertStringSidToSidW, EXPLICIT_ACCESS_W, GRANT_ACCESS, SetEntriesInAclW,
            TRUSTEE_IS_SID, TRUSTEE_IS_UNKNOWN, TRUSTEE_W,
        },
        CreateRestrictedToken, GetTokenInformation, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED,
        SID_AND_ATTRIBUTES, SetTokenInformation, TOKEN_ADJUST_DEFAULT, TOKEN_ADJUST_PRIVILEGES,
        TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE, TOKEN_MANDATORY_LABEL, TOKEN_PRIVILEGES,
        TOKEN_QUERY, TokenDefaultDacl, TokenGroups, TokenIntegrityLevel,
    },
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

use super::{DISABLE_MAX_PRIVILEGE, NEXT_ID, WRITE_RESTRICTED, wide};

mod acl;
pub(super) use acl::grant_directory_write;

const SE_GROUP_INTEGRITY: u32 = 0x20;
pub(super) const EVERYONE_SID: &str = "S-1-1-0";
pub(super) const LOW_INTEGRITY_SID: &str = "S-1-16-4096";

pub(super) struct TokenGuard(pub(super) HANDLE);

impl Drop for TokenGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: valid owned token handle.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

impl TokenGuard {
    pub(super) fn create(
        mode: SandboxMode,
        workspace_cap: &str,
        session_sid: &str,
    ) -> Result<Self, ShellError> {
        let mut base: HANDLE = null_mut();
        // SAFETY: current process pseudo-handle and valid out pointer.
        let ok = unsafe {
            OpenProcessToken(
                GetCurrentProcess(),
                TOKEN_DUPLICATE
                    | TOKEN_QUERY
                    | TOKEN_ASSIGN_PRIMARY
                    | TOKEN_ADJUST_PRIVILEGES
                    | TOKEN_ADJUST_DEFAULT,
                &mut base,
            )
        };
        if ok == 0 {
            return Err(ShellError::Io(format!(
                "OpenProcessToken failed: {}",
                std::io::Error::last_os_error()
            )));
        }
        let logon_sid = logon_sid_bytes(base)?;
        let workspace = OwnedSid::from_string(workspace_cap)?;
        let session = OwnedSid::from_string(session_sid)?;
        let everyone = OwnedSid::from_string(EVERYONE_SID)?;
        let low_label = OwnedSid::from_string(LOW_INTEGRITY_SID)?;
        let mut entries: Vec<SID_AND_ATTRIBUTES> = Vec::new();
        if mode == SandboxMode::WorkspaceWrite {
            entries.push(SID_AND_ATTRIBUTES {
                Sid: workspace.0,
                Attributes: 0,
            });
            entries.push(SID_AND_ATTRIBUTES {
                Sid: session.0,
                Attributes: 0,
            });
        }
        entries.push(SID_AND_ATTRIBUTES {
            Sid: logon_sid.as_ptr() as *mut c_void,
            Attributes: 0,
        });
        entries.push(SID_AND_ATTRIBUTES {
            Sid: everyone.0,
            Attributes: 0,
        });
        let mut new_token: HANDLE = null_mut();
        // SAFETY: valid base token, SID entries and out pointer. WRITE_RESTRICTED
        // intersects write checks only, so reads stay available; no LUA_TOKEN
        // keeps the caller's group SIDs and lets admin-owned tooling spawn.
        let ok = unsafe {
            CreateRestrictedToken(
                base,
                DISABLE_MAX_PRIVILEGE | WRITE_RESTRICTED,
                0,
                null(),
                0,
                null(),
                entries.len() as u32,
                entries.as_ptr(),
                &mut new_token,
            )
        };
        // SAFETY: base token handle owned; close after token creation.
        unsafe {
            CloseHandle(base);
        }
        if ok == 0 {
            return Err(ShellError::Io(format!(
                "CreateRestrictedToken failed: {}",
                std::io::Error::last_os_error()
            )));
        }
        let guard = Self(new_token);
        enable_bypass_traverse(guard.0)?;
        restrict_token_integrity(guard.0, low_label.0)?;
        merge_default_dacl(guard.0, logon_sid.as_ptr() as *mut c_void)?;
        Ok(guard)
    }
}

pub(super) struct OwnedSid(pub(super) *mut c_void);

impl OwnedSid {
    pub(super) fn from_string(value: &str) -> Result<Self, ShellError> {
        let wide = wide(value);
        let mut sid: *mut c_void = null_mut();
        // SAFETY: valid string SID and out pointer.
        if unsafe { ConvertStringSidToSidW(wide.as_ptr(), &mut sid) } == 0 {
            return Err(ShellError::Io(format!(
                "ConvertStringSidToSidW failed: {}",
                std::io::Error::last_os_error()
            )));
        }
        Ok(Self(sid))
    }
}

impl Drop for OwnedSid {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: SID allocated by ConvertStringSidToSidW.
            unsafe {
                LocalFree(self.0 as HLOCAL);
            }
        }
    }
}

/// Lower the token to Low integrity so the mandatory labels on granted roots
/// are authoritative and writes to other Medium-integrity locations are denied
/// by the kernel, including deletes through a parent's FILE_DELETE_CHILD.
fn restrict_token_integrity(token: HANDLE, low_label_sid: *mut c_void) -> Result<(), ShellError> {
    let info = TOKEN_MANDATORY_LABEL {
        Label: SID_AND_ATTRIBUTES {
            Sid: low_label_sid,
            Attributes: SE_GROUP_INTEGRITY,
        },
    };
    // SAFETY: valid token and TOKEN_MANDATORY_LABEL pointer.
    let ok = unsafe {
        SetTokenInformation(
            token,
            TokenIntegrityLevel,
            &info as *const _ as *const c_void,
            size_of::<TOKEN_MANDATORY_LABEL>() as u32,
        )
    };
    if ok == 0 {
        return Err(ShellError::Io(format!(
            "SetTokenInformation(TokenIntegrityLevel) failed: {}",
            std::io::Error::last_os_error()
        )));
    }
    Ok(())
}

fn enable_bypass_traverse(token: HANDLE) -> Result<(), ShellError> {
    let name = wide("SeChangeNotifyPrivilege");
    let mut luid = windows_sys::Win32::Foundation::LUID {
        LowPart: 0,
        HighPart: 0,
    };
    // SAFETY: valid privilege name and out pointer.
    if unsafe { LookupPrivilegeValueW(null(), name.as_ptr(), &mut luid) } == 0 {
        return Err(ShellError::Io(format!(
            "LookupPrivilegeValueW failed: {}",
            std::io::Error::last_os_error()
        )));
    }
    let privileges = TOKEN_PRIVILEGES {
        PrivilegeCount: 1,
        Privileges: [windows_sys::Win32::Security::LUID_AND_ATTRIBUTES {
            Luid: luid,
            Attributes: SE_PRIVILEGE_ENABLED,
        }],
    };
    // SAFETY: valid token and TOKEN_PRIVILEGES pointer.
    let ok = unsafe { AdjustTokenPrivileges(token, 0, &privileges, 0, null_mut(), null_mut()) };
    if ok == 0 || std::io::Error::last_os_error().raw_os_error().unwrap_or(0) != 0 {
        return Err(ShellError::Io(format!(
            "AdjustTokenPrivileges failed: {}",
            std::io::Error::last_os_error()
        )));
    }
    Ok(())
}

#[repr(C)]
struct TokenDefaultDaclInfo {
    default_dacl: *mut ACL,
}

/// Merge a full-access ACE for the logon SID into the restricted token's
/// default DACL. New kernel objects (pipes, console objects) created by the
/// child need a restricting SID in their DACL; with limited rights or without
/// the logon SID, GUI-parent launches fail during console/DLL initialization
/// with 0xC0000142.
fn merge_default_dacl(token: HANDLE, sid: *mut c_void) -> Result<(), ShellError> {
    let mut needed = 0u32;
    // SAFETY: size query on a valid token.
    unsafe {
        GetTokenInformation(token, TokenDefaultDacl, null_mut(), 0, &mut needed);
    }
    let mut buffer = vec![0u8; needed as usize];
    let current = if needed == 0 {
        null_mut()
    } else {
        // SAFETY: buffer sized by the previous query.
        let ok = unsafe {
            GetTokenInformation(
                token,
                TokenDefaultDacl,
                buffer.as_mut_ptr() as *mut c_void,
                needed,
                &mut needed,
            )
        };
        if ok == 0 {
            return Err(ShellError::Io(format!(
                "GetTokenInformation(TokenDefaultDacl) failed: {}",
                std::io::Error::last_os_error()
            )));
        }
        // SAFETY: buffer contains a TOKEN_DEFAULT_DACL structure and stays alive
        // until SetEntriesInAclW finishes reading it.
        unsafe {
            std::ptr::read_unaligned(buffer.as_ptr().cast::<TokenDefaultDaclInfo>()).default_dacl
        }
    };
    let entry = EXPLICIT_ACCESS_W {
        grfAccessPermissions: 0x001F_01FF,
        grfAccessMode: GRANT_ACCESS,
        grfInheritance: 0,
        Trustee: TRUSTEE_W {
            pMultipleTrustee: null_mut(),
            MultipleTrusteeOperation: 0,
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_UNKNOWN,
            ptstrName: sid as *mut u16,
        },
    };
    let mut dacl: *mut ACL = null_mut();
    // SAFETY: valid entry, existing DACL (or null) and out pointer.
    let result = unsafe { SetEntriesInAclW(1, &entry, current, &mut dacl) };
    if result != 0 {
        return Err(ShellError::Io(format!("SetEntriesInAclW failed: {result}")));
    }
    let info = TokenDefaultDaclInfo { default_dacl: dacl };
    // SAFETY: valid token and TOKEN_DEFAULT_DACL pointer.
    let ok = unsafe {
        SetTokenInformation(
            token,
            TokenDefaultDacl,
            &info as *const _ as *const c_void,
            size_of::<TokenDefaultDaclInfo>() as u32,
        )
    };
    // SAFETY: ACL allocated by SetEntriesInAclW.
    unsafe {
        LocalFree(dacl as HLOCAL);
    }
    if ok == 0 {
        return Err(ShellError::Io(format!(
            "SetTokenInformation(TokenDefaultDacl) failed: {}",
            std::io::Error::last_os_error()
        )));
    }
    Ok(())
}

fn logon_sid_bytes(token: HANDLE) -> Result<Vec<u8>, ShellError> {
    let mut needed = 0u32;
    // SAFETY: size query.
    unsafe {
        GetTokenInformation(token, TokenGroups, null_mut(), 0, &mut needed);
    }
    let mut buffer = vec![0u8; needed as usize];
    if buffer.is_empty() {
        return Err(ShellError::Io(
            "GetTokenInformation(TokenGroups) size failed".into(),
        ));
    }
    // SAFETY: buffer sized by previous query.
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenGroups,
            buffer.as_mut_ptr() as *mut c_void,
            needed,
            &mut needed,
        )
    };
    if ok == 0 {
        return Err(ShellError::Io(format!(
            "GetTokenInformation(TokenGroups) failed: {}",
            std::io::Error::last_os_error()
        )));
    }
    let count = u32::from_ne_bytes(buffer[0..4].try_into().unwrap_or([0; 4])) as usize;
    let offset = std::mem::offset_of!(windows_sys::Win32::Security::TOKEN_GROUPS, Groups);
    let stride = size_of::<SID_AND_ATTRIBUTES>();
    if buffer.len() < offset || count > (buffer.len() - offset) / stride {
        return Err(ShellError::Io("invalid token groups layout".into()));
    }
    for index in 0..count {
        let entry = unsafe {
            std::ptr::read_unaligned(
                buffer
                    .as_ptr()
                    .add(offset + index * stride)
                    .cast::<SID_AND_ATTRIBUTES>(),
            )
        };
        if entry.Attributes & 0xC000_0000 != 0xC000_0000 {
            continue;
        }
        let sid_offset = (entry.Sid as usize).wrapping_sub(buffer.as_ptr() as usize);
        return copy_sid_from(&buffer, sid_offset);
    }
    Err(ShellError::Io("logon SID not present on token".into()))
}

pub(super) fn copy_sid_from(buffer: &[u8], offset: usize) -> Result<Vec<u8>, ShellError> {
    if offset + 8 > buffer.len() {
        return Err(ShellError::Io("invalid SID layout".into()));
    }
    let length = 8 + usize::from(buffer[offset + 1]) * 4;
    if length > buffer.len() - offset || length > 68 {
        return Err(ShellError::Io("invalid SID size".into()));
    }
    Ok(buffer[offset..offset + length].to_vec())
}

pub(super) fn workspace_capability_sid(workspace: &Path) -> String {
    let text = workspace.to_string_lossy().to_lowercase();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100_0000_01b3);
    }
    let a = (hash & 0xFFFF_FFFF) as u32 | 1;
    let b = (hash >> 32) as u32 | 1;
    let c = hash.rotate_left(17) as u32 | 1;
    let d = hash.rotate_right(23) as u32 | 1;
    format!("S-1-5-21-{a}-{b}-{c}-{d}")
}

pub(super) fn random_sid_string() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    let sequence = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let mut hash: u64 = 0x9e37_79b9_7f4a_7c15;
    for byte in std::process::id()
        .to_le_bytes()
        .into_iter()
        .chain(nanos.to_le_bytes())
        .chain(sequence.to_le_bytes())
    {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100_0000_01b3);
    }
    let a = (hash & 0xFFFF_FFFF) as u32 | 1;
    let b = (hash >> 32) as u32 | 1;
    let c = (hash.rotate_left(29) as u32) | 1;
    let d = (hash.rotate_right(31) as u32) | 1;
    format!("S-1-5-21-{a}-{b}-{c}-{d}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::windows_sandbox::ACCESS_ALLOWED_ACE_TYPE;
    use windows_sys::Win32::Security::{
        ACL_SIZE_INFORMATION, EqualSid, GetAce, GetAclInformation, TOKEN_MANDATORY_LABEL,
    };

    #[test]
    fn restricted_token_default_dacl_grants_logon_sid_full_access() {
        let workspace = workspace_capability_sid(Path::new("C:/graphite-default-dacl-test"));
        let session = random_sid_string();
        let guard = TokenGuard::create(SandboxMode::WorkspaceWrite, &workspace, &session)
            .expect("restricted token");
        let logon = logon_sid_bytes(guard.0).expect("logon sid");

        let mut needed = 0u32;
        // SAFETY: size query on a valid token.
        unsafe {
            GetTokenInformation(guard.0, TokenDefaultDacl, null_mut(), 0, &mut needed);
        }
        assert!(needed > 0);
        let mut buffer = vec![0u8; needed as usize];
        // SAFETY: buffer sized by the previous query.
        let ok = unsafe {
            GetTokenInformation(
                guard.0,
                TokenDefaultDacl,
                buffer.as_mut_ptr() as *mut c_void,
                needed,
                &mut needed,
            )
        };
        assert_ne!(ok, 0);
        // SAFETY: buffer contains a TOKEN_DEFAULT_DACL structure.
        let dacl = unsafe {
            std::ptr::read_unaligned(buffer.as_ptr().cast::<TokenDefaultDaclInfo>()).default_dacl
        };
        assert!(!dacl.is_null());

        let mut info: ACL_SIZE_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: valid DACL and output structure.
        let ok = unsafe {
            GetAclInformation(
                dacl,
                &mut info as *mut _ as *mut c_void,
                size_of::<ACL_SIZE_INFORMATION>() as u32,
                2,
            )
        };
        assert_ne!(ok, 0);

        let mut found = false;
        for index in 0..info.AceCount {
            let mut ace: *mut c_void = null_mut();
            // SAFETY: valid DACL and index.
            if unsafe { GetAce(dacl, index, &mut ace) } == 0 {
                continue;
            }
            // SAFETY: ACE header is 4 bytes, mask 4 bytes, SID starts at 8.
            let ace_type = unsafe { *(ace as *const u8) };
            if ace_type != ACCESS_ALLOWED_ACE_TYPE {
                continue;
            }
            let mask = unsafe { std::ptr::read_unaligned((ace as *const u8).add(4).cast::<u32>()) };
            let sid = unsafe { (ace as *mut u8).add(8) as *mut c_void };
            // SAFETY: valid SID pointers inside the ACE and logon buffer.
            if unsafe { EqualSid(sid, logon.as_ptr() as *mut c_void) } != 0 {
                found = mask & 0x001F_01FF == 0x001F_01FF;
                break;
            }
        }
        assert!(found, "default DACL must grant the logon SID full access");
    }

    #[test]
    fn restricted_token_is_low_integrity() {
        let workspace = workspace_capability_sid(Path::new("C:/graphite-low-il-test"));
        let session = random_sid_string();
        let guard = TokenGuard::create(SandboxMode::WorkspaceWrite, &workspace, &session)
            .expect("restricted token");
        let low = OwnedSid::from_string(LOW_INTEGRITY_SID).expect("low label sid");
        let mut needed = 0u32;
        // SAFETY: size query on a valid token.
        unsafe {
            GetTokenInformation(guard.0, TokenIntegrityLevel, null_mut(), 0, &mut needed);
        }
        assert!(needed > 0);
        let mut buffer = vec![0u8; needed as usize];
        // SAFETY: buffer sized by the previous query.
        let ok = unsafe {
            GetTokenInformation(
                guard.0,
                TokenIntegrityLevel,
                buffer.as_mut_ptr() as *mut c_void,
                needed,
                &mut needed,
            )
        };
        assert_ne!(ok, 0);
        // SAFETY: buffer contains a TOKEN_MANDATORY_LABEL structure.
        let info =
            unsafe { std::ptr::read_unaligned(buffer.as_ptr().cast::<TOKEN_MANDATORY_LABEL>()) };
        assert_ne!(
            unsafe { EqualSid(info.Label.Sid, low.0) },
            0,
            "restricted token must carry the Low integrity SID"
        );
    }
}
