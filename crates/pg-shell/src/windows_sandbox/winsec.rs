//! Windows security helpers: SIDs, restricted token and file ACL grants.

use std::{
    ffi::c_void,
    mem::size_of,
    path::Path,
    ptr::{null, null_mut},
    sync::atomic::Ordering,
};

use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree},
    Security::{
        ACL, ACL_SIZE_INFORMATION, AdjustTokenPrivileges,
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSidToSidW, EXPLICIT_ACCESS_W, GRANT_ACCESS,
            GetNamedSecurityInfoW, SetEntriesInAclW, SetNamedSecurityInfoW, TRUSTEE_IS_SID,
            TRUSTEE_IS_UNKNOWN, TRUSTEE_W,
        },
        CreateRestrictedToken, DACL_SECURITY_INFORMATION, EqualSid, GetAce, GetAclInformation,
        GetTokenInformation, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED, SID_AND_ATTRIBUTES,
        SetTokenInformation, TOKEN_ADJUST_DEFAULT, TOKEN_ADJUST_PRIVILEGES, TOKEN_ASSIGN_PRIMARY,
        TOKEN_DUPLICATE, TOKEN_PRIVILEGES, TOKEN_QUERY, TokenDefaultDacl, TokenGroups, TokenUser,
    },
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

use super::{
    ACCESS_ALLOWED_ACE_TYPE, CONTAINER_INHERIT_ACE, DISABLE_MAX_PRIVILEGE, GENERIC_EXECUTE,
    GENERIC_READ, GENERIC_WRITE, LUA_TOKEN, MODIFY_MASK, NEXT_ID, OBJECT_INHERIT_ACE,
    SE_FILE_OBJECT, WRITE_RESTRICTED, wide,
};
use crate::{SandboxMode, ShellError};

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
        let user_sid = user_sid_bytes(base)?;
        let logon_sid = logon_sid_bytes(base)?;
        let workspace = OwnedSid::from_string(workspace_cap)?;
        let session = OwnedSid::from_string(session_sid)?;
        let everyone = OwnedSid::from_string("S-1-1-0")?;
        let users = OwnedSid::from_string("S-1-5-32-545")?;
        let mut entries: Vec<SID_AND_ATTRIBUTES> = Vec::new();
        if mode == SandboxMode::WorkspaceWrite {
            entries.push(SID_AND_ATTRIBUTES {
                Sid: workspace.0,
                Attributes: 0,
            });
        }
        entries.push(SID_AND_ATTRIBUTES {
            Sid: session.0,
            Attributes: 0,
        });
        entries.push(SID_AND_ATTRIBUTES {
            Sid: logon_sid.as_ptr() as *mut c_void,
            Attributes: 0,
        });
        entries.push(SID_AND_ATTRIBUTES {
            Sid: everyone.0,
            Attributes: 0,
        });
        entries.push(SID_AND_ATTRIBUTES {
            Sid: users.0,
            Attributes: 0,
        });
        let mut new_token: HANDLE = null_mut();
        // SAFETY: valid base token, SID entries and out pointer.
        let ok = unsafe {
            CreateRestrictedToken(
                base,
                DISABLE_MAX_PRIVILEGE | LUA_TOKEN | WRITE_RESTRICTED,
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
        let default_sids = [
            user_sid.as_ptr() as *mut c_void,
            logon_sid.as_ptr() as *mut c_void,
            everyone.0,
        ];
        set_default_dacl(guard.0, &default_sids)?;
        Ok(guard)
    }
}

struct OwnedSid(*mut c_void);

impl OwnedSid {
    fn from_string(value: &str) -> Result<Self, ShellError> {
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

fn set_default_dacl(token: HANDLE, sids: &[*mut c_void]) -> Result<(), ShellError> {
    let entries: Vec<EXPLICIT_ACCESS_W> = sids
        .iter()
        .map(|sid| EXPLICIT_ACCESS_W {
            grfAccessPermissions: GENERIC_READ | GENERIC_WRITE | GENERIC_EXECUTE,
            grfAccessMode: GRANT_ACCESS,
            grfInheritance: 0,
            Trustee: TRUSTEE_W {
                pMultipleTrustee: null_mut(),
                MultipleTrusteeOperation: 0,
                TrusteeForm: TRUSTEE_IS_SID,
                TrusteeType: TRUSTEE_IS_UNKNOWN,
                ptstrName: *sid as *mut u16,
            },
        })
        .collect();
    let mut acl: *mut ACL = null_mut();
    // SAFETY: valid entries and out pointer.
    let result =
        unsafe { SetEntriesInAclW(entries.len() as u32, entries.as_ptr(), null(), &mut acl) };
    if result != 0 {
        return Err(ShellError::Io(format!("SetEntriesInAclW failed: {result}")));
    }
    let info = TokenDefaultDaclInfo { default_dacl: acl };
    // SAFETY: valid token and info pointer.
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
        LocalFree(acl as HLOCAL);
    }
    if ok == 0 {
        return Err(ShellError::Io(format!(
            "SetTokenInformation failed: {}",
            std::io::Error::last_os_error()
        )));
    }
    Ok(())
}

fn user_sid_bytes(token: HANDLE) -> Result<Vec<u8>, ShellError> {
    use windows_sys::Win32::Security::TOKEN_USER;
    let mut needed = 0u32;
    // SAFETY: size query.
    unsafe {
        GetTokenInformation(token, TokenUser, null_mut(), 0, &mut needed);
    }
    let mut buffer = vec![0u8; needed as usize];
    if buffer.is_empty() {
        return Err(ShellError::Io(
            "GetTokenInformation(TokenUser) size failed".into(),
        ));
    }
    // SAFETY: buffer sized by previous query.
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            buffer.as_mut_ptr() as *mut c_void,
            needed,
            &mut needed,
        )
    };
    if ok == 0 {
        return Err(ShellError::Io(format!(
            "GetTokenInformation(TokenUser) failed: {}",
            std::io::Error::last_os_error()
        )));
    }
    let user = unsafe { std::ptr::read_unaligned(buffer.as_ptr().cast::<TOKEN_USER>()) };
    let offset = (user.User.Sid as usize).wrapping_sub(buffer.as_ptr() as usize);
    copy_sid_from(&buffer, offset)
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

fn copy_sid_from(buffer: &[u8], offset: usize) -> Result<Vec<u8>, ShellError> {
    if offset + 8 > buffer.len() {
        return Err(ShellError::Io("invalid SID layout".into()));
    }
    let length = 8 + usize::from(buffer[offset + 1]) * 4;
    if length > buffer.len() - offset || length > 68 {
        return Err(ShellError::Io("invalid SID size".into()));
    }
    Ok(buffer[offset..offset + length].to_vec())
}

fn sid_to_string(sid: *mut c_void) -> Result<String, ShellError> {
    let mut raw: *mut u16 = null_mut();
    // SAFETY: valid SID and out pointer.
    if unsafe { ConvertSidToStringSidW(sid, &mut raw) } == 0 {
        return Err(ShellError::Io(format!(
            "ConvertSidToStringSidW failed: {}",
            std::io::Error::last_os_error()
        )));
    }
    let mut length = 0usize;
    // SAFETY: NUL-terminated string returned by ConvertSidToStringSidW.
    while unsafe { *raw.add(length) } != 0 {
        length += 1;
    }
    let slice = unsafe { std::slice::from_raw_parts(raw, length) };
    let text = String::from_utf16_lossy(slice);
    // SAFETY: buffer allocated by ConvertSidToStringSidW.
    unsafe {
        LocalFree(raw as HLOCAL);
    }
    Ok(text)
}

pub(super) fn user_sid_string() -> Result<String, ShellError> {
    let mut base: HANDLE = null_mut();
    // SAFETY: current process pseudo-handle.
    let ok = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut base) };
    if ok == 0 {
        return Err(ShellError::Io("OpenProcessToken failed".into()));
    }
    let bytes = user_sid_bytes(base);
    // SAFETY: token handle owned.
    unsafe {
        CloseHandle(base);
    }
    let bytes = bytes?;
    let mut copy = bytes.clone();
    sid_to_string(copy.as_mut_ptr() as *mut c_void)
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

fn dacl_has_sid(path: &Path, sid_string: &str) -> bool {
    let Ok(target) = OwnedSid::from_string(sid_string) else {
        return false;
    };
    let path_wide = wide(&path.to_string_lossy());
    let mut dacl: *mut ACL = null_mut();
    let mut descriptor = null_mut();
    // SAFETY: valid path and out pointers.
    let result = unsafe {
        GetNamedSecurityInfoW(
            path_wide.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            &mut dacl,
            null_mut(),
            &mut descriptor,
        )
    };
    if result != 0 || dacl.is_null() {
        if !descriptor.is_null() {
            unsafe {
                LocalFree(descriptor as HLOCAL);
            }
        }
        return false;
    }
    let mut info: ACL_SIZE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: valid DACL and out structure.
    let ok = unsafe {
        GetAclInformation(
            dacl,
            &mut info as *mut _ as *mut c_void,
            size_of::<ACL_SIZE_INFORMATION>() as u32,
            2,
        )
    };
    let mut found = false;
    if ok != 0 {
        for index in 0..info.AceCount {
            let mut ace: *mut c_void = null_mut();
            // SAFETY: valid DACL and index.
            if unsafe { GetAce(dacl, index, &mut ace) } == 0 {
                continue;
            }
            // SAFETY: ACE header is 4 bytes, ACCESS_ALLOWED_ACE mask 4 bytes, SID starts at 8.
            let ace_type = unsafe { *(ace as *const u8) };
            if ace_type != ACCESS_ALLOWED_ACE_TYPE {
                continue;
            }
            let sid_ptr = unsafe { (ace as *const u8).add(8) as *mut c_void };
            // SAFETY: valid SID pointer inside ACE and target SID.
            if unsafe { EqualSid(sid_ptr, target.0) } != 0 {
                found = true;
                break;
            }
        }
    }
    // SAFETY: descriptor owned here.
    unsafe {
        LocalFree(descriptor as HLOCAL);
    }
    found
}

pub(super) fn grant_directory_write(path: &Path, sid_string: &str) -> Result<(), ShellError> {
    if dacl_has_sid(path, sid_string) {
        return Ok(());
    }
    let sid = OwnedSid::from_string(sid_string)?;
    let path_wide = wide(&path.to_string_lossy());
    let mut old_dacl: *mut ACL = null_mut();
    let mut descriptor = null_mut();
    // SAFETY: valid path and out pointers.
    let result = unsafe {
        GetNamedSecurityInfoW(
            path_wide.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            &mut old_dacl,
            null_mut(),
            &mut descriptor,
        )
    };
    if result != 0 {
        return Err(ShellError::Io(format!(
            "GetNamedSecurityInfoW failed: {result}"
        )));
    }
    let entry = EXPLICIT_ACCESS_W {
        grfAccessPermissions: MODIFY_MASK,
        grfAccessMode: GRANT_ACCESS,
        grfInheritance: OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE,
        Trustee: TRUSTEE_W {
            pMultipleTrustee: null_mut(),
            MultipleTrusteeOperation: 0,
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_UNKNOWN,
            ptstrName: sid.0 as *mut u16,
        },
    };
    let mut new_dacl: *mut ACL = null_mut();
    // SAFETY: valid entry, old DACL and out pointer.
    let acl_result = unsafe { SetEntriesInAclW(1, &entry, old_dacl, &mut new_dacl) };
    if acl_result != 0 {
        // SAFETY: descriptor owned.
        unsafe {
            LocalFree(descriptor as HLOCAL);
        }
        return Err(ShellError::Io(format!(
            "SetEntriesInAclW failed: {acl_result}"
        )));
    }
    // SAFETY: valid path and new DACL.
    let set_result = unsafe {
        SetNamedSecurityInfoW(
            path_wide.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            new_dacl,
            null(),
        )
    };
    // SAFETY: free allocated ACL and descriptor.
    unsafe {
        LocalFree(new_dacl as HLOCAL);
        LocalFree(descriptor as HLOCAL);
    }
    if set_result != 0 {
        return Err(ShellError::Io(format!(
            "SetNamedSecurityInfoW failed: {set_result}"
        )));
    }
    Ok(())
}
