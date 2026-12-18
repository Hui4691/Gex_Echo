//! Windows file identities are token SIDs. An ACL is applied only to new data,
//! never to an existing project supplied by a user.
use crate::Result;
use std::{
    ffi::c_void,
    fs::File,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
    ptr::null_mut,
};
use windows_sys::{
    Wdk::System::SystemInformation::NtQuerySystemInformation,
    Win32::{
        Foundation::LocalFree,
        Security::{Authorization::*, *},
        Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle},
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    },
};

const DENIED: &str = "FORBIDDEN";
struct Allocation(*mut c_void);
impl Drop for Allocation {
    fn drop(&mut self) {
        // Both the descriptor and the text conversion APIs allocate with LocalAlloc.
        unsafe {
            LocalFree(self.0);
        }
    }
}
fn wide(path: &Path) -> Result<Vec<u16>> {
    let mut words: Vec<_> = path.as_os_str().encode_wide().collect();
    if words.contains(&0) {
        return Err("UNSAFE_PATH");
    }
    words.push(0);
    Ok(words)
}
pub(crate) fn boot() -> Result<String> {
    // SystemBootEnvironmentInformation starts with the kernel boot GUID.
    let mut buffer = [0u64; 4];
    let mut len = 0;
    let status = unsafe {
        NtQuerySystemInformation(
            90,
            buffer.as_mut_ptr().cast(),
            size_of_val(&buffer) as u32,
            &mut len,
        )
    };
    if status != 0 || len < 16 || buffer[..2] == [0, 0] {
        return Err("BOOT_ID_UNAVAILABLE");
    }
    Ok(format!("{:016x}{:016x}", buffer[0], buffer[1]))
}

fn with_user<T>(f: impl FnOnce(PSID) -> Result<T>) -> Result<T> {
    // TOKEN_USER and its variable-length SID share the aligned output buffer.
    unsafe {
        let mut token = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(DENIED);
        }
        let token = OwnedHandle::from_raw_handle(token);
        let mut buffer = [0usize; 64];
        let mut size = 0;
        if GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            buffer.as_mut_ptr().cast(),
            size_of_val(&buffer) as u32,
            &mut size,
        ) == 0
            || size < size_of::<TOKEN_USER>() as u32
        {
            return Err(DENIED);
        }
        let sid = (*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        if sid.is_null() || IsValidSid(sid) == 0 {
            return Err(DENIED);
        }
        f(sid)
    }
}
pub(crate) fn owner() -> Result<String> {
    with_user(|sid| unsafe {
        let mut ptr = null_mut();
        if ConvertSidToStringSidW(sid, &mut ptr) == 0 {
            return Err(DENIED);
        }
        let _text = Allocation(ptr.cast());
        let mut len = 0;
        while *ptr.add(len) != 0 {
            len += 1;
        }
        String::from_utf16(std::slice::from_raw_parts(ptr, len)).map_err(|_| DENIED)
    })
}
pub(crate) fn restrict_new(path: &Path, dir: bool) -> Result<()> {
    let path = wide(path)?;
    let inheritance = if dir { "OICI" } else { "" };
    let sddl: Vec<_> = format!("D:P(A;{inheritance};FA;;;{})\0", owner()?)
        .encode_utf16()
        .collect();
    // The ACL is borrowed from the descriptor until SetNamedSecurityInfoW returns.
    unsafe {
        let mut descriptor = null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        ) == 0
        {
            return Err(DENIED);
        }
        let _descriptor = Allocation(descriptor);
        let mut present = 0;
        let mut acl = null_mut();
        let mut defaulted = 0;
        if GetSecurityDescriptorDacl(descriptor, &mut present, &mut acl, &mut defaulted) == 0
            || present == 0
            || acl.is_null()
        {
            return Err(DENIED);
        }
        // Elevated Windows users can create files owned by Administrators.
        // For a new file only, bind it to the actual token before validation.
        with_user(|user| {
            let mut previous = null_mut();
            let mut original = null_mut();
            if GetNamedSecurityInfoW(
                path.as_ptr(),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION,
                &mut previous,
                null_mut(),
                null_mut(),
                null_mut(),
                &mut original,
            ) != 0
            {
                return Err("WINDOWS_OWNER_QUERY");
            }
            let _original = Allocation(original);
            let assign = previous.is_null() || EqualSid(user, previous) == 0;
            let flags = DACL_SECURITY_INFORMATION
                | PROTECTED_DACL_SECURITY_INFORMATION
                | if assign {
                    OWNER_SECURITY_INFORMATION
                } else {
                    0
                };
            if SetNamedSecurityInfoW(
                path.as_ptr(),
                SE_FILE_OBJECT,
                flags,
                if assign { user } else { null_mut() },
                null_mut(),
                acl,
                null_mut(),
            ) != 0
            {
                return Err("WINDOWS_SET_ACL");
            }
            Ok(())
        })?;
    }
    Ok(())
}
pub(crate) fn check(path: &Path, private: bool) -> Result<()> {
    let path = wide(path)?;
    // GetNamedSecurityInfoW validates the descriptor. ACE pointers are borrowed
    // from it. Unknown allow types and an absent DACL fail closed.
    with_user(|user| unsafe {
        let (mut owner, mut acl, mut descriptor) = (null_mut(), null_mut(), null_mut());
        if GetNamedSecurityInfoW(
            path.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            &mut acl,
            null_mut(),
            &mut descriptor,
        ) != 0
        {
            return Err(DENIED);
        }
        let _descriptor = Allocation(descriptor);
        if owner.is_null() || EqualSid(user, owner) == 0 {
            return Err("WINDOWS_FILE_OWNER");
        }
        if !private {
            return Ok(());
        }
        if acl.is_null() || IsValidAcl(acl) == 0 {
            return Err(DENIED);
        }
        for index in 0..(*acl).AceCount {
            let mut ptr = null_mut();
            if GetAce(acl, index.into(), &mut ptr) == 0 || ptr.is_null() {
                return Err(DENIED);
            }
            let header = &*ptr.cast::<ACE_HEADER>();
            if header.AceType == 1 {
                continue;
            } // ACCESS_DENIED_ACE
            if header.AceType != 0 || usize::from(header.AceSize) < size_of::<ACCESS_ALLOWED_ACE>()
            {
                return Err(DENIED);
            }
            let sid = std::ptr::addr_of_mut!((*ptr.cast::<ACCESS_ALLOWED_ACE>()).SidStart).cast();
            if EqualSid(user, sid) == 0
                && IsWellKnownSid(sid, WinLocalSystemSid) == 0
                && IsWellKnownSid(sid, WinBuiltinAdministratorsSid) == 0
            {
                return Err(DENIED);
            }
        }
        Ok(())
    })
}
pub(crate) fn single(file: &File) -> Result<()> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0
        || info.nNumberOfLinks != 1
    {
        return Err("UNSAFE_PATH");
    }
    Ok(())
}

/// Ordinary project paths reject reparse points. Only the dedicated socket
/// endpoint below a checked private inbox may use an AF_UNIX reparse tag.
pub fn check_socket(path: &Path) -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_TAG_INFO, FILE_FLAG_OPEN_REPARSE_POINT, FileAttributeTagInfo,
        GetFileInformationByHandleEx,
    };
    crate::local::owned(path.parent().ok_or("UNSAFE_PATH")?, true)?;
    let file = match File::options()
        .access_mode(0x80)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
    {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err("NATIVE_SOCKET"),
    };
    let mut info = FILE_ATTRIBUTE_TAG_INFO::default();
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileAttributeTagInfo,
            std::ptr::addr_of_mut!(info).cast(),
            size_of_val(&info) as u32,
        )
    };
    if ok == 0 || info.ReparseTag != 0x80000023 {
        return Err("NATIVE_SOCKET");
    }
    Ok(())
}
