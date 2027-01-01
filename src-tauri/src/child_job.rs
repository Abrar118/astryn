//! Keeps spawned helper servers tied to Astryn's lifetime.
//!
//! On Windows the child is placed in a Job Object configured with
//! `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, so the child and every descendant it
//! spawns end when the guard is dropped or if Astryn crashes. On Unix the child
//! starts in its own process group and the whole group is killed on drop.

use std::process::{Child, ChildStderr, Command, ExitStatus};
use std::time::{Duration, Instant};

const POLL_INTERVAL: Duration = Duration::from_millis(20);

#[cfg(unix)]
const SIGTERM: i32 = 15;
#[cfg(unix)]
const SIGKILL: i32 = 9;

#[cfg(unix)]
extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
}

#[cfg(unix)]
fn kill_group(pid: u32, sig: i32) {
    if let Ok(pgid) = i32::try_from(pid) {
        if pgid > 0 {
            // SAFETY: `kill(-pgid, sig)` sends a signal to the dedicated process
            // group created by `process_group(0)` while `exit_status` is still
            // `None`, so the child has not been reaped and its pgid cannot have
            // been reused.
            unsafe {
                let _ = kill(-pgid, sig);
            }
        }
    }
}

#[cfg(windows)]
struct JobHandle(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
// SAFETY: A Windows Job Object HANDLE is an opaque kernel handle that can be
// safely transferred across threads and closed once from `Drop`.
unsafe impl Send for JobHandle {}

#[cfg(windows)]
// SAFETY: Only kernel-synchronized Job Object calls operate on the handle,
// and `Drop` requires exclusive `&mut self`.
unsafe impl Sync for JobHandle {}

#[cfg(windows)]
impl JobHandle {
    fn new() -> std::io::Result<Self> {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::JobObjects::{
            CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        };

        // SAFETY: Passing null pointers creates an unnamed job object with default
        // (non-inheritable) security attributes. We check for null before use.
        let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if handle.is_null() {
            return Err(std::io::Error::last_os_error());
        }

        // SAFETY: `JOBOBJECT_EXTENDED_LIMIT_INFORMATION` is a plain C struct where
        // all-zero bytes is a valid initial state.
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;

        // SAFETY: `handle` is a valid job object handle created above, `info` is
        // properly initialized and lives for the duration of the call, and the
        // size matches `JOBOBJECT_EXTENDED_LIMIT_INFORMATION`.
        let ok = unsafe {
            SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if ok == 0 {
            let err = std::io::Error::last_os_error();
            // SAFETY: `handle` is valid and will not be used again after closing.
            unsafe {
                CloseHandle(handle);
            }
            return Err(err);
        }

        Ok(Self(handle))
    }

    fn assign(&self, child: &Child) -> std::io::Result<()> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Foundation::HANDLE;
        use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;

        let proc_handle = child.as_raw_handle() as HANDLE;
        // SAFETY: `self.0` is a valid job object handle owned by `self`, and
        // `proc_handle` is a valid process handle owned by `child` for the
        // duration of this call.
        let ok = unsafe { AssignProcessToJobObject(self.0, proc_handle) };
        if ok == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }

    fn terminate(&self, exit_code: u32) {
        use windows_sys::Win32::System::JobObjects::TerminateJobObject;

        // SAFETY: `self.0` is a valid job object handle owned by `self`.
        unsafe {
            let _ = TerminateJobObject(self.0, exit_code);
        }
    }
}

#[cfg(windows)]
impl Drop for JobHandle {
    fn drop(&mut self) {
        use windows_sys::Win32::Foundation::CloseHandle;

        if !self.0.is_null() {
            // SAFETY: `self.0` is owned exclusively by this `JobHandle` and is
            // closed exactly once here. Because `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`
            // is set, closing the last handle also ends any remaining processes
            // in the job.
            unsafe {
                CloseHandle(self.0);
            }
            self.0 = std::ptr::null_mut();
        }
    }
}

/// Owns a spawned child process and tears down its entire process tree on stop
/// or drop.
pub struct ChildJob {
    child: Child,
    #[cfg(windows)]
    job: Option<JobHandle>,
    exit_status: Option<ExitStatus>,
}

impl ChildJob {
    /// Spawn `cmd` inside a Windows Job Object (`KILL_ON_JOB_CLOSE`) or a
    /// dedicated Unix process group.
    pub fn spawn(mut cmd: Command) -> std::io::Result<Self> {
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }

        let mut child = cmd.spawn()?;

        #[cfg(windows)]
        {
            let job = match JobHandle::new().and_then(|j| {
                j.assign(&child)?;
                Ok(j)
            }) {
                Ok(j) => j,
                Err(err) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(err);
                }
            };
            Ok(Self {
                child,
                job: Some(job),
                exit_status: None,
            })
        }

        #[cfg(not(windows))]
        {
            Ok(Self {
                child,
                exit_status: None,
            })
        }
    }

    pub fn take_stderr(&mut self) -> Option<ChildStderr> {
        self.child.stderr.take()
    }

    pub fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>> {
        if let Some(status) = self.exit_status {
            return Ok(Some(status));
        }
        let status = self.child.try_wait()?;
        if let Some(s) = status {
            self.exit_status = Some(s);
        }
        Ok(status)
    }

    fn wait_up_to(&mut self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            match self.child.try_wait() {
                Ok(Some(status)) => {
                    self.exit_status = Some(status);
                    return true;
                }
                Ok(None) => {}
                Err(_) => return true,
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            std::thread::sleep(POLL_INTERVAL.min(deadline - now));
        }
    }

    /// End the process and all its children, waiting at most `timeout` for the
    /// root process to exit.
    pub fn terminate_and_wait(&mut self, timeout: Duration) {
        if self.exit_status.is_some() {
            #[cfg(windows)]
            {
                self.job.take();
            }
            return;
        }

        #[cfg(windows)]
        {
            let job = self.job.take();
            if let Some(ref j) = job {
                j.terminate(1);
            } else {
                let _ = self.child.kill();
            }
            let _ = self.wait_up_to(timeout);
            drop(job);
        }

        #[cfg(unix)]
        {
            let graceful = Duration::from_secs(2).min(timeout / 2);
            kill_group(self.child.id(), SIGTERM);
            if !self.wait_up_to(graceful) {
                kill_group(self.child.id(), SIGKILL);
                let _ = self.wait_up_to(timeout.saturating_sub(graceful));
            }
        }

        #[cfg(not(any(windows, unix)))]
        {
            let _ = self.child.kill();
            let _ = self.wait_up_to(timeout);
        }
    }
}

impl Drop for ChildJob {
    fn drop(&mut self) {
        if self.exit_status.is_some() {
            return;
        }

        #[cfg(windows)]
        {
            if let Some(job) = self.job.take() {
                job.terminate(1);
                drop(job);
            } else {
                let _ = self.child.kill();
            }
            let _ = self.child.wait();
        }

        #[cfg(unix)]
        {
            kill_group(self.child.id(), SIGKILL);
            let _ = self.child.wait();
        }

        #[cfg(not(any(windows, unix)))]
        {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}
