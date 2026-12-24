//! The process of a game, to learn when it really ended: its window may be covered, away or
//! unwatched long before.

use std::io;

use windows::Win32::{
    Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, FILETIME, HANDLE, WAIT_OBJECT_0},
    System::Threading::{
        GetProcessTimes, INFINITE, OpenProcess, PROCESS_ACCESS_RIGHTS,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    },
};

/// One run of a program. Windows gives a number again, so the time it began belongs to it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Process {
    pid: u32,
    started: u64,
}

struct Open(HANDLE);

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: the handle was opened for this value alone.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn open(pid: u32, rights: PROCESS_ACCESS_RIGHTS) -> windows::core::Result<Open> {
    // SAFETY: no pointers; the handle is closed on drop.
    unsafe { OpenProcess(rights, false, pid) }.map(Open)
}

/// When the process of `handle` began, in the time of Windows.
pub(crate) fn started(handle: HANDLE) -> windows::core::Result<u64> {
    let mut times = [FILETIME::default(); 4];
    let [began, ended, kernel, user] = &mut times;
    // SAFETY: the pointers refer to live locals, and a stale handle only yields an error.
    unsafe { GetProcessTimes(handle, began, ended, kernel, user)? };
    Ok(u64::from(began.dwHighDateTime) << 32 | u64::from(began.dwLowDateTime))
}

impl Process {
    pub(crate) fn new(pid: u32, started: u64) -> Self {
        Self { pid, started }
    }

    /// The process `pid` that runs now.
    pub fn of(pid: u32) -> io::Result<Self> {
        let handle = open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
        Ok(Self::new(pid, started(handle.0)?))
    }

    /// Returns once the process has ended, also when that was long ago. An error says that it
    /// cannot be known.
    pub fn wait(self) -> io::Result<()> {
        let gone = |e: &windows::core::Error| e.code() == ERROR_INVALID_PARAMETER.to_hresult();
        let rights = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;
        let handle = match open(self.pid, rights) {
            Ok(handle) => handle,
            Err(e) if gone(&e) => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        if started(handle.0)? != self.started {
            return Ok(());
        }
        // SAFETY: the handle is open until the end of this function.
        if unsafe { WaitForSingleObject(handle.0, INFINITE) } == WAIT_OBJECT_0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        process::{Command, Stdio},
        sync::mpsc,
        thread,
        time::Duration,
    };

    use super::*;

    #[test]
    fn a_process_is_waited_for_until_it_really_ends() {
        // Ends when its input does.
        let mut child = Command::new("cmd.exe")
            .args(["/c", "set /p x="])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let process = Process::of(child.id()).unwrap();
        let (tx, ended) = mpsc::channel();
        let waiter = thread::spawn(move || tx.send(process.wait().is_ok()));
        assert!(ended.recv_timeout(Duration::from_millis(300)).is_err());
        // Another run under the same number is over at once.
        assert!(
            Process::new(process.pid, process.started + 1)
                .wait()
                .is_ok()
        );
        drop(child.stdin.take());
        assert_eq!(ended.recv_timeout(Duration::from_secs(30)), Ok(true));
        waiter.join().unwrap().unwrap();
        child.wait().unwrap();
        drop(child);
        assert!(process.wait().is_ok(), "long over");
    }
}
