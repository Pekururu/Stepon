//! Task-oriented landing page, contextual actions and profile editors.
use super::{
    onboarding::{Wizard, gameplay, heading, note, rotation},
    screens::{list_area, pane_foot},
    *,
};
use crate::{
    arma_server::ServerStatus,
    config::ServerProfile,
    server::KeyState,
    setup::{self, Gameplay},
};
use egui::vec2;

pub(super) enum Overlay {
    Build(usize),
    Add(String, String),
    /// PBOs that are in two mods of a modset.
    Clashes(usize),
    /// Workshop items that a modset's mods require.
    Requires(usize),
}
/// The game settings of one server while they are edited.
pub(super) struct GameEdit {
    server: usize,
    path: PathBuf,
    game: Gameplay,
    saved: Gameplay,
    /// The file was not made by Stepon, so only a click may replace it.
    external: bool,
}
#[derive(Default)]
pub(super) struct Workspace {
    pub activity: VecDeque<(String, String, bool)>,
    pub overlay: Option<Overlay>,
    pub game: Option<GameEdit>,
    pub workshop: String,
    pub selected: HashSet<String>,
    /// Every Workshop item that a modset uses.
    pub used: Vec<String>,
    pub issues: Vec<String>,
    pub checks: HashMap<String, setup::Readiness>,
}

pub(super) fn label(ui: &Ui, r: Rect, s: &str, color: Color32) {
    kit::text(ui, r, s, Font::Medium.id(12.0), color, Align::Min);
}
pub(super) fn row(
    ui: &mut Ui,
    title: &str,
    detail: &str,
    action: &str,
    id: impl std::hash::Hash,
) -> bool {
    let (r, response) = kit::row(ui, 58.0, Sense::hover());
    kit::row_background(ui, r, false, false, response.hovered());
    label(
        ui,
        rect(r.left() + 16.0, r.top() + 8.0, r.width() - 166.0, 20.0),
        title,
        kit::TEXT,
    );
    kit::text(
        ui,
        rect(r.left() + 16.0, r.top() + 28.0, r.width() - 166.0, 20.0),
        detail,
        Font::Regular.id(11.5),
        kit::SECONDARY,
        Align::Min,
    );
    kit::button(action)
        .salt(id)
        .size(11.0)
        .show(ui, kit::inset_right(r, 16.0, 118.0, 30.0))
        .clicked()
}

impl App {
    pub(super) fn select_profile(&mut self, index: usize) {
        self.selected_server = index;
        self.server_form.reset();
        self.server_tab = 0;
        self.screen = Screen::Servers;
        self.flow.issues.clear();
        self.flow.game = None;
        self.rcon_input.clear();
        self.rcon_output = None;
    }
    pub(super) fn new_server(&mut self) {
        if self.may_save && !self.busy() {
            self.wizard = Some(Wizard::additional(&self.folder, &self.config));
        }
    }
    pub(super) fn check_profile(&mut self, p: &ServerProfile) -> bool {
        let plan = arma_server::build_launch_plan(&self.config, p);
        let check = setup::check(&self.config, p, &plan, true);
        let ok = check.blockers.is_empty();
        self.flow.issues = check.blockers.clone();
        self.flow.checks.insert(p.name.clone(), check);
        ok
    }
    pub(super) fn unsaved_game(&self) -> bool {
        self.flow.game.as_ref().is_some_and(|edit| {
            edit.server == self.selected_server && !edit.external && edit.game != edit.saved
        })
    }
    /// Saves changed game settings. False when that failed.
    pub(super) fn keep_game(&mut self) -> bool {
        !self.unsaved_game() || self.save_game()
    }
    fn save_game(&mut self) -> bool {
        let index = self.selected_server;
        let (Some(edit), Some(profile)) = (&self.flow.game, self.config.servers.get(index)) else {
            return true;
        };
        let game = edit.game.clone();
        let path = match game.create(&self.folder, profile.port) {
            Ok(path) => path,
            Err(error) => {
                self.notify(Err(error));
                return false;
            }
        };
        let saved = self.edit_scoped(scope::SERVERS, |config| {
            config.servers[index].config_file = path.clone()
        });
        if saved {
            self.server_form.reset();
            self.flow.game = Some(GameEdit {
                server: index,
                path,
                saved: game.clone(),
                game,
                external: false,
            });
            self.notify(Ok(
                "Configuration saved. It applies on the next start.".into()
            ));
        }
        saved
    }
    pub(super) fn launch_selected(&mut self) {
        if self.busy() || !self.may_save {
            self.notify(Err(
                "Finish the current operation and resolve configuration errors first".into(),
            ));
            return;
        }
        let Some(p) = self.config.servers.get(self.selected_server).cloned() else {
            return;
        };
        self.server_tab = 0;
        if !self.check_profile(&p) {
            self.notify(Err(self.flow.issues.join(" · ")));
            return;
        }
        self.live_info.remove(&p.name);
        let result = self.server_mgr.start(&self.config, &p);
        if let Err(e) = &result {
            self.flow.issues.push(e.clone());
        }
        self.notify(result.map(|pid| {
            format!(
                "{} starting (PID {pid}). Waiting for a local query response.",
                p.name
            )
        }));
    }
    pub(super) fn summary_status(&self, p: &ServerProfile) -> String {
        match self.server_mgr.status(&p.name) {
            ServerStatus::Running { uptime_secs, .. } => {
                if let Some(live) = self.live_info.get(&p.name) {
                    format!(
                        "Responding   ·   {}/{} players   ·   {}   ·   {} ms",
                        live.players, live.max_players, live.map, live.ping_ms
                    )
                } else if uptime_secs < 30 {
                    "Starting   ·   Waiting for local query".into()
                } else {
                    "Process running   ·   No local query response".into()
                }
            }
            ServerStatus::Stopping => "Stopping".into(),
            ServerStatus::Stopped => format!("Stopped   ·   UDP {}", p.port),
            ServerStatus::Crashed { restarting, .. } => if restarting {
                "Restarting"
            } else {
                "Failed · See console"
            }
            .into(),
        }
    }
    pub(super) fn key_count(&self) -> usize {
        self.scan
            .as_ref()
            .and_then(|s| s.keys.as_ref().ok())
            .map_or(0, |keys| {
                keys.iter()
                    .filter(|k| matches!(k.state, KeyState::Missing | KeyState::Differs))
                    .count()
            })
    }
    pub(super) fn activity_rows(&self, ui: &mut Ui) {
        for (at, text, error) in &self.flow.activity {
            let (r, _) = kit::row(ui, 30.0, Sense::hover());
            kit::text(
                ui,
                kit::inset(r, 16.0, 74.0, 26.0),
                at,
                Font::Mono.id(11.0),
                kit::MUTED,
                Align::Min,
            );
            label(
                ui,
                kit::inset(r, 92.0, r.width() - 110.0, 26.0),
                text,
                if *error { kit::DANGER } else { kit::SECONDARY },
            );
        }
        for record in &self.state.history {
            let (r, _) = kit::row(ui, 30.0, Sense::hover());
            label(
                ui,
                kit::inset(r, 16.0, r.width() - 32.0, 26.0),
                &format!(
                    "{}   ·   {}   ·   {}",
                    when(record.at),
                    record.modset,
                    record.detail
                ),
                kit::SECONDARY,
            );
        }
        if self.flow.activity.is_empty() && self.state.history.is_empty() {
            let (r, _) = kit::row(ui, 44.0, Sense::hover());
            label(
                ui,
                kit::inset(r, 16.0, r.width() - 32.0, 26.0),
                "Builds and session activity will appear here.",
                kit::MUTED,
            );
        }
    }
    pub(super) fn operation_bar(&self, ui: &mut Ui, y: f32, width: f32) -> bool {
        let (text, progress, cancel) =
            if let Some(j) = self.steam_job.as_ref().filter(|j| j.running) {
                (
                    j.log.last().unwrap_or(&j.label).clone(),
                    (j.total > 0).then(|| j.fraction()),
                    &j.cancel,
                )
            } else if let Some(j) = self.repo_job.as_ref().filter(|j| j.running) {
                (
                    j.log
                        .last()
                        .cloned()
                        .unwrap_or_else(|| j.repository.clone()),
                    (j.total > 0).then(|| j.fraction()),
                    &j.cancel,
                )
            } else {
                return false;
            };
        label(ui, rect(20.0, y, width - 540.0, 34.0), &text, kit::TEXT);
        kit::progress(ui, rect(width - 500.0, y + 14.0, 330.0, 6.0), progress);
        if kit::button("Cancel job")
            .show(ui, rect(width - 150.0, y, 130.0, 34.0))
            .clicked()
        {
            cancel.store(true, Ordering::Relaxed);
        }
        true
    }
    pub(super) fn context_bar(&mut self, ui: &mut Ui, y: f32, width: f32) {
        let main = rect(width - 176.0, y, 156.0, 34.0);
        let hint: String = match self.screen {
            Screen::Repos => return self.release_bar(ui, y, width),
            Screen::Servers => return self.server_bar(ui, y, width),
            Screen::Links => {
                if kit::button("Back to repositories").show(ui, main).clicked() {
                    self.screen = Screen::Repos;
                }
                "Changes here take effect at once. Ticks under Repositories wait for a release."
                    .into()
            }
            Screen::Keys => {
                if kit::button("Back to servers")
                    .show(ui, rect(width - 322.0, y, 138.0, 34.0))
                    .clicked()
                {
                    self.screen = Screen::Servers;
                }
                let button = kit::button("Install Keys").icon("key");
                let button = if self.key_count() > 0 && !self.scanning {
                    button.primary()
                } else {
                    button.enabled(false)
                };
                if button.show(ui, main).clicked() {
                    self.change_keys(crate::server::install_keys, "installed");
                }
                "Players can only join with mods whose keys are installed.".into()
            }
            Screen::Builds => match self.queue.len() {
                0 => "Click a build to read its log.".into(),
                count => format!("{} waiting", kit::count(count, "build")),
            },
            Screen::Settings if self.settings_tab != 1 => String::new(),
            Screen::Settings => "Signing is optional for unmodified mods.".into(),
            _ => return self.next_bar(ui, y, width),
        };
        label(
            ui,
            rect(20.0, y, width - 360.0, 34.0),
            &hint,
            kit::SECONDARY,
        );
    }
    pub(super) fn profile_status(
        &mut self,
        ui: &mut Ui,
        area: Rect,
        p: &ServerProfile,
        plan: &LaunchPlan,
    ) {
        let running = matches!(
            self.server_mgr.status(&p.name),
            ServerStatus::Running { .. }
        );
        kit::scroll(
            ui,
            list_area(area, 6.0).shrink2(vec2(18.0, 0.0)),
            "server-checks",
            |ui| {
                heading(ui, "LAUNCH READINESS");
                let check = self
                    .flow
                    .checks
                    .get(&p.name)
                    .or_else(|| self.scan.as_ref()?.readiness.get(self.selected_server));
                if let Some(check) = check {
                    if check.blockers.is_empty() {
                        note(
                            ui,
                            if self.flow.checks.contains_key(&p.name) {
                                "Preflight passed at last check"
                            } else {
                                "Files resolved. UDP ports are checked before launch."
                            },
                            kit::ACCENT,
                        );
                    }
                    for problem in check.blockers.iter().chain(&check.notes) {
                        note(ui, problem, kit::DANGER);
                    }
                    for problem in &self.flow.issues {
                        if !check.blockers.contains(problem) {
                            note(ui, problem, kit::DANGER);
                        }
                    }
                }
                note(
                    ui,
                    &format!(
                        "UDP {}   ·   {} shared mods   ·   {} server-only",
                        p.port,
                        plan.regular_mods.len(),
                        plan.server_mods.len(),
                    ),
                    kit::TEXT,
                );
                let keys = self.key_count();
                if keys > 0 {
                    let (line, _) = kit::row(ui, 40.0, Sense::hover());
                    label(
                        ui,
                        kit::inset(line, 0.0, line.width() - 130.0, 32.0),
                        &format!(
                            "{} missing or outdated. Players with those mods can't join.",
                            kit::count(keys, "server key")
                        ),
                        kit::ACCENT,
                    );
                    if kit::button("Review keys")
                        .size(11.0)
                        .show(ui, kit::inset_right(line, 0.0, 110.0, 28.0))
                        .clicked()
                    {
                        self.screen = Screen::Keys;
                    }
                }
                if !plan.regular_mods.is_empty()
                    && let Some(Err(e)) = self.scan.as_ref().map(|s| &s.keys)
                {
                    note(
                        ui,
                        &format!("Cannot verify workspace keys. {e}"),
                        kit::DANGER,
                    );
                }
                if !p.executable.as_os_str().is_empty()
                    && p.executable.with_file_name("keys") != self.config.paths.server_keys
                {
                    note(
                        ui,
                        "This installation uses a different keys folder. Check its keys separately.",
                        kit::ACCENT,
                    );
                }
                heading(ui, "CONNECTION");
                if let Some(live) = self.live_info.get(&p.name).filter(|_| running) {
                    note(
                        ui,
                        &format!(
                            "{}   ·   {}   ·   {}/{} players   ·   {}",
                            live.name, live.map, live.players, live.max_players, live.mission
                        ),
                        kit::TEXT,
                    );
                }
                if let ServerStatus::Running { pid, restarts, .. } = self.server_mgr.status(&p.name)
                {
                    let (up, target) = self.server_mgr.hc_counts(&p.name);
                    let mut text = format!(
                        "PID {pid}   ·   {}",
                        kit::count(restarts as usize, "restart")
                    );
                    if target > 0 {
                        text += &format!("   ·   {up} of {target} headless clients");
                    }
                    note(ui, &text, kit::SECONDARY);
                    let mission = self.server_mgr.rpt_tailer(&p.name).and_then(|tail| {
                        tail.lines.iter().rev().find(|line| {
                            line.contains("Mission ")
                                && (line.contains("read from bank") || line.contains("started"))
                        })
                    });
                    if let Some(line) = mission {
                        note(ui, &format!("Latest mission log   ·   {line}"), kit::TEXT);
                    } else {
                        note(
                            ui,
                            "Mission start unconfirmed. Check the console or join the lobby.",
                            kit::SECONDARY,
                        );
                    }
                }
                note(
                    ui,
                    "External access unverified. Test a direct connection from another network using the public host and game port.",
                    kit::SECONDARY,
                );
                note(
                    ui,
                    &format!("Server executable   ·   {}", plan.executable.display()),
                    kit::MUTED,
                );
                if !p.config_file.as_os_str().is_empty() {
                    note(
                        ui,
                        &format!("Configuration   ·   {}", p.config_file.display()),
                        kit::MUTED,
                    );
                }
            },
        );
        pane_foot(
            ui,
            area,
            "Local query status is independent of internet reachability.",
            "",
        );
    }
    pub(super) fn gameplay_tab(
        &mut self,
        ui: &mut Ui,
        area: Rect,
        p: &ServerProfile,
        plan: &LaunchPlan,
    ) {
        let missions = self.server_tab == 3;
        let Some(check) = self
            .scan
            .as_ref()
            .and_then(|s| s.readiness.get(self.selected_server))
            .cloned()
        else {
            return;
        };
        let external = !p.config_file.as_os_str().is_empty() && check.gameplay.is_none();
        if self
            .flow
            .game
            .as_ref()
            .is_none_or(|edit| edit.server != self.selected_server || edit.path != p.config_file)
        {
            let game = check
                .gameplay
                .clone()
                .unwrap_or_else(|| Gameplay::new(&p.name));
            self.flow.game = Some(GameEdit {
                server: self.selected_server,
                path: p.config_file.clone(),
                saved: game.clone(),
                game,
                external,
            });
        }
        let mut save = false;
        let mut browse = false;
        let edit = self.flow.game.as_mut().unwrap();
        let external = edit.external;
        let (game, saved) = (&mut edit.game, &edit.saved);
        kit::scroll(
            ui,
            list_area(area, 10.0).shrink2(vec2(20.0, 0.0)),
            if missions { "rotation" } else { "gameplay" },
            |ui| {
                if external {
                    note(
                        ui,
                        "External configuration. Creating a replacement uses the fields below and leaves the original file untouched. Change the reference under Advanced.",
                        kit::ACCENT,
                    );
                }
                if missions {
                    let (r, _) = kit::row(ui, 44.0, Sense::hover());
                    browse = kit::button("Import mission PBO")
                        .enabled(plan.executable.is_absolute())
                        .show(ui, kit::inset(r, 0.0, 176.0, 32.0))
                        .clicked();
                    note(
                        ui,
                        "Check missions in launch order. Use the up arrow to move one earlier.",
                        kit::SECONDARY,
                    );
                    rotation(ui, game, &check.missions);
                } else {
                    gameplay(ui, game);
                }
                let (r, _) = kit::row(ui, 58.0, Sense::hover());
                save = kit::button(if external {
                    "Create replacement cfg"
                } else {
                    "Save configuration"
                })
                .enabled(
                    self.may_save
                        && !self.scanning
                        && (external || p.config_file.as_os_str().is_empty() || game != saved),
                )
                .show(ui, kit::inset(r, 0.0, 214.0, 34.0))
                .clicked();
            },
        );
        if save {
            self.save_game();
        }
        if browse {
            let exe = plan.executable.clone();
            self.spawn(move |send| {
                if let Some(file) = rfd::FileDialog::new()
                    .add_filter("Arma mission", &["pbo"])
                    .pick_file()
                {
                    send(Event::MissionImported(setup::import_mission(&exe, &file)));
                }
            });
        }
        pane_foot(
            ui,
            area,
            "Start saves changes too. Earlier versions of the file are kept.",
            "",
        );
    }
    pub(super) fn workshop_actions(&mut self, ui: &mut Ui, y: f32, left: f32, width: f32) {
        let main = rect(width - 176.0, y, 156.0, 34.0);
        let second = rect(width - 344.0, y, 160.0, 34.0);
        let free = !self.busy();
        let picked = self.flow.selected.len();
        if picked > 0 {
            let mut ids: Vec<String> = self.flow.selected.iter().cloned().collect();
            ids.sort();
            if kit::button(&format!("Clear selection ({picked})"))
                .show(ui, rect(width - 512.0, y, 160.0, 34.0))
                .clicked()
            {
                self.flow.selected.clear();
            }
            if kit::button(&format!("Add {picked} to modset"))
                .show(ui, second)
                .clicked()
            {
                let wanted = self.wanted(ids.into_iter().map(|id| (id, String::new())));
                self.browse(wanted, String::new());
                self.flow.selected.clear();
            } else if kit::button("Update selected")
                .primary()
                .enabled(free)
                .show(ui, main)
                .on_hover_text("Download them again with SteamCMD")
                .clicked()
            {
                self.start_steamcmd_workshop(ids);
            }
            return;
        }
        kit::input(
            ui,
            rect(left, y, width - 358.0 - left, 34.0),
            "Workshop URL or ID",
            &mut self.flow.workshop,
            "Paste a Workshop link to add a mod",
            false,
        );
        let Some(id) = setup::workshop_number(&self.flow.workshop).map(String::from) else {
            if kit::button("Update all in use")
                .icon("refresh")
                .enabled(free && !self.flow.used.is_empty())
                .show(ui, main)
                .on_hover_text("Get the latest version of every mod in a modset, with SteamCMD")
                .clicked()
            {
                self.start_steamcmd_workshop(self.flow.used.clone());
            }
            return;
        };
        if kit::button("Add to modset").show(ui, second).clicked() {
            let title = self
                .scan
                .as_ref()
                .and_then(|s| s.workshop.iter().find(|m| m.id == id))
                .map_or_else(|| format!("@{id}"), |m| m.name.clone());
            self.flow.overlay = Some(Overlay::Add(id, title));
        } else if kit::button("Download")
            .primary()
            .enabled(free)
            .show(ui, main)
            .clicked()
        {
            self.workshop_tab = 1;
            self.search = id.clone();
            self.start_steamcmd_workshop(vec![id]);
        }
    }
    pub(super) fn flow_dialog(&mut self, ctx: &egui::Context) {
        let Some(overlay) = self.flow.overlay.take() else {
            return;
        };
        let mut close = false;
        let title = match &overlay {
            Overlay::Build(_) => "Build preview",
            Overlay::Clashes(_) => "PBOs that are in two mods",
            Overlay::Requires(_) => "Required Workshop mods",
            Overlay::Add(id, _) if id.is_empty() => "Apply modset to server",
            Overlay::Add(..) => "Add Workshop item",
        };
        let mut add = Vec::new();
        let dismiss = kit::modal(ctx, "flow-dialog", vec2(720.0, 500.0), |ui, a| {
            kit::text(
                ui,
                rect(a.left() + 22.0, a.top() + 14.0, 500.0, 36.0),
                title,
                Font::Bold.id(18.0),
                kit::TEXT,
                Align::Min,
            );
            close = kit::button("Close")
                .show(ui, rect(a.right() - 112.0, a.bottom() - 54.0, 90.0, 32.0))
                .clicked();
            let content = rect(
                a.left() + 22.0,
                a.top() + 58.0,
                a.width() - 44.0,
                a.height() - 126.0,
            );
            kit::scroll(ui, content, title, |ui| match &overlay {
                Overlay::Clashes(idx) => {
                    note(
                        ui,
                        "The later mod wins. Reorder mods, or exclude the file from one of them.",
                        kit::SECONDARY,
                    );
                    self.clash_rows(ui, *idx);
                }
                Overlay::Requires(idx) => add = self.requirement_rows(ui, *idx),
                Overlay::Build(idx) => {
                    if let Some(m) = self.config.modsets.get(*idx) {
                        let old = self.state.built.get(&m.name);
                        let mut active = HashSet::new();
                        if let Some(result) = self.scan.as_ref().and_then(|s| s.plans.get(&m.name))
                        {
                            match result {
                                Ok(plan) => note(
                                    ui,
                                    &format!(
                                        "{}   ·   {} planned   ·   {} missing   ·   {} clashes",
                                        m.name,
                                        format_bytes(plan.bytes()),
                                        plan.missing.len(),
                                        plan.clashes.len()
                                    ),
                                    if plan.missing.is_empty() {
                                        kit::ACCENT
                                    } else {
                                        kit::DANGER
                                    },
                                ),
                                Err(e) => note(ui, e, kit::DANGER),
                            }
                        }
                        for o in &m.outputs {
                            let uses = self.modset_usage(o);
                            heading(ui, &o.folder);
                            note(ui, &uses, kit::SECONDARY);
                            for item in o.active() {
                                let key = engine::key(o, item);
                                let state = match self.status(m, o, item) {
                                    Status::Missing => "Missing",
                                    Status::Checking => "Checking",
                                    Status::Changed
                                        if old.is_some_and(|s| s.contains_key(&key)) =>
                                    {
                                        "Update"
                                    }
                                    Status::Changed => "Add",
                                    _ => "Unchanged",
                                };
                                active.insert(key);
                                if state != "Unchanged" {
                                    note(ui, &format!("{state}   ·   {}", item.name), kit::TEXT);
                                }
                            }
                        }
                        if let Some(old) = old {
                            for key in old.keys().filter(|key| !active.contains(*key)) {
                                note(
                                    ui,
                                    &format!(
                                        "Remove   ·   {}",
                                        key.split('|').nth(2).unwrap_or(key)
                                    ),
                                    kit::DANGER,
                                );
                            }
                        }
                        if self.clashes(*idx) > 0 {
                            heading(ui, "IN TWO MODS");
                            self.clash_rows(ui, *idx);
                        }
                    }
                }
                Overlay::Add(..) => {
                    if self.config.modsets.is_empty() {
                        note(ui, "Create a modset in Mods first.", kit::SECONDARY);
                    }
                    let mut chosen = None;
                    for (i, m) in self.config.modsets.iter().enumerate() {
                        if row(ui, &m.name, &self.summary(m).0, "Select", i) {
                            chosen = Some(i);
                        }
                    }
                    if let Some(i) = chosen {
                        match &overlay {
                            Overlay::Add(id, _) if id.is_empty() => {
                                let idx = self.selected_server;
                                close = self.edit_scoped(scope::SERVERS, |c| {
                                    let p = &mut c.servers[idx];
                                    for o in c.modsets[i]
                                        .outputs
                                        .iter()
                                        .filter(|o| o.active().next().is_some())
                                    {
                                        let list = if o.server_only {
                                            &mut p.server_mods
                                        } else {
                                            &mut p.extra_mods
                                        };
                                        if !list.contains(&o.folder) {
                                            list.push(o.folder.clone());
                                        }
                                    }
                                });
                                self.server_tab = 2;
                            }
                            Overlay::Add(id, title) => {
                                self.selected = i;
                                let form = dialogs::ModForm::workshop(
                                    i,
                                    &self.config.modsets[i],
                                    id,
                                    title,
                                );
                                self.dialog = Some(Dialog::Mod(form));
                                close = true;
                            }
                            _ => {}
                        }
                    }
                }
            });
            if let Overlay::Build(i) = overlay
                && kit::button("Build now")
                    .enabled(!self.busy() && !self.scanning)
                    .primary()
                    .show(ui, rect(a.left() + 22.0, a.bottom() - 54.0, 134.0, 32.0))
                    .clicked()
            {
                close = true;
                self.request_build(i, None);
            }
        });
        if !add.is_empty() {
            let wanted = self.wanted(add.into_iter());
            self.browse(wanted, "Required by mods in this modset".into());
            return;
        }
        if !close && !dismiss {
            self.flow.overlay = Some(overlay);
        }
    }

    pub(super) fn clashes(&self, modset: usize) -> usize {
        self.config
            .modsets
            .get(modset)
            .and_then(|modset| self.scan.as_ref()?.plans.get(&modset.name))
            .and_then(|plan| plan.as_ref().ok())
            .map_or(0, |plan| plan.clashes.len())
    }

    fn clash_rows(&self, ui: &mut Ui, modset: usize) {
        let plan = self
            .config
            .modsets
            .get(modset)
            .and_then(|modset| self.scan.as_ref()?.plans.get(&modset.name))
            .and_then(|plan| plan.as_ref().ok());
        for clash in plan.iter().flat_map(|plan| &plan.clashes) {
            note(
                ui,
                &format!(
                    "{}   ·   {} wins over {}",
                    clash.file, clash.winner, clash.loser
                ),
                kit::TEXT,
            );
        }
    }

    /// Lists required items that are missing. Returns those the user wants to add.
    fn requirement_rows(&self, ui: &mut Ui, modset: usize) -> Vec<(String, String)> {
        let Some(modset) = self.config.modsets.get(modset) else {
            return Vec::new();
        };
        if self.asking_steam {
            note(ui, "Reading the Workshop pages…", kit::SECONDARY);
            return Vec::new();
        }
        let ids = depends::ids(modset);
        let unread = ids.iter().filter(|id| !self.required.contains_key(*id));
        let unread = unread.count();
        if unread > 0 {
            note(
                ui,
                &format!(
                    "Steam gave no answer for {} of {}. Open this again to retry.",
                    unread,
                    kit::count(ids.len(), "mod")
                ),
                kit::DANGER,
            );
        }
        let gaps = depends::gaps(&self.config, modset, &self.required);
        if gaps.is_empty() {
            note(
                ui,
                &format!(
                    "{} contains every mod that its other mods require.",
                    modset.name
                ),
                kit::ACCENT,
            );
        }
        let mut wanted = Vec::new();
        for (index, gap) in gaps.iter().enumerate() {
            let mut detail = format!("Needed by {}", gap.needed_by.join(", "));
            if !gap.also_in.is_empty() {
                detail = format!("In {}   ·   {detail}", gap.also_in.join(", "));
            }
            if row(ui, &gap.title, &detail, "Add", ("gap", index)) {
                wanted.push((gap.id.clone(), gap.title.clone()));
            }
        }
        if gaps.len() > 1
            && row(
                ui,
                "All of the above",
                "Leave out what players load with another modset.",
                "Add all",
                "all-gaps",
            )
        {
            wanted = gaps
                .into_iter()
                .filter(|gap| gap.also_in.is_empty())
                .map(|gap| (gap.id, gap.title))
                .collect();
        }
        wanted
    }
    fn modset_usage(&self, o: &Output) -> String {
        let mut users = Vec::new();
        if let Some(scan) = &self.scan {
            for (p, plan) in self.config.servers.iter().zip(scan.launch_plans.iter()) {
                if plan
                    .regular_entries
                    .iter()
                    .chain(&plan.server_entries)
                    .any(|e| e.label.eq_ignore_ascii_case(&o.folder))
                {
                    users.push(p.name.clone());
                }
            }
            for ((repo, link), state) in scan.links.iter() {
                if *state == LinkState::Linked
                    && self
                        .config
                        .links
                        .iter()
                        .any(|l| l.name == *link && l.target == o.folder)
                {
                    users.push(repo.clone());
                }
            }
        }
        if users.is_empty() {
            "No linked servers or repositories".into()
        } else {
            format!("Used by {}", users.join(", "))
        }
    }
}
