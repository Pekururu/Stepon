//! Cross-platform single-instance lock for the Stepon GUI window so two windows cannot
//! fight over `ServerManager` child processes or `config.toml`.

use std::{
    fs::{self, File, OpenOptions},
    io,
    path::Path,
};

use fs2::FileExt;

const LOCK_NAME: &str = ".stepon.gui.lock";

/// Exclusive GUI instance lock held for the lifetime of the desktop app.
pub struct InstanceLock(File);

impl Drop for InstanceLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// Acquires the single-instance lock in `config_dir`.
/// Returns `Ok(Some(lock))` if this process owns the GUI lock, or `Ok(None)` if another
/// Stepon GUI instance is already running.
pub fn acquire(config_dir: &Path) -> Result<Option<InstanceLock>, String> {
    fs::create_dir_all(config_dir)
        .map_err(|e| format!("Could not create {}: {e}", config_dir.display()))?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(config_dir.join(LOCK_NAME))
        .map_err(|e| format!("Could not open instance lock: {e}"))?;
    loop {
        match file.try_lock_exclusive() {
            Ok(()) => return Ok(Some(InstanceLock(file))),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(None),
            Err(e) => {
                #[cfg(windows)]
                if matches!(e.raw_os_error(), Some(32 | 33)) {
                    return Ok(None);
                }
                return Err(format!("Could not lock instance file: {e}"));
            }
        }
    }
}
