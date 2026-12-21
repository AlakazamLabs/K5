use std::ffi::c_void;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, ERROR_SUCCESS, HANDLE};
use windows_sys::Win32::Security::Authorization::{
    GetNamedSecurityInfoW, GetSecurityInfo, SetNamedSecurityInfoW, SetSecurityInfo, SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::{
    AddAccessAllowedAceEx, AclSizeInformation, EqualSid, GetAce, GetAclInformation, GetLengthSid, GetTokenInformation,
    InitializeAcl, TokenOwner, TokenUser, ACCESS_ALLOWED_ACE, ACL, ACL_REVISION, ACL_SIZE_INFORMATION,
    CONTAINER_INHERIT_ACE, DACL_SECURITY_INFORMATION, OBJECT_INHERIT_ACE, OWNER_SECURITY_INFORMATION,
    PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, TOKEN_INFORMATION_CLASS, TOKEN_QUERY,
};
use windows_sys::Win32::Storage::FileSystem::FILE_ALL_ACCESS;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// `ACCESS_ALLOWED_ACE_TYPE` (winnt.h).
const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
}

/// A SID copied out of a token buffer (the buffer is the owner).
struct TokenSid {
    buf: Vec<u64>,
}

impl TokenSid {
    /// TOKEN_USER / TOKEN_OWNER both start with the SID pointer.
    fn sid(&self) -> PSID {
        // SAFETY: buf holds a TOKEN_USER or TOKEN_OWNER whose first field
        // is a PSID pointing inside buf.
        unsafe { *(self.buf.as_ptr() as *const PSID) }
    }
}

fn token_sid(class: TOKEN_INFORMATION_CLASS) -> io::Result<TokenSid> {
    // SAFETY: plain Win32 calls on our own process token; every buffer is
    // sized from the call that reports the length, and the handle closed.
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut len = 0u32;
        GetTokenInformation(token, class, std::ptr::null_mut(), 0, &mut len);
        if len == 0 {
            let e = io::Error::last_os_error();
            CloseHandle(token);
            return Err(e);
        }
        let mut buf = vec![0u64; (len as usize).div_ceil(8)];
        let ok = GetTokenInformation(token, class, buf.as_mut_ptr() as *mut c_void, len, &mut len);
        let e = io::Error::last_os_error();
        CloseHandle(token);
        if ok == 0 {
            return Err(e);
        }
        Ok(TokenSid { buf })
    }
}

/// Give `path` a protected DACL with one entry: the current user, full
/// control, inherited by files and folders created inside. Existing
/// inherited entries (Users, Authenticated Users, …) are dropped.
pub fn set_owner_only(path: &Path) -> io::Result<()> {
    let name = wide(path);
    with_owner_only_acl(|acl| {
        // SAFETY: a NUL-terminated name and an ACL that outlive the call.
        unsafe {
            SetNamedSecurityInfoW(
                name.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                acl,
                std::ptr::null(),
            )
        }
    })
}

/// [`set_owner_only`] for the file that is open as `f`, whatever its name
/// leads to. The handle needs `WRITE_DAC`.
pub fn set_owner_only_handle(f: &std::fs::File) -> io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    with_owner_only_acl(|acl| {
        // SAFETY: a live handle and an ACL that outlive the call.
        unsafe {
            SetSecurityInfo(
                f.as_raw_handle() as HANDLE,
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                acl,
                std::ptr::null(),
            )
        }
    })
}

/// Runs `set` (a Win32 call that answers an error code) with the owner-only
/// ACL.
fn with_owner_only_acl(set: impl FnOnce(*const ACL) -> u32) -> io::Result<()> {
    let user = token_sid(TokenUser)?;
    // SAFETY: the ACL buffer is sized for one ACE carrying the user SID
    // (ACL header + ACE minus its SidStart placeholder + the SID), aligned
    // for ACL (u32), and outlives `set`.
    unsafe {
        let sid = user.sid();
        let sid_len = GetLengthSid(sid) as usize;
        let size = std::mem::size_of::<ACL>() + std::mem::size_of::<ACCESS_ALLOWED_ACE>() - std::mem::size_of::<u32>() + sid_len;
        let mut acl_buf = vec![0u32; size.div_ceil(4)];
        let acl = acl_buf.as_mut_ptr() as *mut ACL;
        if InitializeAcl(acl, (acl_buf.len() * 4) as u32, ACL_REVISION) == 0 {
            return Err(io::Error::last_os_error());
        }
        if AddAccessAllowedAceEx(acl, ACL_REVISION, OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE, FILE_ALL_ACCESS, sid) == 0 {
            return Err(io::Error::last_os_error());
        }
        let rc = set(acl);
        if rc != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(rc as i32));
        }
    }
    Ok(())
}

/// A security descriptor GetNamedSecurityInfoW allocated (LocalFree'd).
struct Descriptor(PSECURITY_DESCRIPTOR);

impl Drop for Descriptor {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: allocated by GetNamedSecurityInfoW for us.
            unsafe { LocalFree(self.0) };
        }
    }
}

/// What security is read of: a path, or a file already open (so it's the
/// one that is read, whatever the path names by then).
#[derive(Clone, Copy)]
enum Of<'a> {
    Path(&'a Path),
    File(&'a std::fs::File),
}

/// `what`'s security descriptor, with the owner and/or DACL pointers asked
/// for filled in (they point into the descriptor).
///
/// # Safety
/// `owner` and `dacl` are null or valid out-pointers; what they get is
/// valid only while the returned `Descriptor` lives.
unsafe fn security(of: Of, info: u32, owner: *mut PSID, dacl: *mut *mut ACL) -> io::Result<Descriptor> {
    let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    let rc = match of {
        Of::Path(path) => {
            let name = wide(path);
            GetNamedSecurityInfoW(
                name.as_ptr(),
                SE_FILE_OBJECT,
                info,
                owner,
                std::ptr::null_mut(),
                dacl,
                std::ptr::null_mut(),
                &mut sd,
            )
        }
        Of::File(f) => {
            use std::os::windows::io::AsRawHandle;
            GetSecurityInfo(
                f.as_raw_handle() as HANDLE,
                SE_FILE_OBJECT,
                info,
                owner,
                std::ptr::null_mut(),
                dacl,
                std::ptr::null_mut(),
                &mut sd,
            )
        }
    };
    if rc != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(rc as i32));
    }
    Ok(Descriptor(sd))
}

fn owner_only(of: Of) -> io::Result<bool> {
    let user = token_sid(TokenUser)?;
    // SAFETY: out-pointers are filled by `security` and point into the
    // descriptor it returns, freed by `Descriptor` after we are done.
    unsafe {
        let mut dacl: *mut ACL = std::ptr::null_mut();
        let _sd = security(of, DACL_SECURITY_INFORMATION, std::ptr::null_mut(), &mut dacl)?;
        if dacl.is_null() {
            // A NULL DACL grants everyone everything.
            return Ok(false);
        }
        let mut info = ACL_SIZE_INFORMATION::default();
        if GetAclInformation(
            dacl,
            &mut info as *mut _ as *mut c_void,
            std::mem::size_of::<ACL_SIZE_INFORMATION>() as u32,
            AclSizeInformation,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        if info.AceCount == 0 {
            return Ok(false);
        }
        for i in 0..info.AceCount {
            let mut ace: *mut c_void = std::ptr::null_mut();
            if GetAce(dacl, i, &mut ace) == 0 {
                return Err(io::Error::last_os_error());
            }
            let ace = ace as *const ACCESS_ALLOWED_ACE;
            if (*ace).Header.AceType != ACCESS_ALLOWED_ACE_TYPE {
                return Ok(false);
            }
            let sid = std::ptr::addr_of!((*ace).SidStart) as PSID;
            if EqualSid(sid, user.sid()) == 0 {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

fn owned_by_me(of: Of) -> io::Result<bool> {
    let user = token_sid(TokenUser)?;
    let default_owner = token_sid(TokenOwner)?;
    // SAFETY: as in owner_only.
    unsafe {
        let mut owner: PSID = std::ptr::null_mut();
        let _sd = security(of, OWNER_SECURITY_INFORMATION, &mut owner, std::ptr::null_mut())?;
        if owner.is_null() {
            return Ok(false);
        }
        Ok(EqualSid(owner, user.sid()) != 0 || EqualSid(owner, default_owner.sid()) != 0)
    }
}

/// True when every entry of `path`'s DACL allows only the current user (and
/// there is at least one): no other user or group can open it.
pub fn is_owner_only(path: &Path) -> io::Result<bool> {
    owner_only(Of::Path(path))
}

/// True when `path`'s owner is the current user (or the token's default
/// owner, which an elevated administrator's new files get).
pub fn owned_by_current_user(path: &Path) -> io::Result<bool> {
    owned_by_me(Of::Path(path))
}

/// [`is_owner_only`] of a file already open: what is checked is what is
/// read, even if its path is swapped for another file in between. The
/// handle needs READ_CONTROL, which any read access has.
pub fn file_is_owner_only(f: &std::fs::File) -> io::Result<bool> {
    owner_only(Of::File(f))
}

/// [`owned_by_current_user`] of a file already open.
pub fn file_owned_by_current_user(f: &std::fs::File) -> io::Result<bool> {
    owned_by_me(Of::File(f))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!("k2-winsec-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).expect("mkdir");
        p
    }

    #[test]
    fn a_new_temp_dir_is_not_owner_only_until_set() {
        let d = temp("dir");
        // The temp dir inherits its parent's entries (SYSTEM, Administrators).
        assert!(!is_owner_only(&d).expect("read dacl"));
        set_owner_only(&d).expect("set");
        assert!(is_owner_only(&d).expect("read dacl"));
        assert!(owned_by_current_user(&d).expect("owner"));
        std::fs::remove_dir_all(&d).expect("cleanup");
    }

    #[test]
    fn files_created_inside_inherit_owner_only() {
        let d = temp("inherit");
        set_owner_only(&d).expect("set");
        let f = d.join("f");
        std::fs::write(&f, b"x").expect("write");
        assert!(is_owner_only(&f).expect("read dacl"), "the user ACE is inherited, nothing else");
        let sub = d.join("sub");
        std::fs::create_dir(&sub).expect("mkdir");
        assert!(is_owner_only(&sub).expect("read dacl"));
        std::fs::remove_dir_all(&d).expect("cleanup");
    }

    #[test]
    fn an_open_file_is_made_owner_only_by_its_handle() {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{FILE_GENERIC_WRITE, WRITE_DAC};
        let d = temp("handle");
        let p = d.join("f");
        let f = std::fs::OpenOptions::new().write(true).create_new(true).access_mode(FILE_GENERIC_WRITE | WRITE_DAC).open(&p).expect("create");
        assert!(!is_owner_only(&p).expect("read dacl"));
        set_owner_only_handle(&f).expect("set");
        assert!(is_owner_only(&p).expect("read dacl"));
        drop(f);
        std::fs::remove_dir_all(&d).expect("cleanup");
    }

    #[test]
    fn an_open_file_is_checked_by_its_handle() {
        let d = temp("open-handle");
        let f = d.join("f");
        std::fs::write(&f, b"x").expect("write");
        let open = std::fs::File::open(&f).expect("open");
        assert!(!file_is_owner_only(&open).expect("read dacl"));
        assert!(file_owned_by_current_user(&open).expect("owner"));
        set_owner_only(&f).expect("set");
        assert!(file_is_owner_only(&open).expect("read dacl"));
        drop(open);
        std::fs::remove_dir_all(&d).expect("cleanup");
    }

    #[test]
    fn a_missing_path_is_an_error_not_false() {
        let d = temp("missing");
        let e = is_owner_only(&d.join("nope")).expect_err("missing");
        assert_eq!(e.kind(), io::ErrorKind::NotFound);
        std::fs::remove_dir_all(&d).expect("cleanup");
    }
}
