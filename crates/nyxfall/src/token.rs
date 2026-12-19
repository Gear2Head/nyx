//! Who a process is: its user and integrity level, from its access token.

use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows::Win32::Security::{
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TOKEN_INFORMATION_CLASS,
    TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TOKEN_USER, TokenIntegrityLevel, TokenUser,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::core::PWSTR;

/// A process's user SID as a string and its integrity level (a `SECURITY_MANDATORY_*` RID).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub sid: String,
    pub integrity: u32,
}

/// This process's identity.
pub fn own() -> Result<Identity, String> {
    // SAFETY: the pseudo handle needs no closing.
    identity_of(unsafe { GetCurrentProcess() })
}

/// The identity of process `pid`; an error when it may not be read, as for a process with more
/// rights than this one.
pub fn of(pid: u32) -> Result<Identity, String> {
    // SAFETY: the handle is closed once.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)
            .map_err(|e| format!("süreç {pid} okunamadı: {e}"))?;
        let identity = identity_of(process);
        let _ = CloseHandle(process);
        identity
    }
}

fn identity_of(process: HANDLE) -> Result<Identity, String> {
    // SAFETY: the token is closed once; each buffer is as large as Windows asked for and
    // aligned for the struct read from its start.
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(process, TOKEN_QUERY, &mut token).map_err(|e| format!("token: {e}"))?;
        let result = (|| {
            let user = information(token, TokenUser)?;
            let user = &*user.as_ptr().cast::<TOKEN_USER>();
            let mut text = PWSTR::null();
            ConvertSidToStringSidW(user.User.Sid, &mut text).map_err(|e| e.to_string())?;
            let sid = text.to_string().map_err(|e| e.to_string());
            let _ = LocalFree(Some(HLOCAL(text.0.cast())));
            let label = information(token, TokenIntegrityLevel)?;
            let label = &*label.as_ptr().cast::<TOKEN_MANDATORY_LABEL>();
            let count = *GetSidSubAuthorityCount(label.Label.Sid);
            let integrity = *GetSidSubAuthority(label.Label.Sid, u32::from(count.max(1) - 1));
            Ok(Identity {
                sid: sid?,
                integrity,
            })
        })();
        let _ = CloseHandle(token);
        result
    }
}

/// One token information class, in a buffer aligned for its struct.
unsafe fn information(token: HANDLE, class: TOKEN_INFORMATION_CLASS) -> Result<Vec<u64>, String> {
    let mut size = 0;
    // SAFETY: the first call only asks for the size; the second fills `size` bytes.
    unsafe {
        let _ = GetTokenInformation(token, class, None, 0, &mut size);
        if size == 0 || size > 64 << 10 {
            return Err("token bilgisi okunamadı".into());
        }
        let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
        GetTokenInformation(
            token,
            class,
            Some(buffer.as_mut_ptr().cast()),
            size,
            &mut size,
        )
        .map_err(|e| format!("token bilgisi: {e}"))?;
        Ok(buffer)
    }
}

/// A short stable name for a SID, for the pipe name (FNV-1a, 64 bits).
pub fn sid_hash(sid: &str) -> String {
    let hash = sid.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    format!("{hash:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_process_has_a_user_and_an_integrity_level() {
        let me = own().unwrap();
        assert!(me.sid.starts_with("S-1-5-"), "{}", me.sid);
        // At least low, at most system.
        assert!(
            (0x1000..=0x4000).contains(&me.integrity),
            "{:#x}",
            me.integrity
        );
        assert_eq!(of(std::process::id()).unwrap(), me);
        assert_eq!(sid_hash(&me.sid), sid_hash(&me.sid));
        assert_ne!(sid_hash("S-1-5-21-1"), sid_hash("S-1-5-21-2"));
        assert_eq!(sid_hash(&me.sid).len(), 16);
    }
}
