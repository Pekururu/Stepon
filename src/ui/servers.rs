//! Arma 3 Dedicated Server Manager screen: multiple profiles, two-column `-mod=` vs
//! `-serverMod=` visual picker with live Found/Missing & overlap guardrails, Headless Clients,
//! BattlEye RCon quick bar, port conflict detection, graceful stop, SteamCMD updates, and RPT tailing.

use std::path::PathBuf;

use eframe::egui::{self, Align, Rect, Sense, Ui, pos2, vec2};

use super::{
    App, Event, Screen,
    contents::frame,
    dialogs::{Action, Dialog},
    flow::Overlay,
    kit::{self, Font, rect},
    scope,
    screens::{
        TABS, detail_header, detail_tabs, empty, list_area, more_menu, pane_foot, pane_with_actions,
    },
};
use crate::{
    arma_server::{self, LaunchPlan, ServerStatus},
    config::ServerProfile,
};

#[derive(Default)]
pub(super) struct ServerForm {
    loaded_index: Option<usize>,
    name: String,
    executable: String,
    port: String,
    profile_name: String,
    profiles_dir: String,
    config_file: String,
    basic_cfg: String,
    repository: String,
    event: String,
    limit_fps: String,
    extra_args: String,
    headless_clients: String,
    hc_password: String,
    rcon_port: String,
    rcon_password: String,
    add_regular: String,
    add_server: String,
}

impl ServerForm {
    pub(super) fn reset(&mut self) {
        self.loaded_index = None;
    }

    fn sync(&mut self, index: usize, profile: &ServerProfile) {
        if self.loaded_index == Some(index) {
            return;
        }
        self.loaded_index = Some(index);
        self.name = profile.name.clone();
        self.executable = profile.executable.display().to_string();
        self.port = profile.port.to_string();
        self.profile_name = profile.profile_name.clone();
        self.profiles_dir = profile.profiles_dir.display().to_string();
        self.config_file = profile.config_file.display().to_string();
        self.basic_cfg = profile.basic_cfg.display().to_string();
        self.repository = profile.repository.clone();
        self.event = profile.event.clone();
        self.limit_fps = if profile.limit_fps > 0 {
            profile.limit_fps.to_string()
        } else {
            String::new()
        };
        self.extra_args = profile.extra_args.clone();
        self.headless_clients = profile.headless_clients.to_string();
        self.hc_password = profile.hc_password.clone();
        self.rcon_port = if profile.rcon_port > 0 {
            profile.rcon_port.to_string()
        } else {
            String::new()
        };
        self.rcon_password = profile.rcon_password.clone();
    }
}

fn format_uptime(secs: u64) -> String {
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    if h > 0 {
        format!("{h}h {m:02}m")
    } else if m > 0 {
        format!("{m}m {s:02}s")
    } else {
        format!("{s}s")
    }
}

impl App {
    fn cached_plan(&self, index: usize, profile: &ServerProfile) -> LaunchPlan {
        self.scan
            .as_ref()
            .and_then(|s| s.launch_plans.get(index))
            .cloned()
            .unwrap_or_else(|| arma_server::build_launch_plan(&self.config, profile))
    }

    pub(super) fn servers_screen(&mut self, ui: &mut Ui) {
        let area = frame(ui);
        // Left pane: server profiles list (uses cached launch plans & port conflicts, zero disk I/O)
        let left = Rect::from_min_max(area.min, pos2(area.left() + 300.0, area.bottom()));
        pane_with_actions(ui, left, "Servers", "", 84.0);
        if kit::button("New")
            .icon("plus")
            .size(11.0)
            .enabled(!self.busy())
            .show(ui, rect(left.right() - 86.0, left.top() + 8.0, 70.0, 28.0))
            .on_hover_text("Set up another server")
            .clicked()
        {
            self.new_server();
        }
        let left_rows = list_area(left, 44.0);
        let mut pick = None;
        if self.config.servers.is_empty() {
            empty(ui, left_rows, "No servers yet", kit::SECONDARY);
        } else {
            kit::scroll(ui, left_rows, "server-list", |ui| {
                for (index, profile) in self.config.servers.iter().enumerate() {
                    let (row, response) = kit::row(ui, 62.0, Sense::click());
                    response.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &profile.name)
                    });
                    let on = index == self.selected_server;
                    kit::row_background(ui, row, on, on, response.hovered());
                    let st = self.server_mgr.status(&profile.name);
                    let (word, dot_color) = match st {
                        ServerStatus::Running { uptime_secs, .. } => {
                            (format!("Up {}", format_uptime(uptime_secs)), kit::ACCENT)
                        }
                        ServerStatus::Crashed { restarting, .. } => (
                            if restarting { "Restarting" } else { "Crashed" }.into(),
                            kit::DANGER,
                        ),
                        ServerStatus::Stopping => ("Stopping".into(), kit::SECONDARY),
                        ServerStatus::Stopped => ("Stopped".into(), kit::MUTED),
                    };
                    kit::dot(ui, pos2(row.left() + 22.0, row.center().y), 7.0, dot_color);
                    let font = if on { Font::Semi } else { Font::Medium };
                    kit::text(
                        ui,
                        rect(row.left() + 38.0, row.top() + 11.0, 160.0, 20.0),
                        &profile.name,
                        font.id(12.5),
                        kit::TEXT,
                        Align::Min,
                    );
                    let plan = self.cached_plan(index, profile);
                    let has_port_conflict = self
                        .scan
                        .as_ref()
                        .is_some_and(|s| s.port_conflicts.contains_key(&profile.name));
                    let (hc_up, hc_target) = self.server_mgr.hc_counts(&profile.name);
                    let hc_tag = if hc_target > 0 {
                        format!(" · HC {hc_up}/{hc_target}")
                    } else if profile.headless_clients > 0 {
                        format!(" · {} HC", profile.headless_clients)
                    } else {
                        String::new()
                    };
                    let sub = if let Some(live) = self.live_info.get(&profile.name) {
                        format!(
                            "{}/{} · {} · {}{hc_tag}",
                            live.players, live.max_players, live.map, live.mission
                        )
                    } else {
                        format!(
                            "Port {} · {}{hc_tag}",
                            profile.port,
                            kit::count(plan.regular_mods.len() + plan.server_mods.len(), "mod")
                        )
                    };
                    kit::text(
                        ui,
                        rect(row.left() + 38.0, row.top() + 31.0, 166.0, 18.0),
                        &sub,
                        Font::Regular.id(11.0),
                        if plan.has_issues() || has_port_conflict {
                            kit::DANGER
                        } else {
                            kit::MUTED
                        },
                        Align::Min,
                    );
                    kit::text(
                        ui,
                        kit::inset_right(row, 14.0, 90.0, 62.0),
                        &word,
                        Font::Semi.id(11.0),
                        dot_color,
                        Align::Max,
                    );
                    if response.clicked() {
                        pick = Some(index);
                    }
                }
            });
        }
        if let Some(index) = pick {
            self.flush_server_form();
            if self.keep_game() {
                self.select_profile(index);
            }
        }
        pane_foot(
            ui,
            left,
            &format!("{} running", self.server_mgr.running_count()),
            "",
        );

        // Right pane
        let right = Rect::from_min_max(pos2(left.right() + 16.0, area.top()), area.max);
        let Some(profile) = self.config.servers.get(self.selected_server).cloned() else {
            kit::fill(ui, right, kit::SURFACE);
            empty(ui, right, "Click New to set up a server", kit::SECONDARY);
            return;
        };
        self.server_form.sync(self.selected_server, &profile);
        let plan = self.cached_plan(self.selected_server, &profile);

        self.server_header(ui, right, &profile);
        let inner = Rect::from_min_max(right.min + vec2(0.0, TABS), right.max);
        match self.server_tab {
            0 => self.profile_status(ui, inner, &profile, &plan),
            1 | 3 => self.gameplay_tab(ui, inner, &profile, &plan),
            2 => self.server_mods_tab(ui, inner, &profile, &plan),
            4 => self.server_rpt_tab(ui, inner, &profile),
            _ => self.server_profile_tab(ui, inner, &profile, &plan),
        }
    }

    /// Name, state, the menu for rare actions, and the tabs.
    fn server_header(&mut self, ui: &mut Ui, area: Rect, profile: &ServerProfile) {
        let status = self.server_mgr.status(&profile.name);
        let color = if matches!(status, ServerStatus::Crashed { .. }) {
            kit::DANGER
        } else {
            kit::SECONDARY
        };
        let summary = self.summary_status(profile);
        detail_header(ui, area, &profile.name, (&summary, color), 54.0);
        let stopped = matches!(
            status,
            ServerStatus::Stopped
                | ServerStatus::Crashed {
                    restarting: false,
                    ..
                }
        );
        let keys = match self.key_count() {
            0 => "Up to date".into(),
            count => format!("{count} to install"),
        };
        let more = more_menu(
            ui,
            area,
            &[
                ("Server keys", &keys, true),
                (
                    "Check again",
                    "Files, mods and ports. Start does this too",
                    stopped,
                ),
                (
                    "Update Arma 3 server",
                    "Download and validate with SteamCMD",
                    !self.busy(),
                ),
                ("Copy launch command", "", true),
                ("Remove server", "Files on disk stay", stopped),
            ],
        );
        match more {
            Some(0) => self.screen = Screen::Keys,
            Some(1) => {
                self.flush_server_form();
                if let Some(profile) = self.config.servers.get(self.selected_server).cloned() {
                    self.server_tab = 0;
                    self.check_profile(&profile);
                }
            }
            Some(2) => self.start_steamcmd_server(),
            Some(3) => {
                let plan = self.cached_plan(self.selected_server, profile);
                ui.ctx().copy_text(plan.command_preview());
                self.notify(Ok("Launch command copied".into()));
            }
            Some(4) => {
                self.dialog = Some(Dialog::Confirm(Action::RemoveServer(profile.name.clone())));
            }
            _ => {}
        }
        let tabs = [
            ("Status", 76.0),
            ("Configuration", 112.0),
            ("Loadout", 80.0),
            ("Missions", 84.0),
            ("Console", 80.0),
            ("Advanced", 90.0),
        ];
        if let Some(tab) = detail_tabs(ui, area, &tabs, self.server_tab) {
            self.flush_server_form();
            self.server_tab = tab;
        }
    }

    /// The dock on the Servers screen: what stands in the way, and Start or Stop.
    pub(super) fn server_bar(&mut self, ui: &mut Ui, y: f32, width: f32) {
        let hint = |text: &str| {
            kit::text(
                ui,
                rect(20.0, y, width - 300.0, 34.0),
                text,
                Font::Medium.id(12.0),
                kit::SECONDARY,
                Align::Min,
            );
        };
        let Some(profile) = self.config.servers.get(self.selected_server).cloned() else {
            hint("Set up a server first.");
            return;
        };
        let status = self.server_mgr.status(&profile.name);
        let players = self
            .live_info
            .get(&profile.name)
            .map_or(0, |info| info.players);
        let main = rect(width - 176.0, y, 156.0, 34.0);
        if matches!(status, ServerStatus::Running { .. }) {
            // Stop stays in reach while something else runs.
            let working = self
                .job
                .as_ref()
                .filter(|job| job.running())
                .map(|job| job.title());
            hint(&working.unwrap_or_else(|| {
                if self.unsaved_game() {
                    "The configuration has changes. Restart saves and uses them.".into()
                } else {
                    "Changes apply after a restart.".into()
                }
            }));
            let restart = kit::button("Restart")
                .icon("refresh")
                .show(ui, rect(width - 288.0, y, 104.0, 34.0))
                .clicked();
            let stop = kit::button("Stop").danger().show(ui, main).clicked();
            if restart {
                self.flush_server_form();
            }
            if stop || restart && self.keep_game() {
                // A changed profile name moved along with the form.
                let name = self
                    .config
                    .servers
                    .get(self.selected_server)
                    .map_or(profile.name, |profile| profile.name.clone());
                if players == 0 {
                    self.stop_server(&name, restart);
                } else if restart {
                    self.dialog = Some(Dialog::Confirm(Action::RestartServer(name, players)));
                } else {
                    self.dialog = Some(Dialog::Confirm(Action::StopServer(name, players)));
                }
            }
            return;
        }
        let stopping = status == ServerStatus::Stopping;
        let blocked = self
            .scan
            .as_ref()
            .and_then(|scan| scan.readiness.get(self.selected_server))
            .and_then(|ready| ready.blockers.first().cloned());
        hint(&if self.unsaved_game() {
            "The configuration has changes. Start saves and uses them.".into()
        } else {
            blocked.unwrap_or_else(|| "Files, mods and ports are checked before the start.".into())
        });
        if kit::button(if stopping {
            "Stopping…"
        } else {
            "Start Server"
        })
        .icon("play")
        .primary()
        .enabled(!stopping)
        .show(ui, main)
        .clicked()
        {
            self.flush_server_form();
            if self.keep_game() {
                self.launch_selected();
            }
        }
    }

    pub(super) fn flush_server_form(&mut self) {
        let Some(index) = self.server_form.loaded_index else {
            return;
        };
        if index >= self.config.servers.len() {
            return;
        }
        let name = self.server_form.name.trim().to_owned();
        if name.is_empty() {
            return;
        }
        let Ok(port) = self.server_form.port.trim().parse::<u16>() else {
            self.notify(Err("Enter a numeric game port".into()));
            return;
        };
        let limit_fps = self
            .server_form
            .limit_fps
            .trim()
            .parse::<u32>()
            .unwrap_or(0);
        let headless_clients = self
            .server_form
            .headless_clients
            .trim()
            .parse::<u8>()
            .unwrap_or(0)
            .min(6);
        let rcon_port = self
            .server_form
            .rcon_port
            .trim()
            .parse::<u16>()
            .unwrap_or(0);
        let executable = PathBuf::from(self.server_form.executable.trim());
        let profile_name = self.server_form.profile_name.trim().to_owned();
        let profiles_dir = PathBuf::from(self.server_form.profiles_dir.trim());
        let config_file = PathBuf::from(self.server_form.config_file.trim());
        let basic_cfg = PathBuf::from(self.server_form.basic_cfg.trim());
        let repository = self.server_form.repository.trim().to_owned();
        let event = self.server_form.event.trim().to_owned();
        let extra_args = self.server_form.extra_args.trim().to_owned();
        let hc_password = self.server_form.hc_password.trim().to_owned();
        let rcon_password = self.server_form.rcon_password.trim().to_owned();

        let cur = &self.config.servers[index];
        let old_name = cur.name.clone();
        let changed = cur.name != name
            || cur.executable != executable
            || cur.port != port
            || cur.profile_name != profile_name
            || cur.profiles_dir != profiles_dir
            || cur.config_file != config_file
            || cur.basic_cfg != basic_cfg
            || cur.repository != repository
            || cur.event != event
            || cur.limit_fps != limit_fps
            || cur.extra_args != extra_args
            || cur.headless_clients != headless_clients
            || cur.hc_password != hc_password
            || cur.rcon_port != rcon_port
            || cur.rcon_password != rcon_password;
        if changed {
            let new_name = name.clone();
            if self.edit_scoped(scope::SERVERS, |config| {
                let p = &mut config.servers[index];
                p.name = name;
                p.executable = executable;
                p.port = port;
                p.profile_name = profile_name;
                p.profiles_dir = profiles_dir;
                p.config_file = config_file;
                p.basic_cfg = basic_cfg;
                p.repository = repository;
                p.event = event;
                p.limit_fps = limit_fps;
                p.extra_args = extra_args;
                p.headless_clients = headless_clients;
                p.hc_password = hc_password;
                p.rcon_port = rcon_port;
                p.rcon_password = rcon_password;
            }) && old_name != new_name
            {
                self.server_mgr.rename(&old_name, &new_name);
                if let Some(info) = self.live_info.remove(&old_name) {
                    self.live_info.insert(new_name, info);
                }
            }
        }
    }

    fn server_profile_tab(
        &mut self,
        ui: &mut Ui,
        area: Rect,
        profile: &ServerProfile,
        plan: &LaunchPlan,
    ) {
        let preview = plan.command_preview();
        let conflicts = self
            .scan
            .as_ref()
            .and_then(|s| s.port_conflicts.get(&profile.name))
            .cloned()
            .unwrap_or_default();
        let mut save = false;
        let mut toggle_flag: Option<usize> = None;
        let mut browse_field: Option<(usize, &'static str, bool)> = None;

        kit::scroll(ui, list_area(area, 0.0), "server-profile", |ui| {
            let content = ui.available_rect_before_wrap();
            let x = content.left() + 20.0;
            let w = content.width() - 40.0;
            let mut y = content.top() + 12.0;

            if let Some(job) = &self.steam_job
                && (job.running || !job.log.is_empty())
            {
                let h = if job.running { 56.0 } else { 32.0 };
                let box_r = rect(x, y, w, h);
                kit::fill(ui, box_r, kit::CANVAS);
                let last = job.log.last().map(String::as_str).unwrap_or(&job.label);
                kit::text(
                    ui,
                    rect(x + 10.0, y + 6.0, w - 20.0, 20.0),
                    last,
                    Font::Mono.id(10.5),
                    if job.running {
                        kit::ACCENT
                    } else {
                        kit::SECONDARY
                    },
                    Align::Min,
                );
                if job.running {
                    kit::progress(
                        ui,
                        rect(x + 10.0, y + 34.0, w - 20.0, 6.0),
                        (job.total > 0).then(|| job.fraction()),
                    );
                }
                y += h + 10.0;
            }

            if plan.has_issues() || !conflicts.is_empty() {
                let mut parts = Vec::new();
                if !conflicts.is_empty() {
                    parts.push(format!(
                        "Port range {}..={} overlaps: {}",
                        profile.port,
                        profile.port.saturating_add(arma_server::ARMA_PORT_SPAN - 1),
                        conflicts.join(", ")
                    ));
                }
                if !plan.overlaps.is_empty() {
                    parts.push(format!(
                        "Overlap in -mod & -serverMod: {}",
                        plan.overlaps.join(", ")
                    ));
                }
                if !plan.missing_regular.is_empty() {
                    parts.push(format!("Missing -mod: {}", plan.missing_regular.join(", ")));
                }
                if !plan.missing_server.is_empty() {
                    parts.push(format!(
                        "Missing -serverMod: {}",
                        plan.missing_server.join(", ")
                    ));
                }
                let warning = ui.painter().layout(
                    parts.join("  ·  "),
                    Font::Medium.id(11.0),
                    kit::DANGER,
                    w - 24.0,
                );
                let warn_r = rect(x, y, w, warning.size().y + 20.0);
                kit::fill(ui, warn_r, kit::CANVAS);
                ui.painter()
                    .galley(warn_r.min + vec2(12.0, 10.0), warning, kit::DANGER);
                y = warn_r.bottom() + 8.0;
            }

            // Row 1: Name, Port, Profile (-name), Limit FPS
            let col4 = (w - 36.0) / 4.0;
            for (idx, (lbl, hint)) in [
                ("Profile name", "Main"),
                ("Port (uses +0..+5)", "2302"),
                ("Arma -name", "server"),
                ("Limit FPS (0=off)", "50"),
            ]
            .into_iter()
            .enumerate()
            {
                let cx = x + idx as f32 * (col4 + 12.0);
                kit::text(
                    ui,
                    rect(cx, y, col4, 18.0),
                    lbl,
                    Font::Medium.id(11.0),
                    kit::SECONDARY,
                    Align::Min,
                );
                let val = match idx {
                    0 => &mut self.server_form.name,
                    1 => &mut self.server_form.port,
                    2 => &mut self.server_form.profile_name,
                    _ => &mut self.server_form.limit_fps,
                };
                save |= kit::input(ui, rect(cx, y + 20.0, col4, 30.0), lbl, val, hint, idx != 0)
                    .lost_focus();
            }
            y += 60.0;

            // Row 2: server.cfg (-config) + Browse | basic.cfg (-cfg) + Browse
            let half = (w - 16.0) / 2.0;
            kit::text(
                ui,
                rect(x, y, half, 18.0),
                "server.cfg (-config)",
                Font::Medium.id(11.0),
                kit::SECONDARY,
                Align::Min,
            );
            save |= kit::input(
                ui,
                rect(x, y + 20.0, half - 68.0, 30.0),
                "server.cfg",
                &mut self.server_form.config_file,
                "server.cfg",
                true,
            )
            .lost_focus();
            if kit::button("Browse")
                .salt("br-cfg")
                .size(10.5)
                .show(ui, rect(x + half - 62.0, y + 20.0, 62.0, 30.0))
                .clicked()
            {
                browse_field = Some((0, "Choose server.cfg", false));
            }
            kit::text(
                ui,
                rect(x + half + 16.0, y, half, 18.0),
                "basic.cfg (-cfg)",
                Font::Medium.id(11.0),
                kit::SECONDARY,
                Align::Min,
            );
            save |= kit::input(
                ui,
                rect(x + half + 16.0, y + 20.0, half - 68.0, 30.0),
                "basic.cfg",
                &mut self.server_form.basic_cfg,
                "basic.cfg",
                true,
            )
            .lost_focus();
            if kit::button("Browse")
                .salt("br-basic")
                .size(10.5)
                .show(ui, rect(x + w - 62.0, y + 20.0, 62.0, 30.0))
                .clicked()
            {
                browse_field = Some((1, "Choose basic.cfg", false));
            }
            y += 60.0;

            // Row 3: Profiles dir (-profiles) + Browse | Executable override + Browse
            kit::text(
                ui,
                rect(x, y, half, 18.0),
                "Profiles folder (-profiles, also RPT log folder)",
                Font::Medium.id(11.0),
                kit::SECONDARY,
                Align::Min,
            );
            save |= kit::input(
                ui,
                rect(x, y + 20.0, half - 68.0, 30.0),
                "profiles dir",
                &mut self.server_form.profiles_dir,
                "profiles folder",
                true,
            )
            .lost_focus();
            if kit::button("Browse")
                .salt("br-prof")
                .size(10.5)
                .show(ui, rect(x + half - 62.0, y + 20.0, 62.0, 30.0))
                .clicked()
            {
                browse_field = Some((2, "Choose Profiles Folder", true));
            }
            kit::text(
                ui,
                rect(x + half + 16.0, y, half, 18.0),
                "Executable override (blank = Settings)",
                Font::Medium.id(11.0),
                kit::SECONDARY,
                Align::Min,
            );
            save |= kit::input(
                ui,
                rect(x + half + 16.0, y + 20.0, half - 68.0, 30.0),
                "Server exe override",
                &mut self.server_form.executable,
                "Uses Settings Arma 3 Server path",
                true,
            )
            .lost_focus();
            if kit::button("Browse")
                .salt("br-exe")
                .size(10.5)
                .show(ui, rect(x + w - 62.0, y + 20.0, 62.0, 30.0))
                .clicked()
            {
                browse_field = Some((3, "Choose Arma 3 Server Executable", false));
            }
            y += 60.0;

            // Row 4: Headless Clients (0..6), HC Password, RCon Port, RCon Password
            for (idx, (lbl, hint)) in [
                ("Headless Clients (0-6)", "0"),
                ("HC Server Password", "Optional"),
                ("RCon Port (blank=+4)", "2306"),
                ("BattlEye RCon Password", "Optional"),
            ]
            .into_iter()
            .enumerate()
            {
                let cx = x + idx as f32 * (col4 + 12.0);
                kit::text(
                    ui,
                    rect(cx, y, col4, 18.0),
                    lbl,
                    Font::Medium.id(11.0),
                    kit::SECONDARY,
                    Align::Min,
                );
                let val = match idx {
                    0 => &mut self.server_form.headless_clients,
                    1 => &mut self.server_form.hc_password,
                    2 => &mut self.server_form.rcon_port,
                    _ => &mut self.server_form.rcon_password,
                };
                let field = rect(cx, y + 20.0, col4, 30.0);
                save |= if idx % 2 == 1 {
                    kit::secret(ui, field, lbl, val)
                } else {
                    kit::input(ui, field, lbl, val, hint, true)
                }
                .lost_focus();
            }
            y += 60.0;

            // Row 5: Extra CLI parameters + Save
            kit::text(
                ui,
                rect(x, y, w, 18.0),
                "Extra CLI parameters",
                Font::Medium.id(11.0),
                kit::SECONDARY,
                Align::Min,
            );
            save |= kit::input(
                ui,
                rect(x, y + 20.0, w, 30.0),
                "Extra args",
                &mut self.server_form.extra_args,
                "-netlog",
                true,
            )
            .lost_focus();
            y += 60.0;

            // Row 6: Flags
            let flags = [
                ("Auto-init", profile.auto_init),
                ("Hyper-threading", profile.enable_ht),
                ("Large memory pages", profile.huge_pages),
                ("File patching", profile.file_patching),
                ("Load mission to RAM", profile.load_mission_to_memory),
                ("Auto-restart on crash", profile.auto_restart),
            ];
            let mut fx = x;
            let mut fy = y;
            for (idx, (label, on)) in flags.into_iter().enumerate() {
                let item_w = 26.0
                    + ui.fonts(|f| {
                        f.layout_no_wrap(label.into(), Font::Medium.id(11.0), kit::TEXT)
                            .size()
                            .x
                            .ceil()
                    });
                if fx + item_w > x + w {
                    fx = x;
                    fy += 26.0;
                }
                if kit::checkbox(
                    ui,
                    rect(fx, fy + 2.0, 15.0, 15.0),
                    ("srvflag", idx),
                    label,
                    on,
                    true,
                ) {
                    toggle_flag = Some(idx);
                }
                kit::text(
                    ui,
                    rect(fx + 22.0, fy, item_w - 22.0, 20.0),
                    label,
                    Font::Medium.id(11.0),
                    kit::TEXT,
                    Align::Min,
                );
                fx += item_w + 10.0;
            }
            y = fy + 34.0;

            // Row 8: Resolved launch command
            kit::text(
                ui,
                rect(x, y, w - 120.0, 18.0),
                "Launch command",
                Font::Medium.id(11.0),
                kit::SECONDARY,
                Align::Min,
            );
            let command =
                ui.painter()
                    .layout(preview, Font::Mono.id(11.0), kit::SECONDARY, w - 24.0);
            let cmd_box = rect(x, y + 26.0, w, command.size().y.max(20.0) + 20.0);
            kit::fill(ui, cmd_box, kit::CANVAS);
            ui.painter()
                .galley(cmd_box.min + vec2(12.0, 10.0), command, kit::SECONDARY);
            ui.expand_to_include_y(cmd_box.bottom() + 12.0);
        });

        pane_foot(
            ui,
            area,
            &format!(
                "{} regular (-mod) · {} server-only (-serverMod) · {} HC(s)",
                plan.regular_mods.len(),
                plan.server_mods.len(),
                profile.headless_clients
            ),
            "Saved automatically",
        );

        if save {
            self.flush_server_form();
        }
        if let Some((field_idx, title, is_dir)) = browse_field {
            let srv_idx = self.selected_server;
            self.spawn(move |send| {
                let dialog = rfd::FileDialog::new().set_title(title);
                if let Some(path) = if is_dir {
                    dialog.pick_folder()
                } else {
                    dialog.pick_file()
                } {
                    send(Event::PickedServerField(srv_idx, field_idx, path));
                }
            });
        }
        if let Some(flag_idx) = toggle_flag {
            let idx = self.selected_server;
            self.edit_scoped(scope::SERVERS, |config| {
                if let Some(p) = config.servers.get_mut(idx) {
                    match flag_idx {
                        0 => p.auto_init = !p.auto_init,
                        1 => p.enable_ht = !p.enable_ht,
                        2 => p.huge_pages = !p.huge_pages,
                        3 => p.file_patching = !p.file_patching,
                        4 => p.load_mission_to_memory = !p.load_mission_to_memory,
                        5 => p.auto_restart = !p.auto_restart,
                        _ => {}
                    }
                }
            });
        }
    }

    fn server_mods_tab(
        &mut self,
        ui: &mut Ui,
        area: Rect,
        profile: &ServerProfile,
        plan: &LaunchPlan,
    ) {
        let x = area.left() + 16.0;
        let w = area.width() - 32.0;
        let top_y = area.top() + 10.0;

        // Top strip: Linked Repository + Picker | Linked Event + Picker | Include Default-ON Optionals
        let mut save_link = false;
        let mut toggle_def_opt = false;

        let avail_repos: Vec<String> = self
            .scan
            .as_ref()
            .and_then(|s| s.repositories.as_ref().ok())
            .map(|list| (**list).clone())
            .unwrap_or_default();
        let avail_events: Vec<String> = if !profile.repository.is_empty() {
            self.config
                .repo_config(&profile.repository)
                .events
                .into_iter()
                .map(|e| e.name)
                .collect()
        } else {
            Vec::new()
        };

        let col = (w - 230.0) / 2.0;
        kit::text(
            ui,
            rect(x, top_y, col, 16.0),
            "Repository",
            Font::Medium.id(10.5),
            kit::SECONDARY,
            Align::Min,
        );
        let repo_input_w = if avail_repos.is_empty() {
            col
        } else {
            col - 58.0
        };
        save_link |= kit::input(
            ui,
            rect(x, top_y + 18.0, repo_input_w, 28.0),
            "Repo for mods",
            &mut self.server_form.repository,
            "Main",
            false,
        )
        .lost_focus();
        let picked_repo = if avail_repos.is_empty() {
            None
        } else {
            kit::picker(
                ui,
                rect(x + repo_input_w + 4.0, top_y + 18.0, 54.0, 28.0),
                "Choose repository",
                avail_repos.iter().map(String::as_str),
            )
        };

        let ev_x = x + col + 10.0;
        kit::text(
            ui,
            rect(ev_x, top_y, col, 16.0),
            "Event and addon groups",
            Font::Medium.id(10.5),
            kit::SECONDARY,
            Align::Min,
        );
        let ev_input_w = if avail_events.is_empty() {
            col
        } else {
            col - 58.0
        };
        save_link |= kit::input(
            ui,
            rect(ev_x, top_y + 18.0, ev_input_w, 28.0),
            "Event for mods",
            &mut self.server_form.event,
            "Saturday Op",
            false,
        )
        .lost_focus();
        let picked_event = if avail_events.is_empty() {
            None
        } else {
            kit::picker(
                ui,
                rect(ev_x + ev_input_w + 4.0, top_y + 18.0, 54.0, 28.0),
                "Choose event",
                avail_events.iter().map(String::as_str),
            )
        };

        let opt_x = x + (col + 10.0) * 2.0 + 4.0;
        if kit::checkbox(
            ui,
            rect(opt_x, top_y + 24.0, 15.0, 15.0),
            "inc-def-opt",
            "Include default-on optionals",
            profile.include_default_optionals,
            true,
        ) {
            toggle_def_opt = true;
        }
        kit::text(
            ui,
            rect(opt_x + 22.0, top_y + 18.0, 190.0, 28.0),
            "Include default-on optionals",
            Font::Medium.id(11.0),
            kit::TEXT,
            Align::Min,
        );

        // Two side-by-side columns: Left = Shared (-mod=), Right = Server-Only (-serverMod=)
        let col_top = top_y + 56.0;
        let col_bottom = area.bottom() - 40.0;
        let col_w = (w - 16.0) / 2.0;
        let left_col = Rect::from_min_max(pos2(x, col_top), pos2(x + col_w, col_bottom));
        let right_col =
            Rect::from_min_max(pos2(x + col_w + 16.0, col_top), pos2(x + w, col_bottom));
        kit::fill(ui, left_col, kit::CANVAS);
        kit::fill(ui, right_col, kit::CANVAS);

        // Column headers
        kit::heading(
            ui,
            rect(
                left_col.left() + 12.0,
                left_col.top() + 8.0,
                col_w - 24.0,
                22.0,
            ),
            &format!("CLIENT + SERVER  (-mod=)  ·  {}", plan.regular_mods.len()),
        );
        kit::heading(
            ui,
            rect(
                right_col.left() + 12.0,
                right_col.top() + 8.0,
                col_w - 24.0,
                22.0,
            ),
            &format!("SERVER-ONLY  (-serverMod=)  ·  {}", plan.server_mods.len()),
        );

        // Discover candidates for Left (-mod=) and Right (-serverMod=) using cached scan & plan
        let repo_mods: Vec<String> = self
            .scan
            .as_ref()
            .and_then(|s| s.repo_info.get(&profile.repository))
            .map(|i| i.mods.clone())
            .unwrap_or_default();
        let mut regular_extra_candidates: Vec<String> = repo_mods;
        for extra in &profile.extra_mods {
            if !regular_extra_candidates
                .iter()
                .any(|m| m.eq_ignore_ascii_case(extra))
            {
                regular_extra_candidates.push(extra.clone());
            }
        }
        let event_mods: Vec<String> = plan
            .regular_entries
            .iter()
            .filter(|e| e.from_event)
            .map(|e| e.label.clone())
            .collect();

        let mut server_candidates: Vec<String> = self
            .scan
            .as_ref()
            .map(|s| (*s.server_mods).clone())
            .unwrap_or_default();
        for sm in &profile.server_mods {
            if !server_candidates.iter().any(|m| m.eq_ignore_ascii_case(sm)) {
                server_candidates.push(sm.clone());
            }
        }

        let mut toggle_extra_regular: Option<String> = None;
        let mut toggle_server_mod: Option<String> = None;
        let mut add_extra_regular = false;
        let mut add_server_mod = false;
        let mut browse_server_mod = false;

        // Left scrollable list (-mod=) — zero per-frame disk I/O (uses cached `plan.missing_regular`)
        let left_list = Rect::from_min_max(
            pos2(left_col.left(), left_col.top() + 34.0),
            pos2(left_col.right(), left_col.bottom() - 40.0),
        );
        kit::scroll(ui, left_list, "srv-regular-mods", |ui| {
            for entry in plan.regular_entries.iter().filter(|e| e.from_event) {
                let (row, response) = kit::row(ui, 30.0, Sense::hover());
                kit::row_background(ui, row, false, false, response.hovered());
                kit::dot(
                    ui,
                    pos2(row.left() + 14.0, row.center().y),
                    6.0,
                    if entry.exists {
                        kit::ACCENT
                    } else {
                        kit::DANGER
                    },
                );
                kit::text(
                    ui,
                    kit::inset(row, 26.0, row.width() - 142.0, 30.0),
                    &entry.label,
                    Font::Medium.id(11.5),
                    if entry.exists { kit::TEXT } else { kit::DANGER },
                    Align::Min,
                );
                kit::text(
                    ui,
                    kit::inset_right(row, 10.0, 96.0, 30.0),
                    if entry.exists { "Event" } else { "Missing" },
                    Font::Semi.id(10.0),
                    if entry.exists {
                        kit::ACCENT
                    } else {
                        kit::DANGER
                    },
                    Align::Max,
                );
                response.on_hover_text(entry.path.display().to_string());
            }
            for (idx, name) in regular_extra_candidates.iter().enumerate() {
                if event_mods.iter().any(|e| e.eq_ignore_ascii_case(name)) {
                    continue;
                }
                let on = profile
                    .extra_mods
                    .iter()
                    .any(|m| m.eq_ignore_ascii_case(name));
                let missing = on
                    && plan
                        .missing_regular
                        .iter()
                        .any(|m| m.eq_ignore_ascii_case(name));
                let (row, response) = kit::row(ui, 30.0, Sense::click());
                kit::row_background(ui, row, false, false, response.hovered());
                let flipped = kit::checkbox(
                    ui,
                    kit::inset(row, 10.0, 14.0, 14.0),
                    ("regmod", idx),
                    name,
                    on,
                    true,
                );
                kit::text(
                    ui,
                    kit::inset(row, 32.0, row.width() - 116.0, 30.0),
                    name,
                    Font::Medium.id(11.5),
                    if missing {
                        kit::DANGER
                    } else if on {
                        kit::TEXT
                    } else {
                        kit::MUTED
                    },
                    Align::Min,
                );
                if missing {
                    kit::text(
                        ui,
                        kit::inset_right(row, 10.0, 66.0, 30.0),
                        "Missing",
                        Font::Semi.id(10.0),
                        kit::DANGER,
                        Align::Max,
                    );
                }
                if flipped || response.clicked() {
                    toggle_extra_regular = Some(name.clone());
                }
            }
        });
        let left_bar_y = left_col.bottom() - 34.0;
        kit::input(
            ui,
            rect(left_col.left() + 8.0, left_bar_y, col_w - 78.0, 26.0),
            "Add -mod",
            &mut self.server_form.add_regular,
            "Add @mod or path to -mod=",
            true,
        );
        if kit::button("Add")
            .salt("add-reg")
            .size(10.5)
            .enabled(!self.server_form.add_regular.trim().is_empty())
            .show(ui, rect(left_col.right() - 64.0, left_bar_y, 56.0, 26.0))
            .clicked()
        {
            add_extra_regular = true;
        }

        // Right scrollable list (-serverMod=) — zero per-frame disk I/O
        let right_list = Rect::from_min_max(
            pos2(right_col.left(), right_col.top() + 34.0),
            pos2(right_col.right(), right_col.bottom() - 40.0),
        );
        if server_candidates.is_empty() {
            empty(
                ui,
                right_list,
                "Choose a server-only mods folder in Settings or use Browse below.",
                kit::MUTED,
            );
        } else {
            kit::scroll(ui, right_list, "srv-only-mods", |ui| {
                for (idx, name) in server_candidates.iter().enumerate() {
                    let on = profile
                        .server_mods
                        .iter()
                        .any(|m| m.eq_ignore_ascii_case(name));
                    let missing = on
                        && plan
                            .missing_server
                            .iter()
                            .any(|m| m.eq_ignore_ascii_case(name));
                    let overlap = on && plan.overlaps.iter().any(|o| o.eq_ignore_ascii_case(name));
                    let (row, response) = kit::row(ui, 30.0, Sense::click());
                    kit::row_background(ui, row, overlap, overlap, response.hovered());
                    let flipped = kit::checkbox(
                        ui,
                        kit::inset(row, 10.0, 14.0, 14.0),
                        ("srvmod", idx),
                        name,
                        on,
                        true,
                    );
                    kit::text(
                        ui,
                        kit::inset(row, 32.0, row.width() - 122.0, 30.0),
                        name,
                        Font::Medium.id(11.5),
                        if overlap || missing {
                            kit::DANGER
                        } else if on {
                            kit::TEXT
                        } else {
                            kit::MUTED
                        },
                        Align::Min,
                    );
                    let (badge, bcolor) = if overlap {
                        ("In -mod=!", kit::DANGER)
                    } else if missing {
                        ("Missing", kit::DANGER)
                    } else if on {
                        ("Server-Only", kit::ACCENT)
                    } else {
                        ("", kit::MUTED)
                    };
                    if !badge.is_empty() {
                        kit::text(
                            ui,
                            kit::inset_right(row, 10.0, 80.0, 30.0),
                            badge,
                            Font::Semi.id(10.0),
                            bcolor,
                            Align::Max,
                        );
                    }
                    if flipped || response.clicked() {
                        toggle_server_mod = Some(name.clone());
                    }
                }
            });
        }
        let right_bar_y = right_col.bottom() - 34.0;
        kit::input(
            ui,
            rect(right_col.left() + 8.0, right_bar_y, col_w - 144.0, 26.0),
            "Add -serverMod",
            &mut self.server_form.add_server,
            "@server_mod or path",
            true,
        );
        if kit::button("Add")
            .salt("add-srv")
            .size(10.5)
            .enabled(!self.server_form.add_server.trim().is_empty())
            .show(ui, rect(right_col.right() - 130.0, right_bar_y, 52.0, 26.0))
            .clicked()
        {
            add_server_mod = true;
        }
        if kit::button("Browse")
            .salt("browse-srv")
            .size(10.5)
            .show(ui, rect(right_col.right() - 72.0, right_bar_y, 64.0, 26.0))
            .clicked()
        {
            browse_server_mod = true;
        }

        let issues = plan.missing_regular.len() + plan.missing_server.len() + plan.overlaps.len();
        let foot = area.bottom() - 34.0;
        if kit::button("Add from modset")
            .size(11.0)
            .enabled(!self.config.modsets.is_empty())
            .show(ui, rect(x, foot, 130.0, 28.0))
            .on_hover_text("Add every folder of a modset to this server")
            .clicked()
        {
            self.flow.overlay = Some(Overlay::Add(String::new(), String::new()));
        }
        let (text, color) = if issues > 0 {
            (
                format!("{} to fix before the start", kit::count(issues, "problem")),
                kit::DANGER,
            )
        } else {
            (
                "Server-only mods never go to players".into(),
                kit::SECONDARY,
            )
        };
        kit::text(
            ui,
            rect(x + 146.0, foot, w - 146.0, 28.0),
            &text,
            Font::Medium.id(11.0),
            color,
            Align::Max,
        );

        let idx = self.selected_server;
        if let Some(repo_name) = picked_repo {
            self.server_form.repository = repo_name.clone();
            let def_ev = self.config.repo_config(&repo_name).default_event;
            self.server_form.event = def_ev.clone();
            self.edit_scoped(scope::SERVERS, |config| {
                if let Some(p) = config.servers.get_mut(idx) {
                    p.repository = repo_name;
                    p.event = def_ev;
                }
            });
        } else if let Some(ev_name) = picked_event {
            self.server_form.event = ev_name.clone();
            self.edit_scoped(scope::SERVERS, |config| {
                if let Some(p) = config.servers.get_mut(idx) {
                    p.event = ev_name;
                }
            });
        } else if save_link {
            self.flush_server_form();
        }
        if toggle_def_opt {
            self.edit_scoped(scope::SERVERS, |config| {
                if let Some(p) = config.servers.get_mut(idx) {
                    p.include_default_optionals = !p.include_default_optionals;
                }
            });
        }
        if let Some(name) = toggle_extra_regular {
            self.edit_scoped(scope::SERVERS, |config| {
                if let Some(p) = config.servers.get_mut(idx) {
                    if let Some(pos) = p
                        .extra_mods
                        .iter()
                        .position(|m| m.eq_ignore_ascii_case(&name))
                    {
                        p.extra_mods.remove(pos);
                    } else {
                        p.extra_mods.push(name);
                    }
                }
            });
        }
        if let Some(name) = toggle_server_mod {
            self.edit_scoped(scope::SERVERS, |config| {
                if let Some(p) = config.servers.get_mut(idx) {
                    if let Some(pos) = p
                        .server_mods
                        .iter()
                        .position(|m| m.eq_ignore_ascii_case(&name))
                    {
                        p.server_mods.remove(pos);
                    } else {
                        p.server_mods.push(name);
                    }
                }
            });
        }
        if add_extra_regular {
            let entry = self.server_form.add_regular.trim().to_owned();
            if self.edit_scoped(scope::SERVERS, |config| {
                if let Some(p) = config.servers.get_mut(idx)
                    && !p.extra_mods.iter().any(|m| m.eq_ignore_ascii_case(&entry))
                {
                    p.extra_mods.push(entry);
                }
            }) {
                self.server_form.add_regular.clear();
            }
        }
        if add_server_mod {
            let entry = self.server_form.add_server.trim().to_owned();
            if self.edit_scoped(scope::SERVERS, |config| {
                if let Some(p) = config.servers.get_mut(idx)
                    && !p.server_mods.iter().any(|m| m.eq_ignore_ascii_case(&entry))
                {
                    p.server_mods.push(entry);
                }
            }) {
                self.server_form.add_server.clear();
            }
        }
        if browse_server_mod {
            self.spawn(move |send| {
                if let Some(path) = rfd::FileDialog::new()
                    .set_title("Choose Server-Only Mod Folder")
                    .pick_folder()
                {
                    send(Event::PickedServerMod(idx, path));
                }
            });
        }
    }

    fn server_rpt_tab(&mut self, ui: &mut Ui, area: Rect, profile: &ServerProfile) {
        let tailer = self.server_mgr.rpt_tailer(&profile.name);
        let file_label = tailer
            .and_then(|t| t.active_file.as_ref())
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "No .rpt file found yet".into());

        let mut rcon_cmd = None;
        let x = area.left() + 16.0;
        let w = area.width() - 32.0;
        let mut y = area.top() + 10.0;
        // Row 7: BattlEye RCon Quick Bar (shown when RCon password is set)
        if !profile.rcon_password.trim().is_empty() {
            let running = matches!(
                self.server_mgr.status(&profile.name),
                ServerStatus::Running { .. }
            );
            kit::text(
                ui,
                rect(x, y, w, 18.0),
                "BattlEye RCon quick commands (say -1, players, #shutdown)",
                Font::Medium.id(11.0),
                kit::SECONDARY,
                Align::Min,
            );
            kit::input(
                ui,
                rect(x, y + 20.0, w - 252.0, 28.0),
                "RCon command",
                &mut self.rcon_input,
                "Broadcast message or raw RCon command",
                false,
            );
            if kit::button("Say All")
                .size(10.5)
                .enabled(running && !self.rcon_input.trim().is_empty())
                .show(ui, rect(x + w - 244.0, y + 20.0, 68.0, 28.0))
                .clicked()
            {
                rcon_cmd = Some(format!("say -1 {}", self.rcon_input.trim()));
            }
            if kit::button("Players")
                .size(10.5)
                .enabled(running)
                .show(ui, rect(x + w - 170.0, y + 20.0, 74.0, 28.0))
                .clicked()
            {
                rcon_cmd = Some("players".into());
            }
            if kit::button("#shutdown")
                .size(10.5)
                .danger()
                .enabled(running)
                .show(ui, rect(x + w - 90.0, y + 20.0, 90.0, 28.0))
                .clicked()
            {
                rcon_cmd = Some("#shutdown".into());
            }
            y += 56.0;
            if let Some(reply) = &self.rcon_output {
                let output = ui.painter().layout(
                    reply.clone(),
                    Font::Mono.id(11.0),
                    kit::SECONDARY,
                    w - 20.0,
                );
                let out_r = rect(x, y, w, output.size().y.min(78.0) + 16.0);
                kit::fill(ui, out_r, kit::CANVAS);
                kit::scroll(ui, out_r.shrink2(vec2(10.0, 8.0)), "rcon_reply", |ui| {
                    let (r, _) = ui.allocate_exact_size(output.size(), egui::Sense::hover());
                    ui.painter().galley(r.min, output, kit::SECONDARY);
                });
                y = out_r.bottom() + 8.0;
            }
        }

        let log_rect = list_area(area, y - area.top()).shrink2(vec2(16.0, 4.0));
        kit::fill(ui, log_rect, kit::CANVAS);
        if let Some(tailer) = tailer
            && !tailer.lines.is_empty()
        {
            let mut child =
                ui.new_child(egui::UiBuilder::new().max_rect(log_rect.shrink2(vec2(12.0, 8.0))));
            child.set_clip_rect(log_rect);
            child.spacing_mut().item_spacing = egui::Vec2::ZERO;
            egui::ScrollArea::vertical()
                .id_salt("rpt-log")
                .auto_shrink([false, false])
                .stick_to_bottom(true)
                .show(&mut child, |ui| {
                    for line in &tailer.lines {
                        let (row, _) = kit::row(ui, 18.0, Sense::hover());
                        let color = if line.contains("Error") || line.contains("WARNING") {
                            kit::DANGER
                        } else {
                            kit::SECONDARY
                        };
                        kit::text(ui, row, line, Font::Mono.id(10.0), color, Align::Min);
                    }
                });
        } else {
            empty(
                ui,
                log_rect,
                "Start the server or set its Profiles folder to tail the latest .rpt log",
                kit::SECONDARY,
            );
        }
        if let Some(cmd) = rcon_cmd {
            if cmd.starts_with("say -1 ") {
                self.rcon_input.clear();
            }
            self.send_rcon(profile, cmd);
        }
        pane_foot(ui, area, "Last 400 lines, updated live", &file_label);
    }
}
