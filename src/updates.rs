//! Finds newer versions of Stepon on GitHub, verifies their checksum, and replaces the program.

use std::{
    env::consts::EXE_SUFFIX,
    fs, io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Mutex,
};

use serde::Deserialize;
use sha2::{Digest, Sha256};

const LATEST: &str = "https://api.github.com/repos/Pekururu/Stepon/releases/latest";
/// Every release needs the tag `v<version>`, as in `Cargo.toml`, and the bare program for each
/// platform under these names. Drafts and pre-releases are not offered.
const ASSET: Option<&str> = if cfg!(all(windows, target_arch = "x86_64")) {
    Some("stepon-windows-x86_64.exe")
} else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
    Some("stepon-linux-x86_64")
} else {
    None
};
const MAX_PROGRAM: u64 = 200 * 1024 * 1024;
const MAX_RELEASE: u64 = 1024 * 1024;

/// The replaced program, to start once this window has let go of its lock.
static RESTART: Mutex<Option<PathBuf>> = Mutex::new(None);

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    html_url: String,
    assets: Vec<Asset>,
}

#[derive(Clone, Debug, Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    /// `sha256:<hex>`, calculated by GitHub.
    digest: Option<String>,
}

/// A version newer than this one.
#[derive(Clone, Debug)]
pub struct Update {
    pub version: String,
    /// The page of the release.
    pub page: String,
    program: Option<Asset>,
}

impl Update {
    /// False where releases have no program for this system: then only the page helps.
    pub fn can_install(&self) -> bool {
        self.program.is_some()
    }
}

/// Where to ask for the latest release. Development builds and tests don't ask GitHub;
/// `STEPON_UPDATES` can give them another address.
pub fn address() -> Option<String> {
    if cfg!(debug_assertions) {
        std::env::var("STEPON_UPDATES").ok()
    } else {
        Some(LATEST.into())
    }
}

/// The latest release, if it is newer than this version and complete for this system.
pub fn find(address: &str) -> Result<Option<Update>, String> {
    let mut command = curl(address, MAX_RELEASE, 20);
    let output = command.stdout(Stdio::piped()).output();
    let output = output.map_err(|error| format!("curl did not start: {error}"))?;
    check(output.status, &output.stderr)?;
    let release = serde_json::from_slice(&output.stdout).map_err(|error| error.to_string())?;
    Ok(newer(release, env!("CARGO_PKG_VERSION"), ASSET))
}

fn newer(release: Release, current: &str, asset: Option<&str>) -> Option<Update> {
    let version = release.tag_name.trim_start_matches('v').to_owned();
    let program = asset.and_then(|name| release.assets.into_iter().find(|a| a.name == name));
    // A release whose files are still uploading is offered later.
    let complete = asset.is_none() || program.is_some();
    (complete && number(&version)? > number(current)?).then_some(Update {
        version,
        page: release.html_url,
        program,
    })
}

fn number(version: &str) -> Option<Vec<u32>> {
    version.split('.').map(|part| part.parse().ok()).collect()
}

fn curl(address: &str, limit: u64, seconds: u32) -> Command {
    let mut command = Command::new(if cfg!(windows) { "curl.exe" } else { "curl" });
    // A user's own curl settings must not weaken this.
    command.args(["--disable", "--silent", "--show-error", "--location"]);
    command.args(["--fail", "--connect-timeout", "10"]);
    if !cfg!(debug_assertions) {
        command.args(["--proto", "=https", "--proto-redir", "=https"]);
    }
    command
        .args(["--max-time", &seconds.to_string()])
        .args(["--max-filesize", &limit.to_string()])
        .args([
            "--user-agent",
            concat!("Stepon/", env!("CARGO_PKG_VERSION")),
        ])
        .args(["--url", address])
        .stdin(Stdio::null())
        .stderr(Stdio::piped());
    hide(&mut command);
    command
}

fn hide(command: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = command;
}

fn check(status: std::process::ExitStatus, message: &[u8]) -> Result<(), String> {
    if status.success() {
        return Ok(());
    }
    let message = String::from_utf8_lossy(message);
    Err(format!("the download failed: {}", message.trim()))
}

/// The download, next to the program so replacing it is one rename.
fn staged(program: &Path) -> PathBuf {
    program.with_file_name(format!("stepon-update{EXE_SUFFIX}"))
}

/// Windows can't overwrite a running program, only move it aside.
fn old(program: &Path) -> PathBuf {
    program.with_file_name(format!("stepon-old{EXE_SUFFIX}"))
}

/// Downloads the update next to `program`, and replaces it once the checksum matches and the
/// new version starts. Until then `program` stays as it is.
pub fn install(update: &Update, program: &Path) -> Result<(), String> {
    let asset = update.program.as_ref();
    let asset = asset.ok_or("the release has no program for this system")?;
    let expected = asset.digest.as_deref();
    let expected = expected
        .and_then(|digest| digest.strip_prefix("sha256:"))
        .ok_or("GitHub gave no checksum")?;
    let new = staged(program);
    let result = (|| {
        let _ = fs::remove_file(&new);
        // Tells apart a read-only folder and a failed download.
        fs::File::create(&new).map_err(|error| {
            let folder = program.parent().unwrap_or(program).display();
            format!("Stepon can't write to {folder}: {error}")
        })?;
        let mut command = curl(&asset.browser_download_url, MAX_PROGRAM, 15 * 60);
        let output = command.arg("--output").arg(&new).output();
        let output = output.map_err(|error| format!("curl did not start: {error}"))?;
        check(output.status, &output.stderr)?;
        let found = sha256(&new).map_err(|error| error.to_string())?;
        if !found.eq_ignore_ascii_case(expected) {
            return Err("the download was damaged on the way, try again".into());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&new, fs::Permissions::from_mode(0o755))
                .map_err(|error| error.to_string())?;
        }
        let mut trial = Command::new(&new);
        trial.arg("--version").stdin(Stdio::null());
        trial.stdout(Stdio::null()).stderr(Stdio::null());
        hide(&mut trial);
        if !trial.status().is_ok_and(|status| status.success()) {
            return Err("the new version doesn't start on this system".into());
        }
        replace(&new, program).map_err(|error| error.to_string())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&new);
    }
    result
}

fn sha256(path: &Path) -> io::Result<String> {
    let mut hash = Sha256::new();
    let mut file = fs::File::open(path)?;
    let mut buffer = vec![0; 1 << 16];
    loop {
        let count = io::Read::read(&mut file, &mut buffer)?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
    }
    Ok(hash
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

fn replace(new: &Path, program: &Path) -> io::Result<()> {
    if !cfg!(windows) {
        return fs::rename(new, program);
    }
    let old = old(program);
    let _ = fs::remove_file(&old);
    fs::rename(program, &old)?;
    fs::rename(new, program).inspect_err(|_| {
        let _ = fs::rename(&old, program);
    })
}

/// Removes what an earlier update left next to the program.
pub fn clean_up() {
    if let Ok(program) = std::env::current_exe() {
        let _ = fs::remove_file(old(&program));
        let _ = fs::remove_file(staged(&program));
    }
}

/// Starts `program` when the window has closed.
pub fn restart_later(program: PathBuf) {
    *RESTART.lock().unwrap() = Some(program);
}

/// Starts the updated program with the arguments this one got. Call it after the instance lock
/// is released.
pub fn restart() {
    if let Some(program) = RESTART.lock().unwrap().take()
        && let Err(error) = Command::new(&program)
            .args(std::env::args_os().skip(1))
            .spawn()
    {
        eprintln!("stepon: could not start {}: {error}", program.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str, asset: &str) -> Release {
        serde_json::from_value(serde_json::json!({
            "tag_name": tag,
            "html_url": "https://example.org/release",
            "assets": [{ "name": asset, "browser_download_url": "https://example.org/program" }],
        }))
        .unwrap()
    }

    #[test]
    fn offers_only_newer_and_complete_versions() {
        let offered = |tag| newer(release(tag, "program"), "0.9.1", Some("program"));
        assert_eq!(offered("v0.10.0").unwrap().version, "0.10.0");
        for tag in ["v0.9.1", "v0.9.0", "nightly"] {
            assert!(offered(tag).is_none(), "{tag}");
        }
        assert!(newer(release("v1.0.0", "other"), "0.9.1", Some("program")).is_none());
        // Without a program for this system, only the page is offered.
        let page = newer(release("v1.0.0", "other"), "0.9.1", None).unwrap();
        assert!(!page.can_install());
    }

    #[test]
    fn replaces_the_program_only_with_a_verified_download() {
        let home = tempfile::tempdir().unwrap();
        let program = home.path().join(format!("stepon{EXE_SUFFIX}"));
        fs::write(&program, "old").unwrap();
        // Any small program that accepts `--version` will do.
        let source = home.path().join("download");
        if cfg!(windows) {
            let curl = r"C:\Windows\System32\curl.exe";
            fs::copy(curl, &source).unwrap();
        } else {
            fs::write(&source, "#!/bin/sh\nexit 0\n").unwrap();
        }
        let path = source.display().to_string().replace('\\', "/");
        let digest = format!("sha256:{}", sha256(&source).unwrap());
        let update = |digest: Option<String>| Update {
            version: "9.0.0".into(),
            page: String::new(),
            program: Some(Asset {
                name: "program".into(),
                browser_download_url: format!("file:///{}", path.trim_start_matches('/')),
                digest,
            }),
        };
        let untouched = || {
            assert_eq!(fs::read(&program).unwrap(), b"old");
            assert!(!staged(&program).exists());
        };
        let error = install(&update(None), &program).unwrap_err();
        assert!(error.contains("no checksum"), "{error}");
        untouched();
        let error = install(&update(Some("sha256:00".into())), &program).unwrap_err();
        assert!(error.contains("damaged"), "{error}");
        untouched();
        install(&update(Some(digest)), &program).unwrap();
        assert_eq!(fs::read(&program).unwrap(), fs::read(&source).unwrap());
        assert!(!staged(&program).exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_version_that_does_not_start_is_refused() {
        let home = tempfile::tempdir().unwrap();
        let program = home.path().join("stepon");
        fs::write(&program, "old").unwrap();
        let source = home.path().join("download");
        fs::write(&source, "#!/bin/sh\nexit 1\n").unwrap();
        let update = Update {
            version: "9.0.0".into(),
            page: String::new(),
            program: Some(Asset {
                name: "program".into(),
                browser_download_url: format!("file://{}", source.display()),
                digest: Some(format!("sha256:{}", sha256(&source).unwrap())),
            }),
        };
        let error = install(&update, &program).unwrap_err();
        assert!(error.contains("doesn't start"), "{error}");
        assert_eq!(fs::read(&program).unwrap(), b"old");
    }
}
