//! Cross-platform Arma 3 Dedicated Server process manager, `-mod=` / `-serverMod=` builder,
//! crash auto-restart, and live `.rpt` log tailer.

use std::{
    collections::{HashMap, VecDeque},
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread::JoinHandle,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

use crate::{
    config::{self, Config, Modset, ServerProfile, join_rel, workshop_id},
    proc::{Identity, Proc},
    rcon,
};

const MAX_RPT_LINES: usize = 400;
/// Waits between restarts of a server that keeps crashing, in seconds. After the last one it
/// stays down: something is wrong that a restart doesn't fix.
const RESTART_DELAYS: [u64; 5] = [3, 10, 30, 60, 120];
/// Running this long counts as recovered.
const STABLE_AFTER: Duration = Duration::from_secs(600);
const RUNNING_FILE: &str = "running.json";
const MAX_HEADLESS_CLIENTS: u8 = 6;
/// Arma 3 Dedicated Server uses 6 consecutive UDP ports: game (`+0`), Steam query (`+1`),
/// Steam (`+2`), VON (`+3`), BattlEye (`+4`), and `+5` reserve.
pub const ARMA_PORT_SPAN: u16 = 6;

/// Resolves a regular client+server `-mod=` path (never searches `paths.server_mods`).
pub fn resolve_regular_mod_path(config: &Config, repository: &str, raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    let candidate = Path::new(trimmed);
    if candidate.is_absolute() {
        return candidate.to_path_buf();
    }
    if !repository.is_empty() {
        let in_repo = join_rel(&config.paths.repos.join(repository), trimmed);
        if in_repo.exists() {
            return in_repo;
        }
    }
    let in_output = join_rel(&config.paths.output, trimmed);
    if in_output.exists() {
        return in_output;
    }
    if workshop_id(trimmed).is_some() {
        let in_workshop = join_rel(&config.paths.workshop, trimmed);
        if in_workshop.exists() {
            return in_workshop;
        }
    }
    let in_sources = join_rel(&config.paths.sources, trimmed);
    if in_sources.exists() {
        return in_sources;
    }
    if !repository.is_empty() {
        join_rel(&config.paths.repos.join(repository), trimmed)
    } else {
        in_output
    }
}

/// Resolves a server-only `-serverMod=` path, prioritizing `paths.server_mods`.
pub fn resolve_server_mod_path(config: &Config, raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    let candidate = Path::new(trimmed);
    if candidate.is_absolute() {
        return candidate.to_path_buf();
    }
    if !config.paths.server_mods.as_os_str().is_empty() {
        let in_server_mods = join_rel(&config.paths.server_mods, trimmed);
        if in_server_mods.exists() {
            return in_server_mods;
        }
    }
    let in_sources = join_rel(&config.paths.sources, trimmed);
    if in_sources.exists() {
        return in_sources;
    }
    if workshop_id(trimmed).is_some() {
        let in_workshop = join_rel(&config.paths.workshop, trimmed);
        if in_workshop.exists() {
            return in_workshop;
        }
    }
    let in_output = join_rel(&config.paths.output, trimmed);
    if in_output.exists() {
        return in_output;
    }
    if !config.paths.server_mods.as_os_str().is_empty() {
        join_rel(&config.paths.server_mods, trimmed)
    } else {
        in_sources
    }
}

fn mod_identity(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().to_lowercase())
        .unwrap_or_else(|| path.to_string_lossy().to_lowercase())
}

/// Splits extra CLI arguments while respecting quoted segments.
fn split_args(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    for ch in raw.chars() {
        match (quote, ch) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => current.push(c),
            (None, '"' | '\'') => quote = Some(ch),
            (None, c) if c.is_whitespace() => {
                if !current.is_empty() {
                    out.push(std::mem::take(&mut current));
                }
            }
            (None, c) => current.push(c),
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

#[derive(Clone, Debug)]
pub struct ResolvedMod {
    pub label: String,
    pub path: PathBuf,
    pub exists: bool,
    pub from_event: bool,
}

#[derive(Clone, Debug)]
pub struct LaunchPlan {
    pub executable: PathBuf,
    pub args: Vec<String>,
    pub regular_mods: Vec<PathBuf>,
    pub server_mods: Vec<PathBuf>,
    pub regular_entries: Vec<ResolvedMod>,
    pub server_entries: Vec<ResolvedMod>,
    pub missing_regular: Vec<String>,
    pub missing_server: Vec<String>,
    pub overlaps: Vec<String>,
}

impl LaunchPlan {
    pub fn has_issues(&self) -> bool {
        !self.missing_regular.is_empty()
            || !self.missing_server.is_empty()
            || !self.overlaps.is_empty()
    }

    pub fn command_preview(&self) -> String {
        let quote = |s: &str| {
            if s.contains([' ', ';', '"']) {
                format!("\"{s}\"")
            } else {
                s.to_owned()
            }
        };
        let mut parts = vec![quote(&self.executable.display().to_string())];
        parts.extend(self.args.iter().map(|arg| quote(arg)));
        parts.join(" ")
    }
}

/// Builds the full Arma 3 Dedicated Server launch command from a [`ServerProfile`].
/// Automatically pulls `-mod=` folders from the linked repository event/addon groups
/// plus `extra_mods`, keeps `server_mods` cleanly separated under `-serverMod=`,
/// and flags missing folders or any overlap between `-mod=` and `-serverMod=`.
pub fn build_launch_plan(config: &Config, profile: &ServerProfile) -> LaunchPlan {
    let executable = if profile.executable.as_os_str().is_empty() {
        config.paths.server_exe.clone()
    } else {
        profile.executable.clone()
    };

    let mut regular_names: Vec<(String, bool)> = Vec::new();
    if !profile.repository.is_empty() && !profile.event.is_empty() {
        let repo_cfg = config.repo_config(&profile.repository);
        for m in repo_cfg.resolve_event_mods(&profile.event, profile.include_default_optionals) {
            regular_names.push((m, true));
        }
    }
    for extra in &profile.extra_mods {
        let trimmed = extra.trim();
        if !trimmed.is_empty()
            && !regular_names
                .iter()
                .any(|(existing, _)| existing.eq_ignore_ascii_case(trimmed))
        {
            regular_names.push((trimmed.to_owned(), false));
        }
    }

    let mut regular_entries = Vec::with_capacity(regular_names.len());
    let mut regular_mods = Vec::with_capacity(regular_names.len());
    let mut missing_regular = Vec::new();
    let mut regular_ids = Vec::with_capacity(regular_names.len());
    for (label, from_event) in regular_names {
        let path = resolve_regular_mod_path(config, &profile.repository, &label);
        let exists = path.is_dir();
        if !exists {
            missing_regular.push(label.clone());
        }
        regular_ids.push(mod_identity(&path));
        regular_mods.push(path.clone());
        regular_entries.push(ResolvedMod {
            label,
            path,
            exists,
            from_event,
        });
    }

    let mut server_entries = Vec::new();
    let mut server_mods = Vec::new();
    let mut missing_server = Vec::new();
    let mut overlaps = Vec::new();
    let mut seen_server: Vec<String> = Vec::new();
    for raw in &profile.server_mods {
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || seen_server
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(trimmed))
        {
            continue;
        }
        seen_server.push(trimmed.to_owned());
        let path = resolve_server_mod_path(config, trimmed);
        let exists = path.is_dir();
        if !exists {
            missing_server.push(trimmed.to_owned());
        }
        let id = mod_identity(&path);
        if regular_ids.contains(&id) {
            overlaps.push(trimmed.to_owned());
        }
        server_mods.push(path.clone());
        server_entries.push(ResolvedMod {
            label: trimmed.to_owned(),
            path,
            exists,
            from_event: false,
        });
    }

    let mut args = Vec::new();
    args.push(format!("-port={}", profile.port));
    if !profile.profile_name.trim().is_empty() {
        args.push(format!("-name={}", profile.profile_name.trim()));
    }
    if !profile.profiles_dir.as_os_str().is_empty() {
        args.push(format!("-profiles={}", profile.profiles_dir.display()));
    }
    if !profile.config_file.as_os_str().is_empty() {
        args.push(format!("-config={}", profile.config_file.display()));
    }
    if !profile.basic_cfg.as_os_str().is_empty() {
        args.push(format!("-cfg={}", profile.basic_cfg.display()));
    }
    if profile.auto_init {
        args.push("-autoInit".into());
    }
    if profile.enable_ht {
        args.push("-enableHT".into());
    }
    if profile.huge_pages {
        args.push("-hugePages".into());
    }
    if profile.file_patching {
        args.push("-filePatching".into());
    }
    if profile.load_mission_to_memory {
        args.push("-loadMissionToMemory".into());
    }
    if profile.limit_fps > 0 {
        args.push(format!("-limitFPS={}", profile.limit_fps));
    }
    if !regular_mods.is_empty() {
        let joined = regular_mods
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(";");
        args.push(format!("-mod={joined}"));
    }
    if !server_mods.is_empty() {
        let joined = server_mods
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(";");
        args.push(format!("-serverMod={joined}"));
    }
    args.extend(split_args(&profile.extra_args));

    LaunchPlan {
        executable,
        args,
        regular_mods,
        server_mods,
        regular_entries,
        server_entries,
        missing_regular,
        missing_server,
        overlaps,
    }
}

/// Detects overlapping 6-port Arma 3 ranges (`port..=port+5`) across configured server profiles.
/// Returns a map from profile name to the conflicting profile names.
pub fn port_conflicts(servers: &[ServerProfile]) -> HashMap<String, Vec<String>> {
    let mut map: HashMap<String, Vec<String>> = HashMap::new();
    for (i, a) in servers.iter().enumerate() {
        let a_start = u32::from(a.port);
        let a_end = a_start + u32::from(ARMA_PORT_SPAN) - 1;
        for b in servers.iter().skip(i + 1) {
            let b_start = u32::from(b.port);
            let b_end = b_start + u32::from(ARMA_PORT_SPAN) - 1;
            if a_start <= b_end && b_start <= a_end {
                map.entry(a.name.clone()).or_default().push(b.name.clone());
                map.entry(b.name.clone()).or_default().push(a.name.clone());
            }
        }
    }
    map
}

/// Each Headless Client logs to a folder of its own, so its `.rpt` can't pass for the server's.
fn hc_profiles_dir(profile: &ServerProfile, hc_index: u8) -> Option<PathBuf> {
    (!profile.profiles_dir.as_os_str().is_empty())
        .then(|| profile.profiles_dir.join(format!("HC{}", hc_index + 1)))
}

/// Builds a Headless Client (`-client`) launch command matching `profile`'s regular `-mod=` list.
/// Server-only mods (`-serverMod=`) are NEVER passed to a Headless Client.
pub fn build_hc_launch_plan(config: &Config, profile: &ServerProfile, hc_index: u8) -> LaunchPlan {
    let base = build_launch_plan(config, profile);
    let mut args = vec![
        "-client".into(),
        "-connect=127.0.0.1".into(),
        format!("-port={}", profile.port),
    ];
    if !profile.hc_password.trim().is_empty() {
        args.push(format!("-password={}", profile.hc_password.trim()));
    }
    let hc_name = if profile.profile_name.trim().is_empty() {
        format!("HC{}", hc_index + 1)
    } else {
        format!("{}_HC{}", profile.profile_name.trim(), hc_index + 1)
    };
    args.push(format!("-name={hc_name}"));
    if let Some(dir) = hc_profiles_dir(profile, hc_index) {
        args.push(format!("-profiles={}", dir.display()));
    }
    if profile.enable_ht {
        args.push("-enableHT".into());
    }
    if profile.huge_pages {
        args.push("-hugePages".into());
    }
    if profile.file_patching {
        args.push("-filePatching".into());
    }
    if !base.regular_mods.is_empty() {
        let joined = base
            .regular_mods
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(";");
        args.push(format!("-mod={joined}"));
    }
    args.extend(split_args(&profile.hc_extra_args));

    LaunchPlan {
        executable: base.executable,
        args,
        regular_mods: base.regular_mods,
        server_mods: Vec::new(),
        regular_entries: base.regular_entries,
        server_entries: Vec::new(),
        missing_regular: base.missing_regular,
        missing_server: Vec::new(),
        overlaps: Vec::new(),
    }
}

/// Incremental `.rpt` file tailer keeping the newest lines in a bounded ring buffer.
#[derive(Default)]
pub struct RptTailer {
    pub active_file: Option<PathBuf>,
    offset: u64,
    partial: String,
    pub lines: VecDeque<String>,
}

impl RptTailer {
    /// Follows the newest log in `search_dirs`.
    pub fn refresh(&mut self, search_dirs: &[PathBuf]) {
        self.follow(newest_rpt(search_dirs, &[]));
        self.read();
    }

    /// Follows the log of the process launched at `launched`: the first one made since then.
    /// Later ones belong to other servers or clients that share the folder.
    fn refresh_launched(&mut self, dirs: &[PathBuf], launched: SystemTime, taken: &[PathBuf]) {
        // File systems round times, and the clock may tick between launch and creation.
        let since = launched - Duration::from_secs(2);
        let current = self.active_file.as_ref().is_some_and(|path| {
            fs::metadata(path).is_ok_and(|meta| created(&meta) >= since)
                && path
                    .parent()
                    .is_some_and(|dir| dirs.iter().any(|d| d == dir))
        });
        if !current {
            let first = rpt_files(dirs)
                .into_iter()
                .filter(|(_, _, path)| !taken.contains(path))
                .filter(|(_, made, _)| *made >= since)
                .min_by_key(|(_, made, _)| *made)
                .map(|(_, _, path)| path);
            self.follow(first);
        }
        self.read();
    }

    fn follow(&mut self, path: Option<PathBuf>) {
        if path != self.active_file {
            self.active_file = path;
            self.offset = 0;
            self.partial.clear();
            self.lines.clear();
        }
    }

    fn read(&mut self) {
        let Some(path) = &self.active_file else {
            return;
        };
        let Ok(mut file) = File::open(path) else {
            return;
        };
        let Ok(meta) = file.metadata() else {
            return;
        };
        let len = meta.len();
        if len < self.offset {
            self.offset = 0;
            self.partial.clear();
            self.lines.clear();
        }
        if len == self.offset {
            return;
        }
        // On first open of a huge existing RPT, start from the last 64 KiB.
        if self.offset == 0 && len > 64 * 1024 {
            self.offset = len - 64 * 1024;
        }
        if file.seek(SeekFrom::Start(self.offset)).is_err() {
            return;
        }
        let mut buf = Vec::new();
        if file.read_to_end(&mut buf).is_err() {
            return;
        }
        self.offset += buf.len() as u64;
        let text = String::from_utf8_lossy(&buf);
        self.partial.push_str(&text);
        while let Some(pos) = self.partial.find('\n') {
            let line = self.partial[..pos].trim_end_matches('\r').to_owned();
            self.partial.drain(..=pos);
            self.lines.push_back(line);
            while self.lines.len() > MAX_RPT_LINES {
                self.lines.pop_front();
            }
        }
    }
}

fn created(meta: &fs::Metadata) -> SystemTime {
    meta.created()
        .or_else(|_| meta.modified())
        .unwrap_or(UNIX_EPOCH)
}

/// Every `.rpt` in `dirs` with its times of change and creation.
fn rpt_files(dirs: &[PathBuf]) -> Vec<(SystemTime, SystemTime, PathBuf)> {
    let mut found = Vec::new();
    for dir in dirs {
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("rpt"))
                && let Ok(meta) = entry.metadata()
                && meta.is_file()
            {
                let modified = meta.modified().unwrap_or(UNIX_EPOCH);
                found.push((modified, created(&meta), path));
            }
        }
    }
    found
}

fn newest_rpt(dirs: &[PathBuf], taken: &[PathBuf]) -> Option<PathBuf> {
    rpt_files(dirs)
        .into_iter()
        .filter(|(_, _, path)| !taken.contains(path))
        .max_by_key(|(modified, _, _)| *modified)
        .map(|(_, _, path)| path)
}

fn server_executable<'a>(config: &'a Config, profile: &'a ServerProfile) -> &'a Path {
    if profile.executable.as_os_str().is_empty() {
        &config.paths.server_exe
    } else {
        &profile.executable
    }
}

fn rpt_dirs(config: &Config, profile: &ServerProfile) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if !profile.profiles_dir.as_os_str().is_empty() {
        dirs.push(profile.profiles_dir.clone());
    }
    if let Some(parent) = server_executable(config, profile).parent()
        && !parent.as_os_str().is_empty()
    {
        dirs.push(parent.to_path_buf());
    }
    dirs
}

/// Where BattlEye reads its settings when the server starts: the folder given with `-bepath`,
/// else `BattlEye` in the profiles folder (Windows) or beside the server (Linux).
pub fn battleye_config(config: &Config, profile: &ServerProfile) -> Option<PathBuf> {
    let file = if cfg!(windows) {
        "BEServer_x64.cfg"
    } else {
        "beserver_x64.cfg"
    };
    let chosen = split_args(&profile.extra_args).into_iter().find_map(|arg| {
        let (name, value) = arg.split_once('=')?;
        name.eq_ignore_ascii_case("-bepath")
            .then(|| PathBuf::from(value))
    });
    let server = server_executable(config, profile).parent()?;
    let folder = match chosen {
        Some(folder) => server.join(folder),
        None if cfg!(windows) && !profile.profiles_dir.as_os_str().is_empty() => {
            server.join(&profile.profiles_dir).join("BattlEye")
        }
        None if cfg!(windows) => server.join("BattlEye"),
        None => server.join("battleye"),
    };
    Some(folder.join(file))
}

/// Gives BattlEye the RCon port and password of `profile`. Without them it never opens the RCon
/// port, so graceful stops and messages can't work. Other settings in the file are kept.
pub fn write_battleye(config: &Config, profile: &ServerProfile) -> Result<(), String> {
    let password = profile.rcon_password.trim();
    if password.is_empty() {
        return Ok(());
    }
    let Some(path) = battleye_config(config, profile) else {
        return Err("The server executable has no folder".into());
    };
    let old = match fs::read(&path) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(format!("Could not read {}: {error}", path.display())),
    };
    let port = rcon::resolve_port(profile);
    let mut lines = vec![
        format!("RConPassword {password}"),
        format!("RConPort {port}"),
    ];
    lines.extend(
        old.lines()
            .filter(|line| {
                let key = line.split_whitespace().next().unwrap_or_default();
                !key.eq_ignore_ascii_case("RConPassword") && !key.eq_ignore_ascii_case("RConPort")
            })
            .map(str::to_owned),
    );
    let text = lines.join("\n") + "\n";
    if text == old {
        return Ok(());
    }
    fs::create_dir_all(path.parent().expect("file in a folder"))
        .and_then(|()| config::write_private(&path, text.as_bytes()))
        .map_err(|error| format!("Could not write {}: {error}", path.display()))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServerStatus {
    Stopped,
    /// Asked to stop, but still shutting down.
    Stopping,
    Running {
        pid: u32,
        uptime_secs: u64,
        restarts: u32,
    },
    Crashed {
        code: Option<i32>,
        restarting: bool,
    },
}

struct Stopping {
    work: JoinHandle<()>,
    /// Start again with the current profile once it has stopped.
    restart: bool,
}

#[derive(Default)]
struct ManagedServer {
    process: Option<Proc>,
    launched: Option<SystemTime>,
    /// Mod folders it was started with, with links resolved.
    mods: Vec<PathBuf>,
    stopping: Option<Stopping>,
    restarts: u32,
    /// Crashes since it last ran for [`STABLE_AFTER`].
    streak: usize,
    crashed: Option<Option<i32>>,
    next_restart: Option<Instant>,
    hcs: Vec<HeadlessClient>,
    rpt: RptTailer,
}

#[derive(Default)]
struct HeadlessClient {
    process: Option<Proc>,
    launched: Option<Instant>,
    streak: usize,
    next_restart: Option<Instant>,
}

impl HeadlessClient {
    fn ended(&mut self, auto_restart: bool) {
        self.process = None;
        if self.launched.is_some_and(|at| at.elapsed() >= STABLE_AFTER) {
            self.streak = 0;
        }
        self.next_restart = RESTART_DELAYS
            .get(self.streak)
            .filter(|_| auto_restart)
            .map(|delay| Instant::now() + Duration::from_secs(*delay));
        self.streak += 1;
    }
}

impl ManagedServer {
    fn active(&self) -> bool {
        self.process.is_some() || self.stopping.is_some()
    }
}

/// What is kept on disk about a running server, so it can be found after Stepon restarts.
#[derive(Serialize, Deserialize)]
struct Running {
    name: String,
    process: Identity,
    /// Unix seconds.
    launched: u64,
    mods: Vec<PathBuf>,
    hcs: Vec<Option<Identity>>,
}

/// Structured event returned by [`ServerManager::poll_events`].
#[derive(Clone, Debug)]
pub struct PollEvent {
    pub notice: Result<String, String>,
    /// Set when a managed server exited unexpectedly: `(profile_name, exit_code, auto_restarting)`.
    pub crash: Option<(String, Option<i32>, bool)>,
    /// Worth a message to admins: the first crash of a series, and giving up on it.
    pub alert: bool,
}

impl PollEvent {
    fn note(notice: Result<String, String>) -> Self {
        Self {
            notice,
            crash: None,
            alert: false,
        }
    }
}

fn spawn_process(executable: &Path, args: &[String]) -> Result<Proc, String> {
    let mut command = Command::new(executable);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(dir) = executable.parent()
        && dir.is_dir()
    {
        command.current_dir(dir);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(unix)]
    {
        // Ctrl+C in the terminal Stepon was started from must not reach the servers.
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    command
        .spawn()
        .map(Proc::Child)
        .map_err(|error| format!("Could not start {}: {error}", executable.display()))
}

/// Ends a server and its Headless Clients. Takes seconds, so the window runs it on a thread.
fn shut_down(server: Option<Proc>, clients: Vec<Proc>, rcon: Option<(u16, String)>) {
    // Headless Clients first, so they disconnect cleanly.
    for client in clients {
        client.stop(Duration::from_millis(500));
    }
    let Some(server) = server else {
        return;
    };
    let mut grace = Duration::from_millis(1200);
    if let Some((port, password)) = rcon {
        let _ = rcon::send_local(port, &password, "say -1 Server shutting down via Stepon...");
        if rcon::send_local(port, &password, "#shutdown").is_ok() {
            grace = Duration::from_secs(4);
        }
    }
    server.stop(grace);
}

#[derive(Default)]
pub struct ServerManager {
    instances: HashMap<String, ManagedServer>,
    /// Where running servers are remembered. `None` keeps them in memory only.
    store: Option<PathBuf>,
    notices: Vec<PollEvent>,
}

impl ServerManager {
    /// Finds the servers an earlier window left running.
    pub fn open(folder: &Path) -> Self {
        let mut manager = Self {
            store: Some(folder.join(RUNNING_FILE)),
            ..Self::default()
        };
        let saved: Vec<Running> = fs::read_to_string(folder.join(RUNNING_FILE))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        for running in saved {
            if !running.process.alive() {
                manager.notices.push(PollEvent::note(Err(format!(
                    "{} stopped while Stepon was closed",
                    running.name
                ))));
                continue;
            }
            let hcs = running
                .hcs
                .into_iter()
                .map(|client| HeadlessClient {
                    process: client.filter(Identity::alive).map(Proc::Adopted),
                    ..Default::default()
                })
                .collect();
            let server = ManagedServer {
                process: Some(Proc::Adopted(running.process)),
                launched: Some(UNIX_EPOCH + Duration::from_secs(running.launched)),
                mods: running.mods,
                hcs,
                ..Default::default()
            };
            manager.instances.insert(running.name, server);
        }
        manager
    }

    fn save(&mut self) {
        let Some(path) = &self.store else {
            return;
        };
        let running: Vec<Running> = self
            .instances
            .iter()
            .filter_map(|(name, entry)| {
                Some(Running {
                    name: name.clone(),
                    process: entry.process.as_ref()?.identity()?,
                    launched: entry
                        .launched?
                        .duration_since(UNIX_EPOCH)
                        .map_or(0, |time| time.as_secs()),
                    mods: entry.mods.clone(),
                    hcs: entry
                        .hcs
                        .iter()
                        .map(|client| client.process.as_ref().and_then(Proc::identity))
                        .collect(),
                })
            })
            .collect();
        let saved = serde_json::to_string_pretty(&running)
            .map_err(|error| error.to_string())
            .and_then(|text| config::write(path, text));
        if let Err(error) = saved {
            self.notices.push(PollEvent::note(Err(error)));
        }
    }

    pub fn start(&mut self, config: &Config, profile: &ServerProfile) -> Result<u32, String> {
        let pid = self.launch(config, profile)?;
        if let Some(entry) = self.instances.get_mut(&profile.name) {
            entry.streak = 0;
        }
        Ok(pid)
    }

    fn launch(&mut self, config: &Config, profile: &ServerProfile) -> Result<u32, String> {
        let plan = build_launch_plan(config, profile);
        if plan.executable.as_os_str().is_empty() {
            return Err("Set the Arma 3 Server executable in Settings or on this profile".into());
        }
        if plan.executable.components().count() > 1 && !plan.executable.is_file() {
            return Err(format!("{} was not found", plan.executable.display()));
        }
        let known = |event: &str| {
            let repository = config.repo_config(&profile.repository);
            let mut events = repository.events.iter();
            events.any(|other| other.name.eq_ignore_ascii_case(event))
        };
        if !profile.repository.is_empty() && !profile.event.is_empty() && !known(&profile.event) {
            // Also reached by automatic restarts, which have no preflight.
            return Err(format!(
                "Event {} not found in {}",
                profile.event, profile.repository
            ));
        }
        if !plan.overlaps.is_empty() {
            return Err(format!(
                "Mod(s) listed in both -mod and -serverMod: {}",
                plan.overlaps.join(", ")
            ));
        }
        if !plan.missing_regular.is_empty() || !plan.missing_server.is_empty() {
            let mut missing = Vec::new();
            if !plan.missing_regular.is_empty() {
                missing.push(format!("-mod missing: {}", plan.missing_regular.join(", ")));
            }
            if !plan.missing_server.is_empty() {
                missing.push(format!(
                    "-serverMod missing: {}",
                    plan.missing_server.join(", ")
                ));
            }
            return Err(missing.join(" · "));
        }

        let entry = self.instances.entry(profile.name.clone()).or_default();
        if entry.stopping.is_some() {
            return Err(format!("{} is still stopping", profile.name));
        }
        if let Some(process) = &mut entry.process
            && process.exited().is_none()
        {
            return Err(format!("{} is already running", profile.name));
        }

        if let Err(error) = write_battleye(config, profile) {
            self.notices
                .push(PollEvent::note(Err(format!("RCon won't work: {error}"))));
        }
        let launched = SystemTime::now();
        let process = spawn_process(&plan.executable, &plan.args)?;
        let pid = process.id();
        entry.process = Some(process);
        entry.launched = Some(launched);
        entry.mods = plan
            .regular_mods
            .iter()
            .chain(&plan.server_mods)
            .map(|path| path.canonicalize().unwrap_or_else(|_| path.clone()))
            .collect();
        entry.crashed = None;
        entry.next_restart = None;
        entry.hcs = (0..profile.headless_clients.min(MAX_HEADLESS_CLIENTS))
            .map(|index| {
                let mut client = HeadlessClient::default();
                if start_client(config, profile, index, &mut client).is_err() {
                    client.ended(profile.auto_restart);
                }
                client
            })
            .collect();
        self.save();
        Ok(pid)
    }

    /// Stops a server and any attached Headless Clients.
    pub fn stop(&mut self, name: &str) -> Result<(), String> {
        self.begin(name, None, false);
        self.finish(name);
        Ok(())
    }

    /// Stops a server gracefully: if `profile.rcon_password` is configured, sends a BattlEye
    /// RCon shutdown notice + `#shutdown` and waits briefly before terminating.
    pub fn stop_graceful(&mut self, profile: &ServerProfile) -> Result<(), String> {
        self.begin(&profile.name, Some(profile), false);
        self.finish(&profile.name);
        Ok(())
    }

    /// Like [`Self::stop_graceful`], but returns at once. Polling reports the end of it, and
    /// starts the server again when `restart` is set.
    pub fn begin_stop(&mut self, profile: &ServerProfile, restart: bool) {
        self.begin(&profile.name, Some(profile), restart);
    }

    fn begin(&mut self, name: &str, profile: Option<&ServerProfile>, restart: bool) {
        let Some(entry) = self.instances.get_mut(name) else {
            return;
        };
        entry.next_restart = None;
        entry.crashed = None;
        entry.streak = 0;
        if let Some(stopping) = &mut entry.stopping {
            stopping.restart = restart;
            return;
        }
        let clients: Vec<Proc> = entry
            .hcs
            .drain(..)
            .filter_map(|client| client.process)
            .collect();
        let server = entry.process.take();
        if server.is_none() && clients.is_empty() {
            return;
        }
        let rcon = profile
            .filter(|profile| !profile.rcon_password.trim().is_empty())
            .map(|profile| {
                (
                    rcon::resolve_port(profile),
                    profile.rcon_password.trim().to_owned(),
                )
            });
        entry.stopping = Some(Stopping {
            work: std::thread::spawn(move || shut_down(server, clients, rcon)),
            restart,
        });
    }

    /// Waits for a stop in progress.
    fn finish(&mut self, name: &str) {
        if let Some(entry) = self.instances.get_mut(name)
            && let Some(stopping) = entry.stopping.take()
        {
            let _ = stopping.work.join();
            entry.launched = None;
            self.save();
        }
    }

    pub fn restart(&mut self, config: &Config, profile: &ServerProfile) -> Result<u32, String> {
        self.stop_graceful(profile)?;
        self.start(config, profile)
    }

    /// Safely migrates runtime tracking when a server profile is renamed while running.
    pub fn rename(&mut self, old_name: &str, new_name: &str) {
        if old_name == new_name {
            return;
        }
        if let Some(entry) = self.instances.remove(old_name) {
            self.instances.insert(new_name.to_owned(), entry);
            self.save();
        }
    }

    pub fn stop_all(&mut self) {
        let names: Vec<String> = self.instances.keys().cloned().collect();
        for name in &names {
            self.begin(name, None, false);
        }
        for name in &names {
            self.finish(name);
        }
    }

    /// Starts stopping every server at the same time.
    pub fn begin_stop_all(&mut self, profiles: &[ServerProfile]) {
        let names: Vec<String> = self.instances.keys().cloned().collect();
        for name in names {
            let profile = profiles.iter().find(|profile| profile.name == name);
            self.begin(&name, profile, false);
        }
    }

    /// Servers that run or are still stopping.
    pub fn running_count(&self) -> usize {
        self.instances
            .values()
            .filter(|entry| entry.active())
            .count()
    }

    /// Returns `(running_hcs, target_hcs)` for `name`.
    pub fn hc_counts(&self, name: &str) -> (usize, usize) {
        let Some(entry) = self.instances.get(name) else {
            return (0, 0);
        };
        let up = entry.hcs.iter().filter(|c| c.process.is_some()).count();
        (up, entry.hcs.len())
    }

    /// Returns the names of running servers that load any mod folder built by `modset`
    /// (either directly from `paths.output` / `paths.server_mods` or via repository symlinks).
    pub fn conflicts_with_modset(
        &self,
        config: &Config,
        modset: &Modset,
        only: Option<&str>,
    ) -> Vec<String> {
        let folders: Vec<PathBuf> = modset
            .outputs
            .iter()
            .filter(|output| only.is_none_or(|only| only == output.folder))
            .map(|output| config.output_root(output).join(&output.folder))
            .collect();
        self.users_of(&folders)
    }

    /// The running servers that were started with a mod in one of `folders`.
    pub fn users_of(&self, folders: &[PathBuf]) -> Vec<String> {
        let folders: Vec<PathBuf> = folders
            .iter()
            .map(|path| path.canonicalize().unwrap_or_else(|_| path.clone()))
            .collect();
        let mut names: Vec<String> = self
            .instances
            .iter()
            .filter(|(_, entry)| {
                entry.active()
                    && entry.mods.iter().any(|used| {
                        folders
                            .iter()
                            .any(|folder| used.starts_with(folder) || folder.starts_with(used))
                    })
            })
            .map(|(name, _)| name.clone())
            .collect();
        names.sort();
        names
    }

    pub fn status(&self, name: &str) -> ServerStatus {
        let Some(entry) = self.instances.get(name) else {
            return ServerStatus::Stopped;
        };
        if entry.stopping.is_some() {
            return ServerStatus::Stopping;
        }
        if let (Some(process), Some(launched)) = (&entry.process, entry.launched) {
            return ServerStatus::Running {
                pid: process.id(),
                uptime_secs: launched.elapsed().map_or(0, |time| time.as_secs()),
                restarts: entry.restarts,
            };
        }
        match entry.crashed {
            Some(code) => ServerStatus::Crashed {
                code,
                restarting: entry.next_restart.is_some(),
            },
            None => ServerStatus::Stopped,
        }
    }

    pub fn rpt_tailer(&self, name: &str) -> Option<&RptTailer> {
        self.instances.get(name).map(|entry| &entry.rpt)
    }

    /// Polls running server children, HCs, auto-restart, and RPT tails, returning notice results.
    pub fn poll(
        &mut self,
        config: &Config,
        active_rpt_profile: Option<&str>,
    ) -> Vec<Result<String, String>> {
        self.poll_events(config, active_rpt_profile)
            .into_iter()
            .map(|ev| ev.notice)
            .collect()
    }

    /// Polls running servers & Headless Clients, returning structured events (including crash metadata
    /// for Discord webhooks).
    pub fn poll_events(
        &mut self,
        config: &Config,
        active_rpt_profile: Option<&str>,
    ) -> Vec<PollEvent> {
        let mut events = std::mem::take(&mut self.notices);
        let mut to_start: Vec<(ServerProfile, bool)> = Vec::new();
        let mut changed = false;

        let stopped: Vec<(String, bool)> = self
            .instances
            .iter()
            .filter_map(|(name, entry)| {
                let stopping = entry.stopping.as_ref()?;
                stopping
                    .work
                    .is_finished()
                    .then(|| (name.clone(), stopping.restart))
            })
            .collect();
        for (name, restart) in stopped {
            self.finish(&name);
            let profile = config.servers.iter().find(|profile| profile.name == name);
            match profile.filter(|_| restart) {
                Some(profile) => to_start.push((profile.clone(), false)),
                None => events.push(PollEvent::note(Ok(format!("{name} stopped")))),
            }
        }

        for profile in &config.servers {
            let entry = self.instances.entry(profile.name.clone()).or_default();
            if let Some(process) = &mut entry.process
                && let Some(code) = process.exited()
            {
                changed = true;
                let uptime = entry.launched.and_then(|at| at.elapsed().ok());
                if uptime.is_some_and(|time| time >= STABLE_AFTER) {
                    entry.streak = 0;
                }
                entry.process = None;
                entry.launched = None;
                entry.crashed = Some(code);
                // Stop orphaned HCs when the parent server exits.
                let orphans: Vec<Proc> = entry.hcs.drain(..).filter_map(|c| c.process).collect();
                if !orphans.is_empty() {
                    std::thread::spawn(move || shut_down(None, orphans, None));
                }
                let delay = RESTART_DELAYS
                    .get(entry.streak)
                    .filter(|_| profile.auto_restart);
                entry.next_restart =
                    delay.map(|delay| Instant::now() + Duration::from_secs(*delay));
                entry.streak += 1;
                let gave_up = profile.auto_restart && delay.is_none();
                let next = match delay {
                    Some(delay) => format!(". Auto-restarting in {delay}s"),
                    None if gave_up => {
                        format!(
                            ". It crashed {} times in a row, so it stays down",
                            entry.streak
                        )
                    }
                    None => String::new(),
                };
                let reason = code.map_or("no exit code".into(), |code| format!("code {code}"));
                events.push(PollEvent {
                    notice: Err(format!(
                        "{} exited unexpectedly ({reason}){next}",
                        profile.name
                    )),
                    crash: Some((profile.name.clone(), code, delay.is_some())),
                    alert: entry.streak == 1 || gave_up,
                });
            }

            // Poll attached Headless Clients while parent server is alive.
            if entry.process.is_some() {
                for (index, client) in entry.hcs.iter_mut().enumerate() {
                    if let Some(process) = &mut client.process
                        && process.exited().is_some()
                    {
                        changed = true;
                        client.ended(profile.auto_restart);
                        let next = match client.next_restart {
                            Some(_) => "It restarts shortly",
                            None => "It stays down",
                        };
                        events.push(PollEvent::note(Err(format!(
                            "{} HC{} exited. {next}",
                            profile.name,
                            index + 1
                        ))));
                    }
                    if client.next_restart.is_some_and(|at| Instant::now() >= at) {
                        changed = true;
                        client.next_restart = None;
                        match start_client(config, profile, index as u8, client) {
                            Ok(()) => events.push(PollEvent::note(Ok(format!(
                                "{} HC{} restarted",
                                profile.name,
                                index + 1
                            )))),
                            Err(_) => client.ended(profile.auto_restart),
                        }
                    }
                }
            }

            if entry.next_restart.is_some_and(|at| Instant::now() >= at) {
                entry.next_restart = None;
                to_start.push((profile.clone(), true));
            }
        }
        if changed {
            self.save();
        }

        for (profile, after_crash) in to_start {
            let result = if after_crash {
                self.launch(config, &profile)
            } else {
                self.start(config, &profile)
            };
            events.push(PollEvent::note(match result {
                Ok(pid) => {
                    if after_crash && let Some(entry) = self.instances.get_mut(&profile.name) {
                        entry.restarts += 1;
                    }
                    Ok(format!("{} restarted (PID {pid})", profile.name))
                }
                Err(error) => Err(format!("Could not restart {}: {error}", profile.name)),
            }));
        }

        if let Some(profile) = config
            .servers
            .iter()
            .find(|profile| active_rpt_profile == Some(profile.name.as_str()))
        {
            self.follow_log(config, profile);
        }
        events
    }

    fn follow_log(&mut self, config: &Config, profile: &ServerProfile) {
        let dirs = rpt_dirs(config, profile);
        let taken: Vec<PathBuf> = self
            .instances
            .iter()
            .filter(|(name, entry)| **name != profile.name && entry.active())
            .filter_map(|(_, entry)| entry.rpt.active_file.clone())
            .collect();
        let Some(entry) = self.instances.get_mut(&profile.name) else {
            return;
        };
        if let Some(launched) = entry.launched {
            entry.rpt.refresh_launched(&dirs, launched, &taken);
        } else {
            // Stopped: keep the log of the last run open, else show the newest there is.
            if !entry.rpt.active_file.as_ref().is_some_and(|p| p.is_file()) {
                entry.rpt.follow(newest_rpt(&dirs, &taken));
            }
            entry.rpt.read();
        }
    }
}

fn start_client(
    config: &Config,
    profile: &ServerProfile,
    index: u8,
    client: &mut HeadlessClient,
) -> Result<(), String> {
    if let Some(dir) = hc_profiles_dir(profile, index) {
        let base = server_executable(config, profile)
            .parent()
            .unwrap_or(Path::new(""));
        fs::create_dir_all(base.join(&dir))
            .map_err(|error| format!("Could not create {}: {error}", dir.display()))?;
    }
    let plan = build_hc_launch_plan(config, profile, index);
    client.process = Some(spawn_process(&plan.executable, &plan.args)?);
    client.launched = Some(Instant::now());
    Ok(())
}
