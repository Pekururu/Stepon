//! Processes that outlive the window that started them. A process ID alone is not enough to find
//! one again, because systems reuse IDs, so each is remembered together with its start time.

#[cfg(unix)]
use std::process::{Command, Stdio};
use std::{
    process::Child,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Identity {
    pub pid: u32,
    /// Start time in whatever unit the system uses. Only compared with itself.
    pub started: u64,
}

impl Identity {
    pub fn of(pid: u32) -> Option<Self> {
        started(pid).map(|started| Self { pid, started })
    }

    pub fn alive(&self) -> bool {
        started(self.pid) == Some(self.started)
    }
}

#[cfg(target_os = "linux")]
fn started(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The name in brackets may hold spaces, so count fields after it.
    let (_, rest) = stat.rsplit_once(')')?;
    let mut fields = rest.split_whitespace();
    if matches!(fields.next()?, "Z" | "X") {
        return None;
    }
    fields.nth(18)?.parse().ok()
}

#[cfg(all(unix, not(target_os = "linux")))]
fn started(pid: u32) -> Option<u64> {
    use std::hash::{Hash, Hasher};
    let output = Command::new("ps")
        .args(["-o", "lstart=", "-p", &pid.to_string()])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if text.is_empty() {
        return None;
    }
    let mut hasher = std::hash::DefaultHasher::new();
    text.hash(&mut hasher);
    Some(hasher.finish())
}

#[cfg(windows)]
mod windows {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, FILETIME, HANDLE, STILL_ACTIVE},
        System::Threading::{
            GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
            PROCESS_TERMINATE, TerminateProcess,
        },
    };

    struct Handle(HANDLE);

    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: the handle came from OpenProcess and is closed once.
            unsafe { CloseHandle(self.0) };
        }
    }

    fn open(pid: u32, access: u32) -> Option<Handle> {
        // SAFETY: no pointers are passed; a null handle is checked below.
        let handle = unsafe { OpenProcess(access, 0, pid) };
        (!handle.is_null()).then_some(Handle(handle))
    }

    pub fn started(pid: u32) -> Option<u64> {
        let handle = open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
        let mut code = 0;
        let zero = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
        // SAFETY: the handle is open and every pointer is to a live local.
        let ok = unsafe {
            GetExitCodeProcess(handle.0, &mut code) != 0
                && GetProcessTimes(handle.0, &mut created, &mut exited, &mut kernel, &mut user) != 0
        };
        (ok && code == STILL_ACTIVE as u32)
            .then_some(u64::from(created.dwHighDateTime) << 32 | u64::from(created.dwLowDateTime))
    }

    pub fn terminate(pid: u32) {
        if let Some(handle) = open(pid, PROCESS_TERMINATE) {
            // SAFETY: the handle is open with the right to terminate.
            unsafe { TerminateProcess(handle.0, 1) };
        }
    }
}

#[cfg(windows)]
use windows::started;

#[cfg(unix)]
fn signal(pid: u32, name: &str) {
    let _ = Command::new("kill")
        .args([name, &pid.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// A server process: started here, or found again after a restart of Stepon.
pub enum Proc {
    Child(Child),
    Adopted(Identity),
}

impl Proc {
    pub fn id(&self) -> u32 {
        match self {
            Self::Child(child) => child.id(),
            Self::Adopted(identity) => identity.pid,
        }
    }

    pub fn identity(&self) -> Option<Identity> {
        match self {
            Self::Child(child) => Identity::of(child.id()),
            Self::Adopted(identity) => Some(*identity),
        }
    }

    /// The exit code once it has ended. Adopted processes end without a known one.
    pub fn exited(&mut self) -> Option<Option<i32>> {
        match self {
            Self::Child(child) => child.try_wait().ok().flatten().map(|exit| exit.code()),
            Self::Adopted(identity) => (!identity.alive()).then_some(None),
        }
    }

    /// Asks the process to end, waits for `grace`, then ends it.
    pub fn stop(mut self, grace: Duration) {
        if self.exited().is_some() {
            return;
        }
        #[cfg(unix)]
        signal(self.id(), "-TERM");
        let deadline = Instant::now() + grace;
        while Instant::now() < deadline {
            if self.exited().is_some() {
                return;
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        match &mut self {
            Self::Child(child) => {
                let _ = child.kill();
                let _ = child.wait();
            }
            Self::Adopted(identity) if identity.alive() => {
                #[cfg(unix)]
                signal(identity.pid, "-KILL");
                #[cfg(windows)]
                windows::terminate(identity.pid);
            }
            Self::Adopted(_) => {}
        }
    }
}

/// Shows output in the console the program was started from. Windows gives a program without a
/// console of its own none by default, so command line runs would print nothing.
pub fn attach_console() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
        // SAFETY: takes no pointers. It fails harmlessly when there is no parent console.
        unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
    }
}
