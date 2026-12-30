//! Cross-platform SteamCMD runner for updating Arma 3 Workshop mods (app 107410)
//! and Arma 3 Dedicated Server (app 233780).

use std::{
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use crate::config::Config;

pub const ARMA3_APP_ID: &str = "107410";
pub const ARMA3_SERVER_APP_ID: &str = "233780";

pub enum SteamProgress {
    At(u64, u64),
    Log(String),
}

fn validate_steamcmd(path: &Path) -> Result<(), String> {
    if path.as_os_str().is_empty() {
        return Err("Set the SteamCMD path in Settings first".into());
    }
    if path.components().count() > 1 && !path.is_file() {
        return Err(format!("{} was not found", path.display()));
    }
    Ok(())
}

/// Derives the Steam library root (`+force_install_dir`) from a standard Workshop content path
/// (`.../steamapps/workshop/content/107410` -> `...`).
pub fn workshop_install_dir(workshop_path: &Path) -> Option<PathBuf> {
    let mut parts: Vec<&std::ffi::OsStr> = workshop_path.iter().collect();
    if parts.len() < 4 {
        return None;
    }
    let tail: Vec<String> = parts[parts.len() - 4..]
        .iter()
        .map(|s| s.to_string_lossy().to_lowercase())
        .collect();
    if tail == ["steamapps", "workshop", "content", ARMA3_APP_ID] {
        parts.truncate(parts.len() - 4);
        let root: PathBuf = parts.into_iter().collect();
        if !root.as_os_str().is_empty() {
            return Some(root);
        }
    }
    None
}

/// Builds the batched SteamCMD argument list for downloading/updating Workshop items.
pub fn workshop_args(user: &str, ids: &[String]) -> Vec<String> {
    workshop_args_with_dir(None, user, ids)
}

/// Builds the batched SteamCMD argument list, optionally setting `+force_install_dir`.
pub fn workshop_args_with_dir(
    install_dir: Option<&Path>,
    user: &str,
    ids: &[String],
) -> Vec<String> {
    let login = if user.trim().is_empty() {
        "anonymous"
    } else {
        user.trim()
    };
    let mut args = Vec::new();
    if let Some(dir) = install_dir
        && !dir.as_os_str().is_empty()
    {
        args.push("+force_install_dir".into());
        args.push(dir.display().to_string());
    }
    args.push("+login".into());
    args.push(login.into());
    for id in ids {
        args.push("+workshop_download_item".into());
        args.push(ARMA3_APP_ID.into());
        args.push(id.clone());
        args.push("validate".into());
    }
    args.push("+quit".into());
    args
}

/// Builds the SteamCMD argument list for updating Arma 3 Dedicated Server (app 233780).
pub fn server_update_args(install_dir: &Path, user: &str) -> Vec<String> {
    let login = if user.trim().is_empty() {
        "anonymous"
    } else {
        user.trim()
    };
    vec![
        "+force_install_dir".into(),
        install_dir.display().to_string(),
        "+login".into(),
        login.into(),
        "+app_update".into(),
        ARMA3_SERVER_APP_ID.into(),
        "validate".into(),
        "+quit".into(),
    ]
}

fn run_steamcmd(
    steamcmd: &Path,
    args: &[String],
    total: u64,
    cancel: &AtomicBool,
    report: &(dyn Fn(SteamProgress) + Sync),
) -> Result<(), String> {
    validate_steamcmd(steamcmd)?;
    let mut command = Command::new(steamcmd);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command
        .spawn()
        .map_err(|error| format!("Could not start SteamCMD ({}): {error}", steamcmd.display()))?;

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let completed = AtomicU64::new(0);
    let report_lock = Mutex::new(());
    let emit = |progress: SteamProgress| {
        let _guard = report_lock.lock().unwrap();
        report(progress);
    };
    // Keep cancellation responsive during login and other silent phases.
    let failed = AtomicBool::new(false);
    let drain = |reader: &mut dyn BufRead, prefix: &str| {
        for line in reader.lines().map_while(Result::ok) {
            let text = line.trim();
            if text.is_empty() {
                continue;
            }
            if text.starts_with("ERROR!") || text.starts_with("FAILED (") {
                failed.store(true, Ordering::Relaxed);
            }
            if text.contains("Success. Downloaded item") || text.contains("Success! App") {
                let now = (completed.fetch_add(1, Ordering::Relaxed) + 1).min(total.max(1));
                emit(SteamProgress::At(now, total.max(1)));
            }
            emit(SteamProgress::Log(format!("{prefix}{text}")));
        }
    };
    let status = std::thread::scope(|scope| {
        if let Some(stderr) = stderr {
            let read = &drain;
            scope.spawn(move || read(&mut BufReader::new(stderr), "stderr  "));
        }
        if let Some(stdout) = stdout {
            let read = &drain;
            scope.spawn(move || read(&mut BufReader::new(stdout), ""));
        }
        loop {
            if cancel.load(Ordering::Relaxed) {
                let _ = child.kill();
                let _ = child.wait();
                return Err("SteamCMD cancelled".to_owned());
            }
            if let Some(status) = child
                .try_wait()
                .map_err(|e| format!("SteamCMD failed: {e}"))?
            {
                return Ok(status);
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    })?;
    if failed.load(Ordering::Relaxed) {
        return Err("SteamCMD reported a failure. Check the log and authenticate in a terminal if required.".into());
    }
    if status.success() {
        Ok(())
    } else {
        Err(format!(
            "SteamCMD exited with status {}",
            status
                .code()
                .map_or_else(|| "signal".into(), |c| c.to_string())
        ))
    }
}

/// Updates all requested Arma 3 Workshop items in a single batched SteamCMD session.
pub fn update_workshop(
    config: &Config,
    ids: &[String],
    cancel: &AtomicBool,
    report: &(dyn Fn(SteamProgress) + Sync),
) -> Result<usize, String> {
    if ids.is_empty() {
        return Err("There are no Workshop items to update".into());
    }
    let install_dir = workshop_install_dir(&config.paths.workshop);
    let login = config.options.steamcmd_user.trim();
    if login.is_empty() || login.eq_ignore_ascii_case("anonymous") {
        report(SteamProgress::Log(
            "warn    Arma 3 Workshop (107410) usually requires a real Steam account login in Settings (not 'anonymous')".into(),
        ));
    }
    if let Some(dir) = &install_dir {
        report(SteamProgress::Log(format!(
            "steamcmd targeting {}",
            dir.display()
        )));
    }
    let args = workshop_args_with_dir(install_dir.as_deref(), &config.options.steamcmd_user, ids);
    report(SteamProgress::Log(format!(
        "steamcmd updating {} Workshop item(s) as {}",
        ids.len(),
        config.options.steamcmd_user
    )));
    run_steamcmd(
        &config.paths.steamcmd,
        &args,
        ids.len() as u64,
        cancel,
        report,
    )?;
    Ok(ids.len())
}

/// Updates the Arma 3 Dedicated Server installation via SteamCMD (app 233780).
pub fn update_server(
    config: &Config,
    cancel: &AtomicBool,
    report: &(dyn Fn(SteamProgress) + Sync),
) -> Result<(), String> {
    let install_dir = config
        .paths
        .server_exe
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .or_else(|| config.paths.server_keys.parent())
        .ok_or_else(|| "Set the Arma 3 Server executable or server keys folder first".to_owned())?;
    let args = server_update_args(install_dir, &config.options.steamcmd_user);
    report(SteamProgress::Log(format!(
        "steamcmd updating Arma 3 Server in {}",
        install_dir.display()
    )));
    run_steamcmd(&config.paths.steamcmd, &args, 1, cancel, report)
}

/// Install Valve's bootstrapper into a new directory only. Never unpack into
/// an existing Steam library or an operator-selected executable's parent.
pub fn bootstrap(dir: &Path, cancel: &AtomicBool) -> Result<PathBuf, String> {
    if !cfg!(any(target_os = "linux", windows)) {
        return Err("Select an existing SteamCMD installation on this platform".into());
    }
    let archive = if cfg!(windows) {
        "steamcmd.zip"
    } else {
        "steamcmd_linux.tar.gz"
    };
    let url = format!("https://steamcdn-a.akamaihd.net/client/installer/{archive}");
    std::fs::create_dir(dir).map_err(|e| {
        format!("Choose a new SteamCMD folder or locate the existing launcher: {e}")
    })?;
    let result = (|| {
        let run = |cmd: &mut Command| -> Result<(), String> {
            if cancel.load(Ordering::Relaxed) {
                return Err("Installation cancelled".into());
            }
            let output = cmd
                .current_dir(dir)
                .output()
                .map_err(|e| format!("Installation needs curl and tar: {e}"))?;
            if !output.status.success() {
                return Err(format!(
                    "Installer failed: {}",
                    String::from_utf8_lossy(&output.stderr)
                ));
            }
            Ok(())
        };
        run(Command::new("curl").args([
            "-q",
            "--fail",
            "--silent",
            "--show-error",
            "--max-time",
            "120",
            "--proto",
            "=https",
            "--output",
            archive,
            &url,
        ]))?;
        run(Command::new("tar").args(["-xf", archive]))?;
        let exe = dir.join(crate::setup::steam_binary());
        if !exe.is_file() {
            return Err("Archive did not contain SteamCMD".into());
        }
        let _ = std::fs::remove_file(dir.join(archive));
        Ok(exe)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(dir.join(archive));
        let _ = std::fs::remove_dir(dir);
    }
    result
}
