//! The process of a game, to learn when it really ended: its window may be covered, away or
//! unwatched long before.

use std::{ffi::c_void, io};

use windows::Win32::{
    Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, FILETIME, HANDLE, INVALID_HANDLE_VALUE},
    System::Threading::{
        GetProcessTimes, INFINITE, OpenProcess, PROCESS_ACCESS_RIGHTS,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, RegisterWaitForSingleObject,
        UnregisterWaitEx, WT_EXECUTEONLYONCE,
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

    /// Calls `call` on a thread of Windows once the process has ended, also when that was long
    /// ago, unless the answer is dropped before. An error says that it cannot be known.
    pub fn on_end(self, call: impl Fn() + Send + Sync + 'static) -> io::Result<End> {
        let rights = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;
        let process = match open(self.pid, rights) {
            Ok(process) => process,
            Err(e) if e.code() == ERROR_INVALID_PARAMETER.to_hresult() => {
                call();
                return Ok(End::default());
            }
            Err(e) => return Err(e.into()),
        };
        if started(process.0)? != self.started {
            call();
            return Ok(End::default());
        }
        let call: Box<Call> = Box::new(Box::new(call));
        let mut wait = HANDLE::default();
        // SAFETY: the process handle and `call` live in the answer, whose drop ends the wait first.
        unsafe {
            RegisterWaitForSingleObject(
                &mut wait,
                process.0,
                Some(over),
                Some((&raw const *call).cast()),
                INFINITE,
                WT_EXECUTEONLYONCE,
            )?;
        }
        Ok(End(Some(Wait {
            wait,
            _process: process,
            _call: call,
        })))
    }
}

type Call = Box<dyn Fn() + Send + Sync>;

/// A wait of [`Process::on_end`], which ends when this is dropped. Never drop it in its own call.
#[derive(Default)]
pub struct End(#[allow(dead_code, reason = "held for its drop")] Option<Wait>);

struct Wait {
    wait: HANDLE,
    _process: Open,
    _call: Box<Call>,
}

impl Drop for Wait {
    fn drop(&mut self) {
        // SAFETY: registered for this value alone; returns once no call of it runs any more.
        let _ = unsafe { UnregisterWaitEx(self.wait, Some(INVALID_HANDLE_VALUE)) };
    }
}

unsafe extern "system" fn over(call: *mut c_void, _: u8) {
    // SAFETY: the context given with this function, which outlives the wait.
    let call = unsafe { &*call.cast::<Call>() };
    call();
}

#[cfg(test)]
mod tests {
    use std::{
        process::{Command, Stdio},
        sync::mpsc,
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
        let wait = |process: Process, name: &'static str| {
            let tx = tx.clone();
            process.on_end(move || tx.send(name).unwrap()).unwrap()
        };
        let _end = wait(process, "ended");
        drop(wait(process, "dropped"));
        assert!(ended.recv_timeout(Duration::from_millis(300)).is_err());
        // Another run under the same number is over at once.
        let _other = wait(Process::new(process.pid, process.started + 1), "other");
        assert_eq!(ended.try_recv(), Ok("other"));
        drop(child.stdin.take());
        assert_eq!(ended.recv_timeout(Duration::from_secs(30)), Ok("ended"));
        child.wait().unwrap();
        drop(child);
        let _late = wait(process, "late");
        assert_eq!(ended.recv_timeout(Duration::from_secs(30)), Ok("late"));
        assert!(
            ended.try_recv().is_err(),
            "each once, and none that was dropped"
        );
    }
}
