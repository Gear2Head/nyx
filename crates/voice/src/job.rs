//! Child servers live in a kill-on-close job object, so they die with Nyx and cannot hog RAM.

use std::os::windows::{io::AsRawHandle, process::CommandExt};
use std::process::{Child, Command};

use windows::Win32::Foundation::{CloseHandle, E_FAIL, HANDLE};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOB_OBJECT_LIMIT_PROCESS_MEMORY, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, SetInformationJobObject,
};
use windows::Win32::System::Threading::{
    CREATE_SUSPENDED, OpenThread, PROCESS_CREATION_FLAGS, ResumeThread, THREAD_SUSPEND_RESUME,
};

/// Closing the last handle kills every process in the job.
pub struct Job(HANDLE);

// SAFETY: a job handle is a kernel object handle, usable from any thread.
unsafe impl Send for Job {}

impl Drop for Job {
    fn drop(&mut self) {
        // A failure leaves only a handle behind.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

impl Job {
    /// A kill-on-close job that also kills any process committing more than `ram_limit` bytes.
    pub fn new(ram_limit: usize) -> windows::core::Result<Self> {
        unsafe {
            let job = Self(CreateJobObjectW(None, None)?);
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags =
                JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_PROCESS_MEMORY;
            limits.ProcessMemoryLimit = ram_limit;
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )?;
            Ok(job)
        }
    }

    pub fn assign(&self, child: &Child) -> windows::core::Result<()> {
        unsafe { AssignProcessToJobObject(self.0, HANDLE(child.as_raw_handle())) }
    }
}

/// Starts `command` with `flags` inside a new job. The child starts suspended and runs only once
/// it is in the job, so nothing it starts can slip out; it is killed again if that fails.
pub fn spawn(
    command: &mut Command,
    flags: PROCESS_CREATION_FLAGS,
    ram_limit: usize,
) -> Result<(Child, Job), String> {
    let job = Job::new(ram_limit).map_err(|error| format!("iş nesnesi: {error}"))?;
    let mut child = command
        .creation_flags((flags | CREATE_SUSPENDED).0)
        .spawn()
        .map_err(|error| error.to_string())?;
    if let Err(error) = job.assign(&child).and_then(|()| resume(child.id())) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!("iş nesnesi: {error}"));
    }
    Ok((child, job))
}

/// Resumes the threads of the suspended process `pid`; a new process has only its main thread.
fn resume(pid: u32) -> windows::core::Result<()> {
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0)?;
        let mut entry = THREADENTRY32 {
            dwSize: size_of::<THREADENTRY32>() as u32,
            ..Default::default()
        };
        let mut resumed = false;
        let mut more = Thread32First(snapshot, &raw mut entry).is_ok();
        while more {
            if entry.th32OwnerProcessID == pid
                && let Ok(thread) = OpenThread(THREAD_SUSPEND_RESUME, false, entry.th32ThreadID)
            {
                resumed |= ResumeThread(thread) != u32::MAX;
                let _ = CloseHandle(thread);
            }
            more = Thread32Next(snapshot, &raw mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
        if resumed { Ok(()) } else { Err(E_FAIL.into()) }
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::System::JobObjects::IsProcessInJob;
    use windows::Win32::System::Threading::CREATE_NO_WINDOW;
    use windows::core::BOOL;

    use super::*;

    #[test]
    fn a_child_runs_only_inside_its_job() {
        let mut command = Command::new("cmd.exe");
        command.args(["/c", "exit 7"]);
        let (mut child, job) = spawn(&mut command, CREATE_NO_WINDOW, 64 << 20).unwrap();
        let mut inside = BOOL(0);
        unsafe { IsProcessInJob(HANDLE(child.as_raw_handle()), Some(job.0), &raw mut inside) }
            .unwrap();
        assert!(inside.as_bool());
        assert_eq!(child.wait().unwrap().code(), Some(7), "resumed and ran");
    }
}
