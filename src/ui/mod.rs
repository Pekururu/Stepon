//! Window shell, background work and shared state. Screens live in `screens.rs`.

mod browse;
mod contents;
mod dialogs;
mod flow;
mod kit;
mod onboarding;
mod overview;
mod repos;
mod screens;
mod search;
mod servers;

use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    time::{Duration, Instant},
};

use chrono::{DateTime, Local};
use eframe::egui::{self, Align, Color32, Rect, Sense, Ui, ViewportCommand, pos2, vec2};

use crate::{
    a2s::{self, LiveServerInfo},
    arma_server::{self, LaunchPlan, ServerManager},
    config::{self, Config, Mod, Modset, Outcome, Output, Record, State},
    depends::{self, Required},
    engine::{self, Leftover, Plan, Progress},
    preset::{self, Preset},
    rcon, release,
    repo::{self, CheckReport, Published, RepoDiffPreview, RepoInfo, RepoProgress},
    server::{self, Installed, Key, LinkState, WorkshopMod},
    steamcmd::{self, SteamProgress},
    updates, webhook,
    window_state::{self, WindowState},
};
use dialogs::Dialog;
use kit::{Font, rect};

#[derive(Clone, Copy, PartialEq)]
enum Screen {
    Overview,
    Modsets,
    Workshop,
    Builds,
    Links,
    Repos,
    Servers,
    Keys,
    Settings,
}

const SCREENS: [(Screen, &str, f32); 4] = [
    (Screen::Overview, "Overview", 92.0),
    (Screen::Modsets, "Mods", 66.0),
    (Screen::Repos, "Repositories", 116.0),
    (Screen::Servers, "Servers", 82.0),
];

/// Bitmask controlling which parts of the filesystem `Scan::read_scoped` re-reads.
pub(super) mod scope {
    pub const NONE: u8 = 0;
    pub const MODSETS: u8 = 1 << 0;
    pub const REPOS: u8 = 1 << 1;
    pub const KEYS: u8 = 1 << 2;
    pub const WORKSHOP: u8 = 1 << 3;
    pub const SERVER_MODS: u8 = 1 << 4;
    pub const SERVERS: u8 = 1 << 5;
    pub const SETTINGS: u8 = 1 << 6;
    pub const ALL: u8 = 0x7f;
}

/// Cached filesystem & derived state read in the background so `update()` does zero disk I/O.
#[derive(Clone)]
struct Scan {
    plans: Arc<HashMap<String, Result<Plan, String>>>,
    restorable: Arc<HashSet<String>>,
    previous_bytes: u64,
    repositories: Result<Arc<Vec<String>>, String>,
    /// By repository and link name.
    links: Arc<HashMap<(String, String), LinkState>>,
    /// Whether each configured `[[link]]` target exists on disk.
    link_ready: Arc<HashMap<String, bool>>,
    repo_info: Arc<HashMap<String, RepoInfo>>,
    server_mods: Arc<Vec<String>>,
    keys: Result<Arc<Vec<Key>>, String>,
    workshop: Arc<Vec<WorkshopMod>>,
    installed: Arc<Vec<Installed>>,
    /// Folders that are still live although no modset builds them.
    leftovers: Arc<Vec<Leftover>>,
    /// Cached per-profile launch plans & mod existence checks (same index order as `config.servers`).
    readiness: Arc<Vec<crate::setup::Readiness>>,
    launch_plans: Arc<Vec<LaunchPlan>>,
    /// Cached 6-port overlap map for `config.servers`.
    port_conflicts: Arc<HashMap<String, Vec<String>>>,
    /// Cached existence flags for the 12 paths shown on the Settings screen.
    path_found: [bool; 12],
    /// Cached Ed25519 public key fingerprint string for Settings.
    repo_pubkey_hint: Option<String>,
}

fn scan_settings_meta(config: &Config) -> ([bool; 12], Option<String>) {
    let texts = path_texts(&config.paths);
    let mut found = [false; 12];
    for (idx, raw) in texts.iter().enumerate() {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let path = Path::new(trimmed);
        let is_file = matches!(idx, 6..=10);
        found[idx] = if is_file {
            if matches!(idx, 9 | 10) {
                crate::setup::locate(path).is_some()
            } else {
                path.is_file()
            }
        } else {
            path.is_dir()
        };
    }
    let pubkey_hint = if !config.paths.repo_key.as_os_str().is_empty()
        && let Ok(key) = repo::load_signing_key(&config.paths.repo_key)
    {
        let hex = repo::hex_encode(key.verifying_key().as_bytes());
        Some(format!(
            "Public key: {}…{}",
            &hex[..12],
            &hex[hex.len() - 8..]
        ))
    } else {
        None
    };
    (found, pubkey_hint)
}

impl Scan {
    fn read_scoped(config: &Config, state: &State, prev: Option<&Self>, mask: u8) -> Self {
        let mask = if prev.is_none() { scope::ALL } else { mask };
        std::thread::scope(|scope_ctx| {
            let repos_task = (mask & scope::REPOS != 0).then(|| {
                scope_ctx.spawn(|| {
                    let repositories = server::repositories(config).map_err(|error| {
                        format!("Could not read {}: {error}", config.paths.repos.display())
                    });
                    let mut links = HashMap::new();
                    let mut repo_info = HashMap::new();
                    for repository in repositories.iter().flatten() {
                        for link in &config.links {
                            let state = server::link_state(config, repository, link);
                            links.insert((repository.clone(), link.name.clone()), state);
                        }
                        let info = repo::inspect(&config.paths.repos.join(repository));
                        repo_info.insert(repository.clone(), info);
                    }
                    let mut link_ready = HashMap::with_capacity(config.links.len());
                    for link in &config.links {
                        link_ready.insert(link.name.clone(), config.link_target(link).is_dir());
                    }
                    (repositories, links, link_ready, repo_info)
                })
            });

            let keys_task =
                (mask & scope::KEYS != 0).then(|| scope_ctx.spawn(|| server::keys(config)));
            let workshop_task = (mask & scope::WORKSHOP != 0).then(|| {
                scope_ctx.spawn(|| {
                    let workshop = server::workshop(config);
                    let installed = server::installed(config, &workshop);
                    (workshop, installed)
                })
            });
            let leftovers_task = (mask & (scope::MODSETS | scope::REPOS) != 0)
                .then(|| scope_ctx.spawn(|| engine::leftovers(config, state)));
            let server_mods_task = (mask & scope::SERVER_MODS != 0)
                .then(|| scope_ctx.spawn(|| server::discover_server_mods(config)));
            let settings_task = (mask & scope::SETTINGS != 0)
                .then(|| scope_ctx.spawn(|| scan_settings_meta(config)));
            let servers_task =
                (mask & (scope::SERVERS | scope::REPOS | scope::SERVER_MODS | scope::MODSETS) != 0)
                    .then(|| {
                        scope_ctx.spawn(|| {
                            let plans: Vec<LaunchPlan> = config
                                .servers
                                .iter()
                                .map(|profile| arma_server::build_launch_plan(config, profile))
                                .collect();
                            let readiness = config
                                .servers
                                .iter()
                                .zip(&plans)
                                .map(|(p, plan)| crate::setup::check(config, p, plan, false))
                                .collect::<Vec<_>>();
                            let conflicts = arma_server::port_conflicts(&config.servers);
                            (plans, conflicts, readiness)
                        })
                    });

            let modsets_task = (mask & scope::MODSETS != 0).then(|| {
                let modsets = &config.modsets;
                let plan_tasks: Vec<_> = modsets
                    .iter()
                    .map(|modset| {
                        scope_ctx.spawn(move || {
                            (
                                modset.name.clone(),
                                engine::plan(config, modset, None),
                                engine::can_restore(config, modset),
                            )
                        })
                    })
                    .collect();
                let prev_bytes_task = scope_ctx.spawn(|| engine::previous_bytes(config));
                (plan_tasks, prev_bytes_task)
            });

            let (plans, restorable, previous_bytes) =
                if let Some((plan_tasks, prev_bytes_task)) = modsets_task {
                    let mut plans = HashMap::with_capacity(plan_tasks.len());
                    let mut restorable = HashSet::new();
                    for task in plan_tasks {
                        let (name, plan, can_restore) = task.join().expect("scan modset thread");
                        if can_restore {
                            restorable.insert(name.clone());
                        }
                        plans.insert(name, plan);
                    }
                    let prev_bytes = prev_bytes_task.join().expect("scan prev bytes thread");
                    (Arc::new(plans), Arc::new(restorable), prev_bytes)
                } else {
                    let p = prev.expect("prev scan present");
                    (p.plans.clone(), p.restorable.clone(), p.previous_bytes)
                };

            let (repositories, links, link_ready, repo_info) = if let Some(task) = repos_task {
                let (r, l, lr, ri) = task.join().expect("scan repos thread");
                (r.map(Arc::new), Arc::new(l), Arc::new(lr), Arc::new(ri))
            } else {
                let p = prev.expect("prev scan present");
                (
                    p.repositories.clone(),
                    p.links.clone(),
                    p.link_ready.clone(),
                    p.repo_info.clone(),
                )
            };

            let keys = if let Some(task) = keys_task {
                task.join().expect("scan keys thread").map(Arc::new)
            } else {
                prev.expect("prev scan present").keys.clone()
            };

            let (workshop, installed) = if let Some(task) = workshop_task {
                let (workshop, installed) = task.join().expect("scan workshop thread");
                (Arc::new(workshop), Arc::new(installed))
            } else {
                let p = prev.expect("prev scan present");
                (p.workshop.clone(), p.installed.clone())
            };
            let leftovers = if let Some(task) = leftovers_task {
                Arc::new(task.join().expect("scan leftovers thread"))
            } else {
                prev.expect("prev scan present").leftovers.clone()
            };

            let server_mods = if let Some(task) = server_mods_task {
                Arc::new(task.join().expect("scan server mods thread"))
            } else {
                prev.expect("prev scan present").server_mods.clone()
            };

            let (launch_plans, port_conflicts, readiness) = if let Some(task) = servers_task {
                let (lp, pc, ready) = task.join().expect("scan servers thread");
                (Arc::new(lp), Arc::new(pc), Arc::new(ready))
            } else {
                let p = prev.expect("prev scan present");
                (
                    p.launch_plans.clone(),
                    p.port_conflicts.clone(),
                    p.readiness.clone(),
                )
            };

            let (path_found, repo_pubkey_hint) = if let Some(task) = settings_task {
                task.join().expect("scan settings thread")
            } else {
                let p = prev.expect("prev scan present");
                (p.path_found, p.repo_pubkey_hint.clone())
            };

            Self {
                plans,
                restorable,
                previous_bytes,
                repositories,
                links,
                link_ready,
                repo_info,
                server_mods,
                keys,
                workshop,
                installed,
                leftovers,
                readiness,
                launch_plans,
                port_conflicts,
                path_found,
                repo_pubkey_hint,
            }
        })
    }
}

struct RepoJob {
    repository: String,
    done: u64,
    total: u64,
    log: Vec<String>,
    cancel: Arc<AtomicBool>,
    running: bool,
}

impl RepoJob {
    fn fraction(&self) -> f32 {
        if self.total == 0 {
            0.0
        } else {
            self.done as f32 / self.total as f32
        }
    }
}

struct Job {
    modset: String,
    steps: &'static [&'static str],
    /// One output folder instead of the whole modset.
    only: Option<String>,
    step: usize,
    done: u64,
    total: u64,
    log: Vec<String>,
    cancel: Arc<AtomicBool>,
    result: Option<Result<String, String>>,
}

impl Job {
    fn running(&self) -> bool {
        self.result.is_none()
    }

    fn releases(&self) -> bool {
        self.steps.len() == release::STEPS.len()
    }

    fn title(&self) -> String {
        let verb = if self.releases() {
            "Releasing"
        } else {
            "Building"
        };
        format!("{verb} {}", self.only.as_ref().unwrap_or(&self.modset))
    }

    fn fraction(&self) -> f32 {
        if self.total == 0 {
            0.0
        } else {
            self.done as f32 / self.total as f32
        }
    }
}

struct SteamJob {
    label: String,
    done: u64,
    total: u64,
    log: Vec<String>,
    cancel: Arc<AtomicBool>,
    running: bool,
}

impl SteamJob {
    fn fraction(&self) -> f32 {
        if self.total == 0 {
            0.0
        } else {
            self.done as f32 / self.total as f32
        }
    }
}

enum Event {
    WizardPick(usize, PathBuf),
    MissionImported(Result<String, String>),
    Scanned(u64, Box<Scan>),
    Progress(Progress),
    Built(Result<engine::Built, String>),
    Released(String, Box<release::Done>),
    Retired(Result<usize, String>),
    Update(updates::Update),
    Updated(PathBuf, Result<(), String>),
    KeysChanged(Result<String, String>),
    PresetPicked(Result<Preset, String>),
    Requirements(Vec<String>, BTreeMap<String, Required>),
    Restored(String, Result<(), String>),
    Picked(usize, PathBuf),
    PickedServerMod(usize, PathBuf),
    PickedServerField(usize, usize, PathBuf),
    RepoProgress(RepoProgress),
    RepoChecked(String, Result<CheckReport, String>),
    DiffPreview(String, u64, Result<RepoDiffPreview, String>),
    ExportedFile(Result<PathBuf, String>),
    LiveInfo(HashMap<String, LiveServerInfo>),
    SteamProgress(SteamProgress),
    SteamFinished(Result<String, String>),
    RconReply(Result<String, String>),
    WebhookSent(Result<String, String>),
    CleanedBackups(Result<u64, String>),
}

struct Notice {
    text: String,
    error: bool,
    since: Instant,
}

#[derive(Clone, Copy, PartialEq)]
enum Status {
    Checking,
    Off,
    Missing,
    Changed,
    Current,
}

pub struct App {
    wizard: Option<onboarding::Wizard>,
    flow: flow::Workspace,

    folder: PathBuf,
    config: Config,
    state: State,
    /// False when a file could not be read: saving would replace it.
    may_save: bool,
    screen: Screen,
    selected: usize,
    settings_tab: usize,
    workshop_tab: usize,
    first_repository: usize,
    selected_repo: String,
    repo_tab: usize,
    repo_note: String,
    repo_form: repos::RepoForm,
    repo_job: Option<RepoJob>,
    repo_checks: HashMap<String, CheckReport>,
    repo_diffs: HashMap<String, RepoDiffPreview>,
    /// The latest comparison asked for, by repository. Emptied when files or settings change.
    diffs_asked: HashMap<String, u64>,
    diff_number: u64,
    /// Folders ticked or unticked since the last release, by repository and link name.
    repo_picks: HashMap<String, BTreeMap<String, bool>>,
    selected_group: usize,
    selected_event: usize,
    selected_server: usize,
    server_tab: usize,
    server_form: servers::ServerForm,
    server_mgr: ServerManager,
    rcon_input: String,
    rcon_output: Option<String>,
    live_info: HashMap<String, LiveServerInfo>,
    last_server_poll: Instant,
    last_a2s_poll: Instant,
    steam_job: Option<SteamJob>,
    steamcmd_user: String,
    discord_webhook: String,
    /// Historical build log opened from Builds -> History.
    viewed_log: Option<(String, Vec<String>)>,
    allow_close_with_servers: bool,
    /// A newer version, and whether it is being downloaded.
    update: Option<updates::Update>,
    updating: bool,
    /// Close the window as soon as every server has stopped.
    closing: bool,
    changing_keys: bool,
    /// Ask about leftovers when the next scan finds any.
    ask_leftovers: bool,
    /// Leftovers the user chose to keep, so they aren't asked about twice.
    kept: HashSet<PathBuf>,
    /// Earlier configs, newest last.
    undo: Vec<Config>,
    /// Required Workshop items by item, as Steam listed them.
    required: BTreeMap<String, Required>,
    asking_steam: bool,
    /// Filters the lists under Mods.
    search: String,
    /// The open search window.
    finder: Option<search::Search>,
    /// Output folders and groups the user folded or unfolded.
    toggled: HashSet<String>,
    scan: Option<Scan>,
    scanning: bool,
    generation: u64,
    job: Option<Job>,
    restoring: bool,
    queue: VecDeque<(String, Option<String>, bool)>,
    dialog: Option<Dialog>,
    notice: Option<Notice>,
    elevated: bool,
    paths: [String; 12],
    sender: Sender<Event>,
    events: Receiver<Event>,
    ctx: egui::Context,
}

fn path_texts(paths: &config::Paths) -> [String; 12] {
    [
        &paths.workshop,
        &paths.sources,
        &paths.output,
        &paths.repos,
        &paths.server_keys,
        &paths.game_keys,
        &paths.signer,
        &paths.private_key,
        &paths.repo_key,
        &paths.server_exe,
        &paths.steamcmd,
        &paths.server_mods,
    ]
    .map(|path| path.display().to_string())
}

fn when(at: i64) -> String {
    let Some(at) = DateTime::from_timestamp(at, 0).map(|at| at.with_timezone(&Local)) else {
        return String::new();
    };
    let days = (Local::now().date_naive() - at.date_naive()).num_days();
    match days {
        0 => at.format("Today %H:%M").to_string(),
        1 => at.format("Yesterday %H:%M").to_string(),
        _ => at.format("%-d %b %Y %H:%M").to_string(),
    }
}

pub(super) fn format_bytes(bytes: u64) -> String {
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    if bytes as f64 >= GIB {
        format!("{:.2} GB", bytes as f64 / GIB)
    } else if bytes as f64 >= MIB {
        format!("{:.1} MB", bytes as f64 / MIB)
    } else {
        format!("{} KB", bytes.div_ceil(1024))
    }
}

impl App {
    pub fn new(ctx: &egui::Context, folder: PathBuf) -> Self {
        kit::install(ctx);
        let (sender, events) = channel();
        let mut errors = Vec::new();
        let config = config::load(&folder).unwrap_or_else(|error| {
            errors.push(error);
            Config::default()
        });
        let state = config::load_state(&folder).unwrap_or_else(|error| {
            errors.push(error);
            State::default()
        });
        let fresh = errors.is_empty() && !folder.join("config.toml").exists();
        let mut app = Self {
            wizard: fresh.then(|| onboarding::Wizard::welcome(&folder, &config)),
            flow: Default::default(),
            paths: path_texts(&config.paths),
            steamcmd_user: config.options.steamcmd_user.clone(),
            discord_webhook: config.options.discord_webhook.clone(),
            server_mgr: ServerManager::open(&folder),
            folder,
            config,
            state,
            may_save: errors.is_empty(),
            screen: Screen::Overview,
            selected: 0,
            settings_tab: 0,
            workshop_tab: 0,
            first_repository: 0,
            selected_repo: String::new(),
            repo_tab: 0,
            repo_note: String::new(),
            repo_form: repos::RepoForm::default(),
            repo_job: None,
            repo_checks: HashMap::new(),
            repo_diffs: HashMap::new(),
            diffs_asked: HashMap::new(),
            diff_number: 0,
            repo_picks: HashMap::new(),
            selected_group: 0,
            selected_event: 0,
            selected_server: 0,
            server_tab: 0,
            server_form: servers::ServerForm::default(),
            rcon_input: String::new(),
            rcon_output: None,
            live_info: HashMap::new(),
            last_server_poll: Instant::now(),
            last_a2s_poll: Instant::now() - Duration::from_secs(10),
            steam_job: None,
            viewed_log: None,
            allow_close_with_servers: false,
            update: None,
            updating: false,
            closing: false,
            changing_keys: false,
            ask_leftovers: false,
            kept: HashSet::new(),
            undo: Vec::new(),
            required: BTreeMap::new(),
            asking_steam: false,
            search: String::new(),
            finder: None,
            toggled: HashSet::new(),
            scan: None,
            scanning: false,
            generation: 0,
            job: None,
            restoring: false,
            queue: VecDeque::new(),
            dialog: None,
            notice: None,
            elevated: server::elevated(),
            sender,
            events,
            ctx: ctx.clone(),
        };
        if !errors.is_empty() {
            app.notify(Err(format!(
                "Nothing will be saved or built. {}",
                errors.join(". ")
            )));
        }
        app.rescan();
        app.look_for_update();
        app
    }

    fn notify(&mut self, result: Result<String, String>) {
        let error = result.is_err();
        let (Ok(text) | Err(text)) = result;
        self.flow.activity.push_front((
            Local::now().format("%H:%M:%S").to_string(),
            text.clone(),
            error,
        ));
        self.flow.activity.truncate(80);
        self.notice = Some(Notice {
            text,
            error,
            since: Instant::now(),
        });
    }

    fn spawn(&self, work: impl FnOnce(&(dyn Fn(Event) + Sync)) + Send + 'static) {
        let sender = std::sync::Mutex::new(self.sender.clone());
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            work(&|event| {
                // The window may already be closed.
                let _ = sender.lock().unwrap().send(event);
                ctx.request_repaint();
            });
        });
    }

    fn rescan(&mut self) {
        self.rescan_scoped(scope::ALL);
    }

    fn rescan_scoped(&mut self, mask: u8) {
        if mask & scope::SERVERS != 0 {
            self.flow.checks.clear();
            self.flow.issues.clear();
        }
        if mask == scope::NONE {
            return;
        }
        let mask = if self.scanning { scope::ALL } else { mask };
        self.generation += 1;
        self.scanning = true;
        // A scheduled command line run may have built something since.
        if self.may_save
            && let Ok(state) = config::load_state(&self.folder)
        {
            self.state = state;
        }
        let state = self.state.clone();
        let config = self.config.clone();
        let prev = self.scan.clone();
        let generation = self.generation;
        self.spawn(move |send| {
            let next = Scan::read_scoped(&config, &state, prev.as_ref(), mask);
            send(Event::Scanned(generation, Box::new(next)));
        });
    }

    /// Applies and saves a config change, rescanning only `mask` slices of disk state.
    fn edit_scoped(&mut self, mask: u8, change: impl FnOnce(&mut Config)) -> bool {
        let before = self.config.clone();
        if !self.apply(mask, change) {
            return false;
        }
        let text = |config: &Config| toml::to_string(config).unwrap_or_default();
        if text(&before) != text(&self.config) {
            self.undo.push(before);
            if self.undo.len() > 50 {
                self.undo.remove(0);
            }
        }
        true
    }

    /// Goes back to the config before the last change. Files on disk stay as they are.
    fn undo(&mut self) {
        let Some(earlier) = self.undo.pop() else {
            return;
        };
        let renamed: Vec<(String, String)> = if earlier.servers.len() == self.config.servers.len() {
            let now = self.config.servers.iter().map(|p| p.name.clone());
            now.zip(earlier.servers.iter().map(|p| p.name.clone()))
                .collect()
        } else {
            Vec::new()
        };
        let kept = earlier.clone();
        if !self.apply(scope::ALL, |config| *config = earlier) {
            self.undo.push(kept);
            return;
        }
        for (now, before) in renamed {
            self.server_mgr.rename(&now, &before);
        }
        // Forms hold the undone text and would save it again.
        self.repo_form = repos::RepoForm::default();
        self.server_form.reset();
        self.flow.game = None;
        self.steamcmd_user = self.config.options.steamcmd_user.clone();
        self.discord_webhook = self.config.options.discord_webhook.clone();
        self.notify(Ok("Undid the last change".into()));
    }

    fn apply(&mut self, mask: u8, change: impl FnOnce(&mut Config)) -> bool {
        if !self.may_save {
            self.notify(Err(
                "config.toml or state.json is damaged. Fix it and restart".into(),
            ));
            return false;
        }
        let mut config = self.config.clone();
        change(&mut config);
        if let Err(error) = config::save(&self.folder, &config) {
            self.notify(Err(error));
            return false;
        }
        self.flow.checks.clear();
        self.flow.issues.clear();
        self.diffs_asked.clear();
        self.config = config;
        self.selected = self
            .selected
            .min(self.config.modsets.len().saturating_sub(1));
        self.paths = path_texts(&self.config.paths);
        if mask != scope::NONE {
            self.rescan_scoped(mask);
        }
        true
    }

    /// Applies and saves a config change with a full rescan.
    fn edit(&mut self, change: impl FnOnce(&mut Config)) -> bool {
        self.edit_scoped(scope::ALL, change)
    }

    fn status(&self, modset: &Modset, output: &Output, item: &Mod) -> Status {
        if !item.enabled {
            return Status::Off;
        }
        let Some(Ok(plan)) = self
            .scan
            .as_ref()
            .and_then(|scan| scan.plans.get(&modset.name))
        else {
            return Status::Checking;
        };
        let key = engine::key(output, item);
        let Some(stamp) = plan.stamps.get(&key) else {
            // Just edited: the running scan will know.
            return if self.scanning {
                Status::Checking
            } else {
                Status::Missing
            };
        };
        let built = self
            .state
            .built
            .get(&modset.name)
            .and_then(|built| built.get(&key));
        if built == Some(stamp) {
            Status::Current
        } else {
            Status::Changed
        }
    }

    /// Mods that differ from the last build, including ones taken out since.
    /// Zero for a modset this app hasn't built: there is nothing to compare with.
    fn changes(&self, modset: &Modset) -> usize {
        let Some(built) = self.state.built.get(&modset.name) else {
            return 0;
        };
        let mut keys = HashSet::new();
        let mut count = 0;
        for output in &modset.outputs {
            for item in output.active() {
                keys.insert(engine::key(output, item));
                count += usize::from(self.status(modset, output, item) == Status::Changed);
            }
        }
        count + built.keys().filter(|key| !keys.contains(*key)).count()
    }

    fn missing<'a>(&'a self, modset: &'a Modset) -> Vec<&'a Mod> {
        let outputs = modset.outputs.iter();
        outputs
            .flat_map(|output| output.active().map(move |item| (output, item)))
            .filter(|(output, item)| self.status(modset, output, item) == Status::Missing)
            .map(|(_, item)| item)
            .collect()
    }

    fn summary(&self, modset: &Modset) -> (String, Color32) {
        if let Some(job) = &self.job
            && job.running()
            && job.modset == modset.name
        {
            return ("Building".into(), kit::ACCENT);
        }
        match self
            .scan
            .as_ref()
            .and_then(|scan| scan.plans.get(&modset.name))
        {
            None => return ("Checking".into(), kit::MUTED),
            Some(Err(_)) => return ("Unreadable".into(), kit::DANGER),
            Some(Ok(_)) => {}
        }
        let missing = self.missing(modset).len();
        if missing > 0 {
            return (format!("{missing} missing"), kit::DANGER);
        }
        if !self.state.built.contains_key(&modset.name) {
            let last = self
                .state
                .history
                .iter()
                .find(|record| record.modset == modset.name);
            return if last.is_some_and(|record| record.result == Outcome::Restored) {
                ("Restored".into(), kit::MUTED)
            } else {
                ("Not built".into(), kit::MUTED)
            };
        }
        match self.changes(modset) {
            0 => ("Built".into(), kit::MUTED),
            count => (format!("{count} changed"), kit::ACCENT),
        }
    }

    fn busy(&self) -> bool {
        self.restoring
            || self.changing_keys
            || self.job.as_ref().is_some_and(Job::running)
            || self.repo_job.as_ref().is_some_and(|job| job.running)
            || self.steam_job.as_ref().is_some_and(|job| job.running)
    }

    pub(super) fn start_steamcmd_workshop(&mut self, ids: Vec<String>) {
        if self.busy() {
            self.notify(Err("Wait for the current operation to finish".into()));
            return;
        }
        self.download_workshop(self.config.clone(), ids);
    }

    fn download_workshop(&mut self, config: Config, ids: Vec<String>) {
        let cancel = Arc::new(AtomicBool::new(false));
        let count = ids.len();
        self.steam_job = Some(SteamJob {
            label: format!("Updating {count} Workshop mod(s)"),
            done: 0,
            total: count as u64,
            log: Vec::new(),
            cancel: cancel.clone(),
            running: true,
        });
        self.spawn(move |send| {
            let report = |progress| send(Event::SteamProgress(progress));
            let res = steamcmd::update_workshop(&config, &ids, &cancel, &report)
                .map(|n| format!("SteamCMD updated {n} Workshop mod(s)"));
            send(Event::SteamFinished(res));
        });
    }

    pub(super) fn start_steamcmd_server(&mut self) {
        if self.busy() {
            self.notify(Err("Wait for the current operation to finish".into()));
            return;
        }
        if self.server_mgr.running_count() > 0 {
            self.notify(Err(
                "Stop running servers before updating Arma 3 Server".into()
            ));
            return;
        }
        let mut config = self.config.clone();
        if let Some(p) = config.servers.get(self.selected_server)
            && !p.executable.as_os_str().is_empty()
        {
            config.paths.server_exe = p.executable.clone();
        }
        if !config.paths.server_exe.is_absolute() {
            self.notify(Err(
                "Choose an absolute path for the server executable first".into(),
            ));
            return;
        }

        let cancel = Arc::new(AtomicBool::new(false));
        self.steam_job = Some(SteamJob {
            label: "Updating Arma 3 Server".into(),
            done: 0,
            total: 1,
            log: Vec::new(),
            cancel: cancel.clone(),
            running: true,
        });
        self.spawn(move |send| {
            let report = |progress| send(Event::SteamProgress(progress));
            let res = steamcmd::update_server(&config, &cancel, &report)
                .map(|()| "Arma 3 Dedicated Server updated".into());
            send(Event::SteamFinished(res));
        });
    }

    pub(super) fn check_repo(&mut self, repository: String) {
        if self.busy() {
            self.notify(Err("Wait for the current operation to finish".into()));
            return;
        }
        let config = self.config.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        self.repo_job = Some(RepoJob {
            repository: repository.clone(),
            done: 0,
            total: 0,
            log: Vec::new(),
            cancel: cancel.clone(),
            running: true,
        });
        self.spawn(move |send| {
            let report = |progress| send(Event::RepoProgress(progress));
            let result = repo::check(&config, &repository, true, &cancel, &report);
            send(Event::RepoChecked(repository, result));
        });
    }

    pub(super) fn preview_repo_diff(&mut self, repository: String) {
        let config = self.config.clone();
        self.diff_number += 1;
        let number = self.diff_number;
        self.diffs_asked.insert(repository.clone(), number);
        self.spawn(move |send| {
            let result = repo::preview_diff(&config, &repository);
            send(Event::DiffPreview(repository, number, result));
        });
    }

    /// Runs the whole release as one background job.
    pub(super) fn start_release(&mut self, request: release::Request) {
        if self.busy() || !self.may_save {
            self.notify(Err("Wait for the current operation to finish".into()));
            return;
        }
        let modsets: Vec<&Modset> = self
            .config
            .modsets
            .iter()
            .filter(|modset| request.modsets.contains(&modset.name))
            .collect();
        if let Err(error) =
            release::check_servers(&self.server_mgr, &self.config, &modsets, &request.retire)
        {
            self.notify(Err(error));
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.viewed_log = None;
        self.job = Some(Job {
            modset: request.repository.clone(),
            steps: &release::STEPS,
            only: None,
            step: 0,
            done: 0,
            total: 0,
            log: Vec::new(),
            cancel: cancel.clone(),
            result: None,
        });
        let (config, folder) = (self.config.clone(), self.folder.clone());
        self.spawn(move |send| {
            let report = |progress| send(Event::Progress(progress));
            let done = release::run(&config, &folder, &request, &cancel, &report);
            send(Event::Released(request.repository, Box::new(done)));
        });
    }

    fn finish_release(&mut self, repository: String, done: release::Done) {
        let new: Vec<config::Link> = done
            .links
            .iter()
            .filter(|link| {
                !self
                    .config
                    .links
                    .iter()
                    .any(|known| known.name == link.name)
            })
            .cloned()
            .collect();
        if !new.is_empty() {
            self.edit_scoped(scope::NONE, |config| config.links.extend(new));
        }
        let mut parts = Vec::new();
        if !done.built.is_empty() {
            let names: Vec<&str> = done.built.iter().map(|(name, _)| name.as_str()).collect();
            parts.push(format!("built {}", names.join(", ")));
        }
        if done.keys > 0 {
            parts.push(kit::count(done.keys, "server key"));
        }
        if done.retired > 0 {
            parts.push(format!(
                "{} retired",
                kit::count(done.retired, "old folder")
            ));
        }
        if let Some(published) = &done.published {
            parts.push(if published.unchanged {
                format!("rev {} is still current", published.revision)
            } else {
                format!("published rev {}", published.revision)
            });
        }
        let result = match done.error {
            None => Ok(parts.join(", ")),
            Some(error) if parts.is_empty() => Err(error),
            Some(error) => Err(format!(
                "{error}. Finished before that: {}",
                parts.join(", ")
            )),
        };
        self.end_job(&repository, &result);
        self.repo_diffs.remove(&repository);
        self.notify(match &result {
            Ok(detail) => Ok(format!("{repository} released: {detail}")),
            Err(error) => Err(format!("{repository} was not released. {error}")),
        });
        let new_revision = done
            .published
            .as_ref()
            .is_some_and(|published| !published.unchanged);
        if let Some(published) = done.published {
            self.repo_note.clear();
            self.repo_picks.remove(&repository);
            self.announce(&repository, published);
        }
        self.ask_leftovers = true;
        self.rescan();
        if new_revision {
            self.check_repo(repository);
        }
    }

    /// Reports what a publish found and tells Discord about a new revision.
    fn announce(&mut self, repository: &str, published: Published) {
        if let Some(warning) = published.warnings.first() {
            self.notify(Err(format!(
                "{repository} rev {} published — WARNING: {warning}",
                published.revision
            )));
        }
        if published.unchanged
            || !self.config.options.webhook_on_publish
            || self.config.options.discord_webhook.trim().is_empty()
        {
            return;
        }
        let url = self.config.options.discord_webhook.clone();
        let repo_dir = self.config.paths.repos.join(repository);
        let name = repository.to_owned();
        self.spawn(move |send| {
            let info = repo::inspect(&repo_dir);
            let payload =
                webhook::build_publish_payload(&name, &published, info.changelogs.first());
            if let Err(err) = webhook::post_json(&url, &payload) {
                send(Event::WebhookSent(Err(err)));
            }
        });
    }

    /// Closes the running job and saves its log.
    fn end_job(&mut self, name: &str, result: &Result<String, String>) {
        let Some(job) = &mut self.job else {
            return;
        };
        let (Ok(detail) | Err(detail)) = result;
        job.log
            .push(format!("{}  {detail}", Local::now().format("%H:%M:%S")));
        job.result = Some(result.clone());
        let logs = self.folder.join("logs");
        let file = format!("{} {name}.log", Local::now().format("%Y-%m-%d %H%M%S"));
        #[cfg(windows)]
        let newline = "\r\n";
        #[cfg(not(windows))]
        let newline = "\n";
        let saved = fs::create_dir_all(&logs)
            .and_then(|()| fs::write(logs.join(file), job.log.join(newline)));
        if let Err(error) = saved {
            self.notify(Err(format!("Could not save the build log: {error}")));
        }
    }

    pub(super) fn retire(&mut self, folders: Vec<Leftover>) {
        if self.busy() {
            self.notify(Err("Wait for the current operation to finish".into()));
            return;
        }
        if let Err(error) = release::check_servers(&self.server_mgr, &self.config, &[], &folders) {
            self.notify(Err(error));
            return;
        }
        let (config, state) = (self.config.clone(), self.state.clone());
        self.spawn(move |send| {
            send(Event::Retired(engine::retire(&config, &state, &folders)));
        });
    }

    /// Asks Steam which items the mods of a modset require.
    pub(super) fn ask_requirements(&mut self, modset: usize) {
        let Some(modset) = self.config.modsets.get(modset) else {
            return;
        };
        let ids: Vec<String> = depends::ids(modset)
            .into_iter()
            .filter(|id| !self.required.contains_key(id))
            .collect();
        if ids.is_empty() || self.asking_steam {
            return;
        }
        self.asking_steam = true;
        self.spawn(move |send| {
            let found = depends::fetch_all(&ids);
            send(Event::Requirements(ids, found));
        });
    }

    pub(super) fn pick_preset(&self) {
        self.spawn(|send| {
            if let Some(path) = rfd::FileDialog::new()
                .set_title("Choose a preset exported by the Arma 3 Launcher")
                .add_filter("Launcher preset", &["html", "htm"])
                .pick_file()
            {
                let preset = fs::read(&path)
                    .map_err(|error| format!("Could not read {}: {error}", path.display()))
                    .and_then(|bytes| preset::parse(&String::from_utf8_lossy(&bytes)));
                send(Event::PresetPicked(preset));
            }
        });
    }

    pub(super) fn send_rcon(&mut self, profile: &config::ServerProfile, command: String) {
        let port = rcon::resolve_port(profile);
        let password = profile.rcon_password.clone();
        self.spawn(move |send| {
            let res = rcon::send_local(port, &password, &command).map(|reply| {
                if reply.is_empty() {
                    format!("RCon sent: {command}")
                } else {
                    reply
                }
            });
            send(Event::RconReply(res));
        });
    }

    pub(super) fn send_webhook_test(&self) {
        let url = self.config.options.discord_webhook.clone();
        self.spawn(move |send| {
            let payload = webhook::build_test_payload();
            let res = webhook::post_json(&url, &payload).map(|()| "Test webhook sent".into());
            send(Event::WebhookSent(res));
        });
    }

    pub(super) fn clean_previous_backups(&self) {
        let config = self.config.clone();
        self.spawn(move |send| {
            let res = engine::clean_previous(&config);
            send(Event::CleanedBackups(res));
        });
    }

    fn build(&mut self, modset: String, only: Option<String>, skip_missing: bool) {
        if !self.may_save {
            self.notify(Err(
                "config.toml or state.json is damaged. Fix it and restart".into(),
            ));
            return;
        }
        let Some(found) = self
            .config
            .modsets
            .iter()
            .find(|other| other.name == modset)
        else {
            return;
        };
        let blocking = self
            .server_mgr
            .conflicts_with_modset(&self.config, found, only.as_deref());
        if !blocking.is_empty() {
            self.notify(Err(format!(
                "Stop running server(s) before building {modset}: {}",
                blocking.join(", ")
            )));
            return;
        }
        if self.busy() {
            self.queue.push_back((modset, only, skip_missing));
            return;
        }
        let (config, found) = (self.config.clone(), found.clone());
        let skip = skip_missing || !config.options.stop_on_missing;
        let cancel = Arc::new(AtomicBool::new(false));
        self.viewed_log = None;
        self.job = Some(Job {
            modset,
            steps: &engine::STEPS,
            only: only.clone(),
            step: 0,
            done: 0,
            total: 0,
            log: Vec::new(),
            cancel: cancel.clone(),
            result: None,
        });
        self.screen = Screen::Builds;
        self.spawn(move |send| {
            let report = |progress| send(Event::Progress(progress));
            let result = engine::build(&config, &found, only.as_deref(), skip, &cancel, &report);
            send(Event::Built(result));
        });
    }

    /// Asks about missing mods first, when builds stop on them.
    fn request_build(&mut self, index: usize, only: Option<String>) {
        let Some(modset) = self.config.modsets.get(index) else {
            return;
        };
        let name = modset.name.clone();
        if self.config.options.stop_on_missing && !self.missing(modset).is_empty() {
            self.dialog = Some(Dialog::Missing { modset: name, only });
        } else {
            self.build(name, only, false);
        }
    }

    fn restore(&mut self, name: &str) {
        let Some(modset) = self
            .config
            .modsets
            .iter()
            .find(|modset| modset.name == name)
        else {
            return;
        };
        let blocking = self
            .server_mgr
            .conflicts_with_modset(&self.config, modset, None);
        if !blocking.is_empty() {
            self.notify(Err(format!(
                "Stop running server(s) before restoring {name}: {}",
                blocking.join(", ")
            )));
            return;
        }
        let (config, modset) = (self.config.clone(), modset.clone());
        self.restoring = true;
        self.spawn(move |send| {
            let result = engine::restore(&config, &modset);
            send(Event::Restored(modset.name, result));
        });
    }

    /// Changes `state.json` and takes over whatever else changed in it.
    fn update_state(&mut self, change: impl FnOnce(&mut State)) {
        match config::update_state(&self.folder, change) {
            Ok(state) => self.state = state,
            Err(error) => self.notify(Err(error)),
        }
    }

    fn finish_build(&mut self, result: Result<engine::Built, String>) {
        let Some(job) = &self.job else {
            return;
        };
        let (modset, only) = (job.modset.clone(), job.only.clone());
        let label = only.clone().unwrap_or_else(|| modset.clone());
        let (stamps, result) = match result {
            Ok(built) => {
                let detail = built.detail();
                (Some(built.stamps), Ok(detail))
            }
            Err(error) => (None, Err(error)),
        };
        self.end_job(&modset, &result);
        let (outcome, detail) = match result {
            Ok(detail) => {
                self.notify(Ok(format!("{label} built")));
                self.ask_leftovers = true;
                (Outcome::Built, detail)
            }
            Err(error) => {
                self.notify(Err(format!("{label} was not built. {error}")));
                self.queue.clear();
                (Outcome::Stopped, error)
            }
        };
        self.update_state(|state| {
            if let Some(stamps) = stamps {
                state.built(&modset, only.as_deref(), stamps);
            }
            state.record(&modset, Local::now().timestamp(), outcome, detail);
        });
        self.after_work();
    }

    fn after_work(&mut self) {
        self.rescan_scoped(
            scope::MODSETS | scope::REPOS | scope::SERVER_MODS | scope::SERVERS | scope::KEYS,
        );
        if let Some((modset, only, skip)) = self.queue.pop_front() {
            self.build(modset, only, skip);
        }
    }

    /// Loads the saved `.log` file closest in time to a historical build `record`.
    pub(super) fn open_history_log(&mut self, record: &Record) {
        let logs_dir = self.folder.join("logs");
        let suffix = format!(" {}.log", record.modset);
        let target_stamp = DateTime::from_timestamp(record.at, 0)
            .map(|dt| {
                dt.with_timezone(&Local)
                    .format("%Y-%m-%d %H%M%S")
                    .to_string()
            })
            .unwrap_or_default();
        let exact = logs_dir.join(format!("{target_stamp}{suffix}"));
        let chosen = if exact.is_file() {
            Some(exact)
        } else {
            // Find the log file for this modset whose mtime is closest to `record.at`.
            fs::read_dir(&logs_dir)
                .ok()
                .into_iter()
                .flatten()
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().ends_with(&suffix))
                .filter_map(|e| {
                    let mtime = e
                        .metadata()
                        .ok()?
                        .modified()
                        .ok()?
                        .duration_since(std::time::UNIX_EPOCH)
                        .ok()?
                        .as_secs() as i64;
                    Some(((mtime - record.at).abs(), e.path()))
                })
                .filter(|(diff, _)| *diff <= 120)
                .min_by_key(|(diff, _)| *diff)
                .map(|(_, p)| p)
        };
        let Some(path) = chosen else {
            self.notify(Err(format!(
                "No saved log file found for {}",
                record.modset
            )));
            return;
        };
        match fs::read_to_string(&path) {
            Ok(text) => {
                let title = format!(
                    "{} · {}",
                    record.modset,
                    path.file_name().unwrap_or_default().to_string_lossy()
                );
                let lines = text.lines().map(str::to_owned).collect();
                self.viewed_log = Some((title, lines));
            }
            Err(err) => self.notify(Err(format!("Could not read log: {err}"))),
        }
    }

    fn receive(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::Scanned(generation, scan) => {
                    // An older scan describes a config that no longer exists.
                    if generation == self.generation {
                        self.scan = Some(*scan);
                        self.scanning = false;
                        self.diffs_asked.clear();
                        self.offer_leftovers();
                    }
                }
                Event::Progress(progress) => {
                    let Some(job) = &mut self.job else { continue };
                    match progress {
                        Progress::Step(step) => {
                            (job.step, job.done, job.total) = (step, 0, 0);
                        }
                        Progress::At(done, total) => (job.done, job.total) = (done, total),
                        Progress::Log(line) => {
                            job.log
                                .push(format!("{}  {line}", Local::now().format("%H:%M:%S")));
                        }
                    }
                }
                Event::Built(result) => self.finish_build(result),
                Event::Released(repository, done) => self.finish_release(repository, *done),
                Event::Update(update) => self.offer_update(update),
                Event::Updated(program, result) => self.finish_update(program, result),
                Event::Retired(result) => {
                    self.notify(result.map(|count| {
                        format!("{} moved to the backups", kit::count(count, "old folder"))
                    }));
                    self.rescan();
                }
                Event::KeysChanged(result) => {
                    self.changing_keys = false;
                    self.notify(result);
                    self.rescan();
                }
                Event::PresetPicked(result) => match result {
                    Ok(preset) => self.open_preset(preset),
                    Err(error) => self.notify(Err(error)),
                },
                Event::Requirements(asked, found) => {
                    self.asking_steam = false;
                    let unread = asked.len() - found.len();
                    if unread > 0 {
                        self.notify(Err(format!(
                            "Steam gave no answer for {}",
                            kit::count(unread, "Workshop item")
                        )));
                    }
                    self.required.extend(found);
                }
                Event::Restored(modset, result) => {
                    self.restoring = false;
                    match result {
                        Ok(()) => {
                            self.notify(Ok(format!("{modset} went back to the previous build")));
                            self.update_state(|state| {
                                state.restored(&modset);
                                state.record(
                                    &modset,
                                    Local::now().timestamp(),
                                    Outcome::Restored,
                                    "Previous build is live".into(),
                                );
                            });
                        }
                        Err(error) => self.notify(Err(error)),
                    }
                    self.after_work();
                }
                Event::WizardPick(index, path) => {
                    if let Some(w) = &mut self.wizard {
                        w.picked(index, path);
                    }
                }
                Event::MissionImported(result) => {
                    self.notify(result);
                    self.rescan_scoped(scope::SERVERS);
                }
                Event::Picked(index, path) => {
                    self.paths[index] = path.display().to_string();
                    self.save_paths();
                }
                Event::PickedServerMod(server_idx, path) => {
                    let entry = if !self.config.paths.server_mods.as_os_str().is_empty()
                        && let Ok(rel) = path.strip_prefix(&self.config.paths.server_mods)
                    {
                        rel.to_string_lossy().replace('\\', "/")
                    } else {
                        path.display().to_string()
                    };
                    if !entry.is_empty() {
                        self.edit_scoped(scope::SERVERS, |config| {
                            if let Some(p) = config.servers.get_mut(server_idx)
                                && !p.server_mods.iter().any(|m| m.eq_ignore_ascii_case(&entry))
                            {
                                p.server_mods.push(entry);
                            }
                        });
                        self.server_form.reset();
                    }
                }
                Event::PickedServerField(server_idx, field_idx, path) => {
                    self.edit_scoped(scope::SERVERS, |config| {
                        if let Some(p) = config.servers.get_mut(server_idx) {
                            match field_idx {
                                0 => p.config_file = path,
                                1 => p.basic_cfg = path,
                                2 => p.profiles_dir = path,
                                _ => p.executable = path,
                            }
                        }
                    });
                    self.server_form.reset();
                }
                Event::RepoProgress(progress) => {
                    let Some(job) = &mut self.repo_job else {
                        continue;
                    };
                    match progress {
                        RepoProgress::At(done, total) => (job.done, job.total) = (done, total),
                        RepoProgress::Log(line) => {
                            job.log
                                .push(format!("{}  {line}", Local::now().format("%H:%M:%S")));
                        }
                    }
                }
                Event::RepoChecked(repository, result) => {
                    if let Some(job) = &mut self.repo_job {
                        job.running = false;
                    }
                    match result {
                        Ok(report) => {
                            let msg = if report.ok() {
                                Ok(format!(
                                    "{repository} rev {} verified ({} files OK)",
                                    report.revision, report.checked_files
                                ))
                            } else {
                                Err(format!(
                                    "{repository} check found {} issue(s)",
                                    report.issues.len()
                                ))
                            };
                            self.repo_checks.insert(repository, report);
                            self.notify(msg);
                        }
                        Err(error) => {
                            self.notify(Err(format!("{repository} check failed: {error}")))
                        }
                    }
                }
                Event::DiffPreview(repository, number, result) => {
                    // An older comparison may describe files or settings from before a change.
                    if self.diffs_asked.get(&repository) == Some(&number) {
                        match result {
                            Ok(diff) => {
                                self.repo_diffs.insert(repository, diff);
                            }
                            Err(error) => self.notify(Err(format!(
                                "Could not compare {repository} with its last release: {error}"
                            ))),
                        }
                    }
                }
                Event::ExportedFile(result) => match result {
                    Ok(path) => self.notify(Ok(format!("Exported {}", path.display()))),
                    Err(error) => self.notify(Err(error)),
                },
                Event::LiveInfo(info) => {
                    self.live_info = info;
                }
                Event::SteamProgress(progress) => {
                    let Some(job) = &mut self.steam_job else {
                        continue;
                    };
                    match progress {
                        SteamProgress::At(done, total) => (job.done, job.total) = (done, total),
                        SteamProgress::Log(line) => {
                            job.log
                                .push(format!("{}  {line}", Local::now().format("%H:%M:%S")));
                            if job.log.len() > 200 {
                                job.log.drain(..job.log.len() - 200);
                            }
                        }
                    }
                }
                Event::SteamFinished(result) => {
                    if let Some(job) = &mut self.steam_job {
                        job.running = false;
                    }
                    if let Some(w) = &mut self.wizard {
                        w.finished(&result);
                    }
                    if let Some(job) = &mut self.steam_job {
                        job.log.push(match &result {
                            Ok(t) | Err(t) => t.clone(),
                        });
                    }
                    self.notify(result);
                    self.rescan();
                }
                Event::RconReply(result) => match result {
                    Ok(text) => {
                        self.rcon_output = Some(text.clone());
                        let summary = text.lines().next().unwrap_or("RCon OK").to_owned();
                        self.notify(Ok(summary));
                    }
                    Err(err) => self.notify(Err(err)),
                },
                Event::WebhookSent(result) => self.notify(result),
                Event::CleanedBackups(result) => match result {
                    Ok(freed) => {
                        self.notify(Ok(format!(
                            "Cleared previous builds (freed {})",
                            format_bytes(freed)
                        )));
                        self.rescan_scoped(scope::MODSETS);
                    }
                    Err(err) => self.notify(Err(err)),
                },
            }
        }
    }

    fn offer_leftovers(&mut self) {
        let Some(scan) = self.scan.as_ref().filter(|_| self.ask_leftovers) else {
            return;
        };
        if self.busy() || self.dialog.is_some() {
            return;
        }
        self.ask_leftovers = false;
        let new: Vec<Leftover> = scan
            .leftovers
            .iter()
            .filter(|item| !self.kept.contains(&item.path))
            .cloned()
            .collect();
        if !new.is_empty() {
            self.dialog = Some(Dialog::Confirm(dialogs::Action::Retire(new)));
        }
    }

    fn save_paths(&mut self) {
        let [
            workshop,
            sources,
            output,
            repos,
            server_keys,
            game_keys,
            signer,
            private_key,
            repo_key,
            server_exe,
            steamcmd,
            server_mods,
        ] = self.paths.clone().map(|path| PathBuf::from(path.trim()));
        let paths = config::Paths {
            workshop,
            sources,
            output,
            repos,
            server_keys,
            game_keys,
            signer,
            private_key,
            repo_key,
            server_exe,
            server_mods,
            steamcmd,
        };
        if path_texts(&paths) != path_texts(&self.config.paths) {
            self.edit(|config| config.paths = paths);
        }
    }

    /// Opens a folder, or a `steam://` address.
    fn open(&mut self, target: impl AsRef<std::ffi::OsStr>) {
        #[cfg(windows)]
        let result = Command::new("explorer").arg(target).spawn();
        #[cfg(target_os = "macos")]
        let result = Command::new("open").arg(target).spawn();
        #[cfg(all(unix, not(target_os = "macos")))]
        let result = Command::new("xdg-open").arg(target).spawn();
        if let Err(error) = result {
            self.notify(Err(format!("Could not open it: {error}")));
        }
    }

    fn open_folder(&mut self, path: &Path) {
        if path.is_dir() {
            self.open(path);
        } else {
            self.notify(Err(format!("{} was not found", path.display())));
        }
    }

    fn found(&self, name: &str, id: &str) -> bool {
        let wanted = self.search.trim().to_lowercase();
        wanted.is_empty() || name.to_lowercase().contains(&wanted) || id.contains(&wanted)
    }

    // ---------- shell ----------

    fn top_bar(&mut self, ui: &mut Ui) {
        let width = ui.max_rect().width();
        // As in Stepoff: name, search and window buttons above, the sections below.
        let bar = rect(0.0, 0.0, width, 52.0);
        ui.painter()
            .rect_filled(rect(0.0, 53.0, width, 40.0), 0.0, kit::SURFACE);
        ui.painter().rect_filled(bar, 0.0, kit::SURFACE);
        let drag = ui.interact(bar, ui.id().with("titlebar"), Sense::click_and_drag());
        let maximized = ui.input(|input| input.viewport().maximized.unwrap_or(false));
        if drag.double_clicked() {
            ui.ctx()
                .send_viewport_cmd(ViewportCommand::Maximized(!maximized));
        } else if drag.drag_started_by(egui::PointerButton::Primary) {
            ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
        }
        kit::app_logo(ui, rect(18.0, 9.0, 34.0, 34.0));
        kit::tracked(
            ui,
            rect(60.0, 0.0, 120.0, 52.0),
            "STEPON",
            Font::Bold.id(12.5),
            kit::TEXT,
            Align::Min,
            1.4,
        );
        self.search_box(ui, rect((width - 460.0) / 2.0, 8.0, 460.0, 36.0));
        let mut x = 20.0;
        let section = match self.screen {
            Screen::Workshop | Screen::Builds => Screen::Modsets,
            Screen::Keys => Screen::Servers,
            Screen::Links => Screen::Repos,
            screen => screen,
        };
        for (screen, label, width) in SCREENS {
            if kit::tab(
                ui,
                rect(x, 55.0, width, 36.0),
                label,
                None,
                section == screen,
            ) {
                self.screen = screen;
            }
            x += width + 4.0;
        }
        let subtabs: &[(Screen, &str, f32)] = match self.screen {
            Screen::Modsets | Screen::Workshop | Screen::Builds => &[
                (Screen::Modsets, "Modsets", 82.0),
                (Screen::Workshop, "Workshop", 96.0),
                (Screen::Builds, "Builds", 68.0),
            ],
            _ => &[],
        };
        if !subtabs.is_empty() {
            kit::fill(ui, rect(x + 8.0, 62.0, 1.0, 22.0), kit::BORDER);
            x += 20.0;
            for &(screen, label, width) in subtabs {
                if kit::tab(
                    ui,
                    rect(x, 58.0, width, 30.0),
                    label,
                    None,
                    self.screen == screen,
                ) {
                    self.screen = screen;
                }
                x += width;
            }
        }
        let can_undo = !self.undo.is_empty() && !self.busy();
        // Only worth a place when something won't work.
        let warn_links = server::LINKS_NEED_ELEVATION && !self.elevated;
        if kit::icon_button("settings", "Settings")
            .show(ui, rect(width - 156.0, 8.0, 34.0, 36.0))
            .on_hover_text("Settings")
            .clicked()
        {
            self.screen = Screen::Settings;
        }
        let undo = kit::icon_button("undo", "Undo")
            .enabled(can_undo)
            .show(ui, rect(width - 194.0, 8.0, 34.0, 36.0))
            .on_hover_text("Undo the last settings or modset change (Ctrl+Z)")
            .clicked();
        // A focused text field has its own undo.
        let typing = ui.ctx().memory(|memory| memory.focused().is_some());
        let pressed = !typing
            && self.dialog.is_none()
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::Z));
        if undo || pressed && can_undo {
            self.undo();
        }
        if warn_links {
            let rights = rect(width - 306.0, 8.0, 104.0, 36.0);
            kit::fill(ui, rights, kit::INPUT);
            kit::icon(
                ui,
                kit::inset(rights, 10.0, 14.0, 14.0),
                "shield",
                kit::SECONDARY,
            );
            kit::text(
                ui,
                Rect::from_min_max(pos2(rights.left() + 30.0, 8.0), rights.max),
                "Not admin",
                Font::Medium.id(11.5),
                kit::TEXT,
                Align::Min,
            );
            ui.interact(rights, ui.id().with("rights"), Sense::hover())
                .on_hover_text("Repository links need the app to run as administrator");
        }

        for (offset, icon, label) in [
            (92.0, "win-min", "Minimize"),
            (58.0, "win-max", "Maximize"),
            (26.0, "win-close", "Close window"),
        ] {
            let area = rect(width - offset - 8.0, 12.0, 28.0, 28.0);
            let response = ui.interact(area, ui.id().with(label), Sense::click());
            response
                .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
            if response.hovered() {
                kit::fill(ui, area, kit::INPUT);
            }
            kit::icon(ui, area.shrink(8.0), icon, kit::SECONDARY);
            if response.clicked() {
                ui.ctx().send_viewport_cmd(match label {
                    "Minimize" => ViewportCommand::Minimized(true),
                    "Maximize" => ViewportCommand::Maximized(!maximized),
                    _ => ViewportCommand::Close,
                });
            }
        }
    }

    /// Looks like a field, and opens the search window.
    fn search_box(&mut self, ui: &mut Ui, area: Rect) {
        kit::fill(ui, area, kit::INPUT);
        let response = ui
            .interact(area, ui.id().with("search"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::Text);
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Open search")
        });
        kit::icon(ui, kit::inset(area, 10.0, 14.0, 14.0), "search", kit::MUTED);
        kit::text(
            ui,
            kit::inset(area, 30.0, area.width() - 90.0, 36.0),
            "Search mods, repositories, servers, settings...",
            Font::Regular.id(11.5),
            kit::MUTED,
            Align::Min,
        );
        kit::text(
            ui,
            kit::inset_right(area, 10.0, 40.0, 36.0),
            "Ctrl+K",
            Font::Medium.id(10.0),
            kit::MUTED,
            Align::Max,
        );
        let free = self.dialog.is_none() && self.flow.overlay.is_none();
        let keys = ui.input_mut(|input| {
            input.consume_key(egui::Modifiers::COMMAND, egui::Key::K)
                || input.consume_key(egui::Modifiers::COMMAND, egui::Key::F)
        });
        if free && self.finder.is_none() && (response.clicked() || keys) {
            self.finder = Some(Default::default());
        }
    }

    fn dock(&mut self, ui: &mut Ui) {
        let full = ui.max_rect();
        let (width, top) = (full.width(), full.height() - 88.0);
        ui.painter()
            .rect_filled(rect(0.0, top, width, 56.0), 0.0, kit::SURFACE);
        let y = top + 11.0;
        let action = rect(width - 196.0, y, 176.0, 34.0);
        // A running server must stay stoppable whatever else is going on.
        if self.screen == Screen::Servers
            && self
                .config
                .servers
                .get(self.selected_server)
                .is_some_and(|profile| {
                    matches!(
                        self.server_mgr.status(&profile.name),
                        crate::arma_server::ServerStatus::Running { .. }
                    )
                })
        {
            self.server_bar(ui, y, width);
            return;
        }
        if let Some(job) = self.job.as_ref().filter(|job| job.running()) {
            let label = job.title();
            kit::text(
                ui,
                rect(20.0, y, 230.0, 34.0),
                &label,
                Font::Semi.id(12.0),
                kit::TEXT,
                Align::Min,
            );
            let bar = rect(260.0, y + 14.0, width - 260.0 - 440.0, 6.0);
            kit::progress(ui, bar, (job.total > 0).then(|| job.fraction()));
            let step = job.steps[job.step];
            kit::text(
                ui,
                rect(width - 420.0, y, 204.0, 34.0),
                step,
                Font::Medium.id(11.5),
                kit::SECONDARY,
                Align::Max,
            );
            let cancelling = job.cancel.load(Ordering::Relaxed);
            let label = if cancelling {
                "Cancelling"
            } else {
                "Cancel Build"
            };
            if kit::button(label)
                .enabled(!cancelling)
                .show(ui, action)
                .clicked()
            {
                job.cancel.store(true, Ordering::Relaxed);
                self.queue.clear();
            }
            return;
        }
        if self.operation_bar(ui, y, width) {
            return;
        }
        if !matches!(self.screen, Screen::Modsets | Screen::Workshop) {
            self.context_bar(ui, y, width);
            return;
        }
        // A filter from the search window, until it is taken off.
        let mut left = 20.0;
        if !self.search.trim().is_empty() {
            left = 356.0;
            kit::text(
                ui,
                rect(20.0, y, 226.0, 34.0),
                &format!("Showing “{}”", self.search.trim()),
                Font::Medium.id(12.0),
                kit::ACCENT,
                Align::Min,
            );
            if kit::button("Show all")
                .show(ui, rect(254.0, y, 90.0, 34.0))
                .clicked()
            {
                self.search.clear();
            }
        }
        if self.screen == Screen::Workshop {
            self.workshop_actions(ui, y, left, width);
            return;
        }
        let Some(modset) = self.config.modsets.get(self.selected) else {
            return;
        };
        let label = format!("Build {}", modset.name);
        let label_width = ui.fonts(|f| {
            f.layout_no_wrap(label.clone(), Font::Semi.id(12.5), kit::TEXT)
                .size()
                .x
        });
        // Grows to the left with the name.
        let mut action = action;
        action.min.x = (action.right() - label_width - 48.0)
            .max(620.0)
            .min(action.left());
        let changes = self.changes(modset);
        let built = self.state.built.contains_key(&modset.name);
        let text = match (self.scan.is_some(), built, changes) {
            (false, ..) => "Checking files…".into(),
            (_, false, _) => "Not built yet".into(),
            (_, _, 0) => "Nothing changed".into(),
            (_, _, count) => format!("{} to build", kit::count(count, "change")),
        };
        kit::text(
            ui,
            rect(left, y, action.left() - left - 16.0, 34.0),
            &text,
            Font::Medium.id(12.0),
            kit::SECONDARY,
            Align::Max,
        );
        let button = kit::button(&label)
            .icon("play")
            .enabled(self.scan.is_some() && !self.busy());
        let button = if built && changes == 0 {
            button
        } else {
            button.primary()
        };
        if button.show(ui, action).clicked() {
            self.request_build(self.selected, None);
        }
    }

    fn footer(&mut self, ui: &mut Ui) {
        let full = ui.max_rect();
        let (width, y) = (full.width(), full.height() - 32.0);
        let half = width - if self.update.is_some() { 480.0 } else { 320.0 };
        if let Some(notice) = &self.notice {
            let life = Duration::from_secs(if notice.error { 30 } else { 8 });
            if notice.since.elapsed() < life {
                let color = if notice.error { kit::DANGER } else { kit::TEXT };
                let area = rect(20.0, y, half, 32.0);
                kit::text(
                    ui,
                    area,
                    &notice.text,
                    Font::Medium.id(11.0),
                    color,
                    Align::Min,
                );
                ui.interact(area, ui.id().with("notice"), Sense::hover())
                    .on_hover_text(&notice.text);
                ui.ctx().request_repaint_after(Duration::from_millis(500));
            } else {
                self.notice = None;
            }
        }
        if self.notice.is_none() {
            let text = match self.config.modsets.get(self.selected).filter(|_| {
                matches!(
                    self.screen,
                    Screen::Modsets | Screen::Workshop | Screen::Builds
                )
            }) {
                Some(modset) => {
                    let mut built = self.state.history.iter();
                    let built = built.find(|record| {
                        record.modset == modset.name && record.result == Outcome::Built
                    });
                    let built = built.map_or("not built here yet".into(), |record| {
                        format!("last built {}", when(record.at))
                    });
                    format!("Modset: {}  ·  {built}", modset.name)
                }
                None => format!(
                    "{} running  ·  {}  ·  {}",
                    self.server_mgr.running_count(),
                    kit::count(self.config.servers.len(), "server"),
                    kit::count(self.config.modsets.len(), "modset")
                ),
            };
            kit::caption(ui, rect(20.0, y, half, 32.0), &text, Align::Min);
        }
        let (word, color) = if self.busy() {
            ("Working", kit::ACCENT)
        } else if self.scanning {
            ("Checking", kit::ACCENT)
        } else {
            ("Ready", kit::TEXT)
        };
        let text = format!("{word}  ·  Stepon {}", env!("CARGO_PKG_VERSION"));
        let used = kit::caption(ui, rect(width - 260.0, y, 240.0, 32.0), &text, Align::Max);
        kit::dot(ui, pos2(width - 32.0 - used, y + 16.0), 6.0, color);
    }

    fn look_for_update(&self) {
        if self.config.options.check_for_updates
            && let Some(address) = updates::address()
        {
            self.spawn(move |send| {
                // Being offline is no reason to complain.
                if let Ok(Some(update)) = updates::find(&address) {
                    send(Event::Update(update));
                }
            });
        }
    }

    pub fn offer_update(&mut self, update: updates::Update) {
        self.update = Some(update);
    }

    /// Why Stepon can't restart now.
    fn update_blocker(&self) -> Option<&'static str> {
        if self.busy() {
            return Some("Wait for the current operation to finish");
        }
        if self.wizard.is_some() {
            return Some("Finish the setup first");
        }
        let waits = |name: &String| {
            let (add, remove) = self.folder_changes(name);
            !add.is_empty() || !remove.is_empty()
        };
        // Ticks live only as long as the window.
        if self.repo_picks.keys().any(waits) {
            return Some("Release or untick the waiting changes under Repositories first");
        }
        None
    }

    fn update_button(&mut self, ui: &mut Ui) {
        let Some(update) = self.update.clone() else {
            return;
        };
        let full = ui.max_rect();
        let blocker = self.update_blocker();
        let label = if self.updating {
            "Downloading…".to_owned()
        } else {
            format!("Update to {}", update.version)
        };
        let button = kit::button(&label)
            .primary()
            .size(11.0)
            .enabled(!self.updating && blocker.is_none())
            .show(
                ui,
                rect(full.width() - 420.0, full.height() - 27.0, 150.0, 22.0),
            );
        if button.clicked() {
            self.start_update(update);
            return;
        }
        button.on_hover_text(blocker.unwrap_or(if update.can_install() {
            "Downloads it and restarts Stepon. Servers keep running"
        } else {
            "Opens the download page"
        }));
    }

    fn start_update(&mut self, update: updates::Update) {
        if !update.can_install() {
            self.ctx.open_url(egui::OpenUrl::new_tab(update.page));
            return;
        }
        // Asked before the file moves: Linux names a replaced program differently.
        let program = match std::env::current_exe() {
            Ok(program) => program,
            Err(error) => return self.notify(Err(format!("Stepon was not updated: {error}"))),
        };
        self.updating = true;
        self.spawn(move |send| {
            let result = updates::install(&update, &program);
            send(Event::Updated(program, result));
        });
    }

    /// The program is replaced: restart, or leave it for the next start when something began
    /// during the download.
    fn finish_update(&mut self, program: PathBuf, result: Result<(), String>) {
        self.updating = false;
        if let Err(error) = result {
            self.notify(Err(format!("Stepon was not updated: {error}")));
            return;
        }
        self.update = None;
        self.flush_server_form();
        self.flush_repo_form();
        if self.update_blocker().is_some() || !self.keep_game() {
            self.notify(Ok("Stepon is updated. Restart it when you're ready".into()));
            return;
        }
        updates::restart_later(program);
        self.allow_close_with_servers = true;
        self.ctx.send_viewport_cmd(ViewportCommand::Close);
    }

    fn save_window_geometry(&self, ctx: &egui::Context) {
        let state = ctx.input(|input| {
            let vp = input.viewport();
            let rect = vp.inner_rect.or(vp.outer_rect);
            let outer = vp.outer_rect;
            WindowState {
                width: rect.map_or(window_state::DEFAULT_WIDTH, |r| r.width()),
                height: rect.map_or(window_state::DEFAULT_HEIGHT, |r| r.height()),
                x: outer.map(|r| r.min.x),
                y: outer.map(|r| r.min.y),
                maximized: vp.maximized.unwrap_or(false),
            }
        });
        window_state::save(&self.folder, &state);
    }

    fn poll_a2s_if_due(&mut self) {
        if self.last_a2s_poll.elapsed() < Duration::from_secs(5) {
            return;
        }
        self.last_a2s_poll = Instant::now();
        let running: Vec<(String, u16)> = self
            .config
            .servers
            .iter()
            .filter(|p| {
                matches!(
                    self.server_mgr.status(&p.name),
                    crate::arma_server::ServerStatus::Running { .. }
                )
            })
            .map(|p| (p.name.clone(), p.port))
            .collect();
        if running.is_empty() {
            self.live_info.clear();
            return;
        }
        self.spawn(move |send| {
            let mut results = HashMap::new();
            for (name, port) in running {
                if let Some(info) = a2s::query_local(port) {
                    results.insert(name, info);
                }
            }
            send(Event::LiveInfo(results));
        });
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.receive();
        if self.last_server_poll.elapsed() >= Duration::from_millis(250) {
            self.last_server_poll = Instant::now();
            let active_rpt = (self.screen == Screen::Servers && matches!(self.server_tab, 0 | 4))
                .then(|| self.config.servers.get(self.selected_server))
                .flatten()
                .map(|p| p.name.clone());
            let events = self
                .server_mgr
                .poll_events(&self.config, active_rpt.as_deref());
            for ev in events {
                if let Some((srv_name, code, restarting)) = ev.crash.filter(|_| ev.alert)
                    && self.config.options.webhook_on_crash
                    && !self.config.options.discord_webhook.trim().is_empty()
                {
                    let url = self.config.options.discord_webhook.clone();
                    self.spawn(move |send| {
                        let payload = webhook::build_crash_payload(&srv_name, code, restarting);
                        if let Err(err) = webhook::post_json(&url, &payload) {
                            send(Event::WebhookSent(Err(err)));
                        }
                    });
                }
                self.notify(ev.notice);
            }
        }
        if self.closing && self.server_mgr.running_count() == 0 {
            self.closing = false;
            self.allow_close_with_servers = true;
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        if self.server_mgr.running_count() > 0 {
            self.poll_a2s_if_due();
        }
        if self.server_mgr.running_count() > 0 || self.screen == Screen::Servers {
            ctx.request_repaint_after(Duration::from_millis(300));
        }
        // Closing mid-build would leave the worker cut off between two renames;
        // closing with running servers prompts to stop them cleanly or leave them running.
        if ctx.input(|input| input.viewport().close_requested()) {
            if self.busy() {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.notify(Err(
                    "An operation is still running. Cancel it before closing".into(),
                ));
            } else if self.server_mgr.running_count() > 0 && !self.allow_close_with_servers {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.dialog = Some(Dialog::QuitWithServers(self.server_mgr.running_count()));
            } else {
                self.save_window_geometry(ctx);
            }
        }
        resize_edges(ctx);
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(kit::CANVAS))
            .show(ctx, |ui| {
                if let Some(mut wizard) = self.wizard.take() {
                    self.top_bar_setup(ui);
                    if !self.setup_screen(ui, &mut wizard) {
                        self.wizard = Some(wizard);
                    }
                    self.footer(ui);
                    return;
                }
                self.top_bar(ui);
                match self.screen {
                    Screen::Overview => self.overview(ui),
                    Screen::Modsets => self.modsets_screen(ui),
                    Screen::Workshop => self.workshop_screen(ui),
                    Screen::Builds => self.builds_screen(ui),
                    Screen::Links => self.links_screen(ui),
                    Screen::Repos => self.repos_screen(ui),
                    Screen::Servers => self.servers_screen(ui),
                    Screen::Keys => self.keys_screen(ui),
                    Screen::Settings => self.settings_screen(ui),
                }
                self.dock(ui);
                self.footer(ui);
                self.update_button(ui);
            });
        self.show_dialog(ctx);
        self.flow_dialog(ctx);
        self.search_dialog(ctx);
    }
}

/// The window has no system frame, so its borders have to resize it here.
fn resize_edges(ctx: &egui::Context) {
    use egui::{CursorIcon, ResizeDirection as Edge};
    let (pointer, screen, pressed, fixed) = ctx.input(|input| {
        let viewport = input.viewport();
        (
            input.pointer.hover_pos(),
            input.screen_rect(),
            input.pointer.primary_pressed(),
            viewport.maximized.unwrap_or(false) || viewport.fullscreen.unwrap_or(false),
        )
    });
    let Some(at) = pointer.filter(|_| !fixed) else {
        return;
    };
    const GRIP: f32 = 5.0;
    let (west, east) = (at.x < screen.left() + GRIP, at.x > screen.right() - GRIP);
    let (north, south) = (at.y < screen.top() + GRIP, at.y > screen.bottom() - GRIP);
    let (edge, cursor) = match (north, south, west, east) {
        (true, _, true, _) => (Edge::NorthWest, CursorIcon::ResizeNwSe),
        (true, _, _, true) => (Edge::NorthEast, CursorIcon::ResizeNeSw),
        (_, true, true, _) => (Edge::SouthWest, CursorIcon::ResizeNeSw),
        (_, true, _, true) => (Edge::SouthEast, CursorIcon::ResizeNwSe),
        (true, ..) => (Edge::North, CursorIcon::ResizeVertical),
        (_, true, ..) => (Edge::South, CursorIcon::ResizeVertical),
        (_, _, true, _) => (Edge::West, CursorIcon::ResizeHorizontal),
        (_, _, _, true) => (Edge::East, CursorIcon::ResizeHorizontal),
        _ => return,
    };
    ctx.set_cursor_icon(cursor);
    if pressed {
        ctx.send_viewport_cmd(ViewportCommand::BeginResize(edge));
    }
}
