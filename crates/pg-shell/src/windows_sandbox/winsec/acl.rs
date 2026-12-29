//! Directory ACL grants for the Windows restricted-token sandbox: capability
//! SID write/delete ACE, Everyone `FILE_DELETE_CHILD` deny, and the Low
//! no-write-up mandatory label applied together.

use std::{
    ffi::c_void,
    path::Path,
    ptr::{null, null_mut},
};

use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree},
    Security::{
        ACL, ACL_REVISION, ACL_SIZE_INFORMATION, AddMandatoryAce,
        Authorization::{
            DENY_ACCESS, EXPLICIT_ACCESS_W, GRANT_ACCESS, GetNamedSecurityInfoW, SetEntriesInAclW,
            SetNamedSecurityInfoW, TRUSTEE_IS_SID, TRUSTEE_IS_UNKNOWN, TRUSTEE_W,
        },
        DACL_SECURITY_INFORMATION, EqualSid, GetAce, GetAclInformation, GetLengthSid,
        GetTokenInformation, InitializeAcl, LABEL_SECURITY_INFORMATION, TOKEN_QUERY, TOKEN_USER,
        TokenUser,
    },
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

use super::{EVERYONE_SID, LOW_INTEGRITY_SID, OwnedSid, copy_sid_from};
use crate::ShellError;
use crate::windows_sandbox::{
    ACCESS_ALLOWED_ACE_TYPE, CONTAINER_INHERIT_ACE, MODIFY_MASK, OBJECT_INHERIT_ACE,
    SE_FILE_OBJECT, wide,
};

const ACCESS_DENIED_ACE_TYPE: u8 = 1;
const FILE_DELETE_CHILD: u32 = 0x40;
const SYSTEM_MANDATORY_LABEL_ACE_TYPE: u8 = 0x11;
const SYSTEM_MANDATORY_LABEL_NO_WRITE_UP: u32 = 0x1;

fn trustee(sid: *mut c_void) -> TRUSTEE_W {
    TRUSTEE_W {
        pMultipleTrustee: null_mut(),
        MultipleTrusteeOperation: 0,
        TrusteeForm: TRUSTEE_IS_SID,
        TrusteeType: TRUSTEE_IS_UNKNOWN,
        ptstrName: sid as *mut u16,
    }
}

fn acl_has_ace(acl: *mut ACL, ace_type: u8, inheritance: u8, mask: u32, sid: *mut c_void) -> bool {
    if acl.is_null() {
        return false;
    }
    let mut info: ACL_SIZE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: valid ACL and out structure.
    let ok = unsafe {
        GetAclInformation(
            acl,
            &mut info as *mut _ as *mut c_void,
            size_of::<ACL_SIZE_INFORMATION>() as u32,
            2,
        )
    };
    if ok == 0 {
        return false;
    }
    for index in 0..info.AceCount {
        let mut ace: *mut c_void = null_mut();
        // SAFETY: valid ACL and index.
        if unsafe { GetAce(acl, index, &mut ace) } == 0 {
            continue;
        }
        // SAFETY: ACE header layout: type@0, flags@1, size@2, mask@4, SID@8.
        let (found_type, found_flags, found_mask) = unsafe {
            (
                *(ace as *const u8),
                *((ace as *const u8).add(1)),
                std::ptr::read_unaligned((ace as *const u8).add(4).cast::<u32>()),
            )
        };
        if found_type != ace_type || found_flags != inheritance || found_mask != mask {
            continue;
        }
        let sid_ptr = unsafe { (ace as *mut u8).add(8) as *mut c_void };
        // SAFETY: SID pointer inside the ACE and the target SID.
        if unsafe { EqualSid(sid_ptr, sid) } != 0 {
            return true;
        }
    }
    false
}

/// Merge explicit access entries into an existing DACL (or build a fresh one).
fn merge_dacl(old_dacl: *mut ACL, entries: &[EXPLICIT_ACCESS_W]) -> Result<*mut ACL, ShellError> {
    let mut new_dacl: *mut ACL = null_mut();
    // SAFETY: valid entries, old DACL and out pointer.
    let result = unsafe {
        SetEntriesInAclW(
            entries.len() as u32,
            entries.as_ptr(),
            old_dacl,
            &mut new_dacl,
        )
    };
    if result != 0 {
        return Err(ShellError::Io(format!("SetEntriesInAclW failed: {result}")));
    }
    Ok(new_dacl)
}

/// Build the inheritable Low no-write-up mandatory-label ACL in memory. The
/// returned buffer stays alive until SetNamedSecurityInfoW copies it.
fn build_low_label_acl(
    low_label_sid: *mut c_void,
    inherit_all: u32,
) -> Result<Vec<u8>, ShellError> {
    let sid_len = unsafe { GetLengthSid(low_label_sid) } as usize;
    let label_len = 8 + 8 + sid_len;
    let mut buffer = vec![0u8; label_len];
    let acl = buffer.as_mut_ptr().cast::<ACL>();
    let ok = unsafe { InitializeAcl(acl, label_len as u32, ACL_REVISION) } != 0
        && unsafe {
            AddMandatoryAce(
                acl,
                ACL_REVISION,
                inherit_all,
                SYSTEM_MANDATORY_LABEL_NO_WRITE_UP,
                low_label_sid,
            )
        } != 0;
    if !ok {
        return Err(ShellError::Io(format!(
            "cannot build Low mandatory label ACL: {}",
            std::io::Error::last_os_error()
        )));
    }
    Ok(buffer)
}

/// Current process user SID bytes (the owner of the caller-owned directories).
fn token_user_sid_bytes() -> Result<Vec<u8>, ShellError> {
    let mut token: HANDLE = null_mut();
    // SAFETY: current process pseudo-handle and valid out pointer.
    let opened = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) };
    if opened == 0 {
        return Err(ShellError::Io(format!(
            "OpenProcessToken failed: {}",
            std::io::Error::last_os_error()
        )));
    }
    let result = (|| {
        let mut needed = 0u32;
        // SAFETY: size query on valid token.
        unsafe {
            GetTokenInformation(token, TokenUser, null_mut(), 0, &mut needed);
        }
        let mut buffer = vec![0u8; needed as usize];
        if buffer.is_empty() {
            return Err(ShellError::Io(
                "GetTokenInformation(TokenUser) size failed".into(),
            ));
        }
        // SAFETY: buffer sized by the previous query.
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
        // SAFETY: buffer contains a TOKEN_USER structure.
        let user = unsafe { std::ptr::read_unaligned(buffer.as_ptr().cast::<TOKEN_USER>()) };
        let sid_ptr = user.User.Sid;
        let offset = (sid_ptr as usize).wrapping_sub(buffer.as_ptr() as usize);
        copy_sid_from(&buffer, offset)
    })();
    // SAFETY: token handle owned here.
    unsafe {
        CloseHandle(token);
    }
    result
}

/// Grant the caller (directory owner) explicit Full Control so writing the
/// mandatory label (which needs WRITE_OWNER) succeeds for workspaces whose
/// inherited DACL only grants Modify. Requires WRITE_DAC, which the owner
/// holds implicitly.
fn grant_owner_control(
    path_wide: &[u16],
    user_sid: *mut c_void,
    inherit_all: u32,
) -> Result<(), ShellError> {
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
            "GetNamedSecurityInfoW (owner control) failed: {result}"
        )));
    }
    let entry = EXPLICIT_ACCESS_W {
        grfAccessPermissions: 0x001F_01FF,
        grfAccessMode: GRANT_ACCESS,
        grfInheritance: inherit_all,
        Trustee: trustee(user_sid),
    };
    let merged = merge_dacl(old_dacl, &[entry]);
    // SAFETY: descriptor owned here; free regardless of merge result.
    unsafe {
        LocalFree(descriptor as HLOCAL);
    }
    let new_dacl = merged?;
    // SAFETY: valid path and DACL.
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
    // SAFETY: free merged DACL.
    unsafe {
        LocalFree(new_dacl as HLOCAL);
    }
    if set_result != 0 {
        return Err(ShellError::Io(format!(
            "SetNamedSecurityInfoW (owner control) failed: {set_result}"
        )));
    }
    Ok(())
}

/// Grant the workspace/temp capability SID write+delete access while denying
/// Everyone the ambient FILE_DELETE_CHILD right, and apply an inheritable Low
/// no-write-up mandatory label. The capability ACE, deny ACE and label are
/// applied together; if the workspace DACL only grants Modify to the owner,
/// an explicit owner Full Control ACE is added first (label writes need
/// WRITE_OWNER). The exact existing triple skips the eager full-tree
/// propagation.
pub(crate) fn grant_directory_write(path: &Path, sid_string: &str) -> Result<(), ShellError> {
    let sid = OwnedSid::from_string(sid_string)?;
    let everyone = OwnedSid::from_string(EVERYONE_SID)?;
    let low_label = OwnedSid::from_string(LOW_INTEGRITY_SID)?;
    let path_wide = wide(&path.to_string_lossy());
    let mut old_dacl: *mut ACL = null_mut();
    let mut old_sacl: *mut ACL = null_mut();
    let mut descriptor = null_mut();
    // SAFETY: valid path and out pointers.
    let result = unsafe {
        GetNamedSecurityInfoW(
            path_wide.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | LABEL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            &mut old_dacl,
            &mut old_sacl,
            &mut descriptor,
        )
    };
    if result != 0 {
        return Err(ShellError::Io(format!(
            "GetNamedSecurityInfoW failed: {result}"
        )));
    }
    let inherit_all = OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE;
    let complete = acl_has_ace(
        old_dacl,
        ACCESS_ALLOWED_ACE_TYPE,
        inherit_all as u8,
        MODIFY_MASK,
        sid.0,
    ) && acl_has_ace(
        old_dacl,
        ACCESS_DENIED_ACE_TYPE,
        CONTAINER_INHERIT_ACE as u8,
        FILE_DELETE_CHILD,
        everyone.0,
    ) && acl_has_ace(
        old_sacl,
        SYSTEM_MANDATORY_LABEL_ACE_TYPE,
        inherit_all as u8,
        SYSTEM_MANDATORY_LABEL_NO_WRITE_UP,
        low_label.0,
    );
    if complete {
        // SAFETY: descriptor owned here.
        unsafe {
            LocalFree(descriptor as HLOCAL);
        }
        return Ok(());
    }
    let entries = [
        EXPLICIT_ACCESS_W {
            grfAccessPermissions: FILE_DELETE_CHILD,
            grfAccessMode: DENY_ACCESS,
            grfInheritance: CONTAINER_INHERIT_ACE,
            Trustee: trustee(everyone.0),
        },
        EXPLICIT_ACCESS_W {
            grfAccessPermissions: MODIFY_MASK,
            grfAccessMode: GRANT_ACCESS,
            grfInheritance: inherit_all,
            Trustee: trustee(sid.0),
        },
    ];
    let merged = merge_dacl(old_dacl, &entries);
    // SAFETY: descriptor block only kept for old_dacl/label checks.
    unsafe {
        LocalFree(descriptor as HLOCAL);
    }
    let mut new_dacl = merged?;
    let label_buf = build_low_label_acl(low_label.0, inherit_all)?;
    let label_acl = label_buf.as_ptr().cast::<ACL>();
    // SAFETY: valid path, DACL and label ACL.
    let mut set_result = unsafe {
        SetNamedSecurityInfoW(
            path_wide.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | LABEL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            new_dacl,
            label_acl,
        )
    };
    if set_result == 5 {
        // ERROR_ACCESS_DENIED: workspace DACL grants only Modify to the owner;
        // write the owner Full Control ACE, then retry the combined apply.
        // SAFETY: free first merged DACL before re-merging.
        unsafe {
            LocalFree(new_dacl as HLOCAL);
        }
        let user_sid = token_user_sid_bytes()?;
        grant_owner_control(&path_wide, user_sid.as_ptr() as *mut c_void, inherit_all)?;
        let mut fresh_dacl: *mut ACL = null_mut();
        let mut fresh_descriptor = null_mut();
        // SAFETY: valid path and out pointers.
        let read_result = unsafe {
            GetNamedSecurityInfoW(
                path_wide.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                &mut fresh_dacl,
                null_mut(),
                &mut fresh_descriptor,
            )
        };
        if read_result != 0 {
            return Err(ShellError::Io(format!(
                "GetNamedSecurityInfoW (retry) failed: {read_result}"
            )));
        }
        let retry_merged = merge_dacl(fresh_dacl, &entries);
        // SAFETY: descriptor owned here.
        unsafe {
            LocalFree(fresh_descriptor as HLOCAL);
        }
        new_dacl = retry_merged?;
        // SAFETY: valid path, DACL and label ACL.
        set_result = unsafe {
            SetNamedSecurityInfoW(
                path_wide.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | LABEL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                new_dacl,
                label_acl,
            )
        };
    }
    // SAFETY: free allocated ACL; label_buf drops after this scope.
    unsafe {
        LocalFree(new_dacl as HLOCAL);
    }
    if set_result != 0 {
        return Err(ShellError::Io(format!(
            "SetNamedSecurityInfoW failed: {set_result}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::windows_sandbox::ACCESS_ALLOWED_ACE_TYPE;
    use crate::windows_sandbox::winsec::workspace_capability_sid;

    #[test]
    fn grant_directory_write_applies_allow_deny_and_low_label() {
        let dir = tempfile::tempdir().unwrap();
        let sid = workspace_capability_sid(dir.path());
        grant_directory_write(dir.path(), &sid).expect("grant");
        grant_directory_write(dir.path(), &sid).expect("idempotent grant");
        let owned_sid = OwnedSid::from_string(&sid).unwrap();
        let everyone = OwnedSid::from_string(EVERYONE_SID).unwrap();
        let low = OwnedSid::from_string(LOW_INTEGRITY_SID).unwrap();
        let path_wide = wide(&dir.path().to_string_lossy());
        let mut dacl: *mut ACL = null_mut();
        let mut sacl: *mut ACL = null_mut();
        let mut descriptor = null_mut();
        // SAFETY: valid path and out pointers.
        let result = unsafe {
            GetNamedSecurityInfoW(
                path_wide.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | LABEL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                &mut dacl,
                &mut sacl,
                &mut descriptor,
            )
        };
        assert_eq!(result, 0);
        let inherit_all = (OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE) as u8;
        assert!(acl_has_ace(
            dacl,
            ACCESS_ALLOWED_ACE_TYPE,
            inherit_all,
            MODIFY_MASK,
            owned_sid.0
        ));
        assert!(acl_has_ace(
            dacl,
            ACCESS_DENIED_ACE_TYPE,
            CONTAINER_INHERIT_ACE as u8,
            FILE_DELETE_CHILD,
            everyone.0
        ));
        assert!(acl_has_ace(
            sacl,
            SYSTEM_MANDATORY_LABEL_ACE_TYPE,
            inherit_all,
            SYSTEM_MANDATORY_LABEL_NO_WRITE_UP,
            low.0
        ));
        // SAFETY: descriptor owned here.
        unsafe {
            LocalFree(descriptor as HLOCAL);
        }
    }
}
