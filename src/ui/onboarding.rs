//! Guided setup. Changes to the draft stay local until the user finishes.
use super::{
    screens::{body, empty},
    *,
};
use crate::setup::{self, Gameplay};
use config::ServerProfile;

#[derive(Clone, Copy, PartialEq)]
enum Step {
    Welcome,
    Install,
    Basics,
    Mods,
    Review,
}

pub(super) struct Wizard {
    step: Step,
    fresh: bool,
    existing: bool,
    repo: bool,
    root: String,
    exe: String,
    steam: String,
    username: String,
    detected: (bool, bool),
    cfg: String,
    game: Gameplay,
    port: String,
    mode: usize,
    item: String,
    selected: Vec<String>,
    selected_repo: String,
    event: String,
    check: setup::Readiness,
    reviewed: Option<(ServerProfile, usize, usize)>,
    free: Option<u64>,
    error: String,
}
impl Wizard {
    pub fn welcome(folder: &Path, config: &Config) -> Self {
        Self {
            step: Step::Welcome,
            fresh: true,
            existing: false,
            repo: false,
            root: folder.join("workspace").display().to_string(),
            exe: config.paths.server_exe.display().to_string(),
            steam: config.paths.steamcmd.display().to_string(),
            username: config.options.steamcmd_user.clone(),
            detected: (
                config.paths.server_exe.is_file(),
                setup::locate(&config.paths.steamcmd).is_some(),
            ),
            cfg: String::new(),
            game: Gameplay::new("Arma 3 Server"),
            port: "2302".into(),
            mode: 0,
            item: String::new(),
            selected: vec![],
            selected_repo: String::new(),
            event: String::new(),
            check: Default::default(),
            reviewed: None,
            free: None,
            error: String::new(),
        }
    }
    pub fn additional(folder: &Path, config: &Config) -> Self {
        let mut w = Self::welcome(folder, config);
        w.fresh = false;
        w.step = Step::Install;
        if w.exe.trim().is_empty() {
            // A configured keys folder sits beside the server that uses it.
            let keys = &config.paths.server_keys;
            let server = match keys.parent() {
                Some(server) if keys.is_absolute() => server.to_owned(),
                _ => folder.join("workspace").join("Server"),
            };
            w.exe = server.join(setup::server_binary()).display().to_string();
            w.detect();
        }
        w.game.hostname = format!("Server {}", config.servers.len() + 1);
        w.port = (2302..=65530u16)
            .step_by(10)
            .find(|port| config.servers.iter().all(|p| port.abs_diff(p.port) >= 6))
            .unwrap_or(2302)
            .to_string();
        w
    }
    fn detect(&mut self) {
        self.detected = (
            Path::new(self.exe.trim()).is_file(),
            setup::locate(Path::new(self.steam.trim())).is_some(),
        );
    }
    pub fn finished(&mut self, result: &Result<String, String>) {
        self.detect();
        self.error = result.as_ref().err().cloned().unwrap_or_default();
    }
    pub fn picked(&mut self, idx: usize, path: PathBuf) {
        let s = path.display().to_string();
        match idx {
            0 => {
                self.root = s;
                self.derive()
            }
            1 => self.exe = s,
            2 => self.steam = s,
            3 => self.cfg = s,
            _ => {}
        }
        self.detect();
    }
    fn derive(&mut self) {
        let root = Path::new(self.root.trim());
        self.exe = root
            .join("Server")
            .join(setup::server_binary())
            .display()
            .to_string();
        self.steam = root
            .join("SteamCMD")
            .join(setup::steam_binary())
            .display()
            .to_string();
        self.free = None;
    }
    fn config(&self, current: &Config) -> Config {
        let mut config = if self.fresh {
            setup::clean(Path::new(self.root.trim()))
        } else {
            current.clone()
        };
        if self.fresh {
            if current.paths.game_keys.is_dir() {
                config.paths.game_keys = current.paths.game_keys.clone();
            }
            if current.paths.workshop.is_dir() {
                config.paths.workshop = current.paths.workshop.clone();
            }
        }
        if self.fresh || config.paths.server_exe.as_os_str().is_empty() {
            config.paths.server_exe = PathBuf::from(self.exe.trim());
            if self.fresh || config.paths.server_keys.as_os_str().is_empty() {
                config.paths.server_keys = config.paths.server_exe.with_file_name("keys");
            }
        }
        config.paths.steamcmd = PathBuf::from(self.steam.trim());
        config
    }
    fn basics(&self, c: &Config) -> Result<ServerProfile, String> {
        let name = self.game.hostname.trim().to_owned();
        if name.is_empty() || c.servers.iter().any(|p| p.name.eq_ignore_ascii_case(&name)) {
            return Err("Choose a unique profile name".into());
        }
        let port = self
            .port
            .trim()
            .parse::<u16>()
            .ok()
            .filter(|v| (1..=65530).contains(v))
            .ok_or("Enter a port from 1 to 65530")?;
        let mut p = ServerProfile {
            name,
            port,
            profile_name: if self.existing {
                String::new()
            } else {
                format!("stepon_{port}")
            },
            ..Default::default()
        };
        if Path::new(self.exe.trim()) != c.paths.server_exe {
            p.executable = self.exe.trim().into();
        }
        if self.existing {
            p.config_file = self.cfg.trim().into();
        } else {
            self.game.render()?;
        }
        Ok(p)
    }
    fn profile(&self, c: &Config) -> Result<ServerProfile, String> {
        let mut p = self.basics(c)?;
        match self.mode {
            1 => {
                for raw in self.item.split([',', ' ']).filter(|s| !s.is_empty()) {
                    let number = setup::workshop_number(raw)
                        .ok_or("Enter valid Workshop IDs or Steam links")?;
                    if !p.extra_mods.iter().any(|id| id == number) {
                        p.extra_mods.push(number.into());
                    }
                }
            }
            2 => {
                for m in &c.modsets {
                    if self.selected.contains(&m.name) {
                        for out in m.outputs.iter().filter(|o| o.active().next().is_some()) {
                            if out.server_only {
                                p.server_mods.push(out.folder.clone())
                            } else {
                                p.extra_mods.push(out.folder.clone())
                            }
                        }
                    }
                }
            }
            3 => {
                p.repository = self.selected_repo.clone();
                p.event = self.event.clone();
                if p.event.is_empty() {
                    return Err("Select an event or choose a different mod source".into());
                }
            }
            _ => {}
        }
        if self.mode == 1 && p.extra_mods.is_empty() {
            return Err("Enter a Workshop ID or choose Vanilla".into());
        }
        if self.mode == 2 && p.extra_mods.is_empty() && p.server_mods.is_empty() {
            return Err("Choose a modset with at least one output".into());
        }
        Ok(p)
    }
    fn review(&mut self, current: &Config) -> Result<(), String> {
        let mut c = self.config(current);
        let p = self.profile(&c)?;
        c.servers.push(p.clone());
        c.validate()?;
        let plan = arma_server::build_launch_plan(&c, &p);
        self.check = setup::check(&c, &p, &plan, true);
        if !plan.regular_mods.is_empty() {
            self.check.notes.push("Check required Workshop items and review public keys under Servers before players join.".into());
        }
        self.reviewed = Some((p, plan.regular_mods.len(), plan.server_mods.len()));
        self.error.clear();
        self.step = Step::Review;
        Ok(())
    }
}

pub(super) fn line(ui: &mut Ui, label: &str, value: &mut String, secret: bool) {
    let (row, _) = kit::row(ui, 42.0, Sense::hover());
    kit::text(
        ui,
        kit::inset(row, 0.0, 170.0, 32.0),
        label,
        Font::Medium.id(12.0),
        kit::SECONDARY,
        Align::Min,
    );
    let r = kit::inset(row, 180.0, row.width() - 180.0, 32.0);
    if secret {
        kit::secret(ui, r, label, value);
    } else {
        kit::input(ui, r, label, value, "", false);
    }
}
pub(super) fn note(ui: &mut Ui, message: &str, color: Color32) {
    let galley = ui.painter().layout(
        message.into(),
        Font::Regular.id(12.0),
        color,
        ui.available_width(),
    );
    let (row, _) = kit::row(ui, galley.size().y + 12.0, Sense::hover());
    ui.painter()
        .galley(row.min + egui::vec2(0.0, 6.0), galley, color);
}
pub(super) fn heading(ui: &mut Ui, title: &str) {
    let (row, _) = kit::row(ui, 36.0, Sense::hover());
    kit::heading(ui, row, title);
}
pub(super) fn gameplay(ui: &mut Ui, g: &mut Gameplay) {
    line(ui, "Server name", &mut g.hostname, false);
    line(ui, "Maximum players", &mut g.max_players, false);
    line(ui, "Join password", &mut g.password, true);
    line(ui, "Admin password", &mut g.admin, true);
    let (row, _) = kit::row(ui, 42.0, Sense::hover());
    kit::text(
        ui,
        kit::inset(row, 0.0, 160.0, 32.0),
        "Difficulty",
        Font::Medium.id(12.0),
        kit::SECONDARY,
        Align::Min,
    );
    for (i, label) in setup::LEVELS.iter().enumerate() {
        if kit::tab(
            ui,
            kit::inset(row, 180.0 + i as f32 * 110.0, 110.0, 30.0),
            label,
            None,
            i == g.level,
        ) {
            g.level = i;
        }
    }
    note(
        ui,
        "Passwords are optional and stored in the generated server.cfg. Keep this file private.",
        kit::MUTED,
    );
}
pub(super) fn rotation(ui: &mut Ui, g: &mut Gameplay, available: &[String]) {
    heading(ui, "MISSION ROTATION");
    if available.is_empty() && g.rotation.is_empty() {
        note(
            ui,
            "No mission PBOs found. Leave the rotation empty to use the lobby.",
            kit::SECONDARY,
        );
        return;
    }
    let mut list = g.rotation.clone();
    list.extend(
        available
            .iter()
            .filter(|m| !g.rotation.contains(m))
            .cloned(),
    );
    for (i, name) in list.iter().enumerate() {
        let (r, _) = kit::row(ui, 34.0, Sense::hover());
        let enabled = g.rotation.contains(name);
        if kit::checkbox(
            ui,
            kit::inset(r, 2.0, 15.0, 15.0),
            ("mission", name),
            name,
            enabled,
            true,
        ) {
            if enabled {
                g.rotation.retain(|m| m != name)
            } else {
                g.rotation.push(name.clone())
            }
        }
        kit::text(
            ui,
            kit::inset(r, 28.0, r.width() - 84.0, 28.0),
            name,
            Font::Regular.id(12.0),
            if available.contains(name) {
                kit::TEXT
            } else {
                kit::DANGER
            },
            Align::Min,
        );
        if enabled
            && i > 0
            && i < g.rotation.len()
            && kit::icon_button("arrow-up", "Move earlier")
                .salt(i)
                .show(ui, kit::inset_right(r, 4.0, 28.0, 24.0))
                .clicked()
        {
            g.rotation.swap(i - 1, i);
        }
    }
}

impl App {
    pub(super) fn top_bar_setup(&mut self, ui: &mut Ui) {
        let width = ui.max_rect().width();
        kit::fill(ui, rect(0.0, 0.0, width, 56.0), kit::SURFACE);
        kit::app_logo(ui, rect(16.0, 10.0, 36.0, 36.0));
        kit::text(
            ui,
            rect(64.0, 0.0, 280.0, 56.0),
            "Stepon   /   Setup",
            Font::Semi.id(14.0),
            kit::TEXT,
            Align::Min,
        );
        if ui
            .interact(
                rect(0.0, 0.0, width - 60.0, 56.0),
                ui.id().with("drag-setup"),
                Sense::drag(),
            )
            .drag_started()
        {
            ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
        }
        if kit::icon_button("win-close", "Close")
            .show(ui, rect(width - 44.0, 12.0, 32.0, 32.0))
            .clicked()
        {
            ui.ctx().send_viewport_cmd(ViewportCommand::Close);
        }
    }
    fn install(&mut self, w: &mut Wizard, bootstrap: bool) -> Result<(), String> {
        if self.busy() || self.server_mgr.running_count() > 0 {
            return Err("Stop managed servers and finish current jobs first".into());
        }
        let root = Path::new(w.root.trim());
        w.free = Some(setup::storage(root)?);
        let mut c = w.config(&self.config);
        c.options.steamcmd_user = w.username.clone();
        c.paths.server_exe = w.exe.trim().into();
        if bootstrap {
            w.steam = root
                .join("SteamCMD")
                .join(setup::steam_binary())
                .display()
                .to_string();
            c.paths.steamcmd = w.steam.clone().into();
        } else {
            if !c.paths.server_exe.is_absolute()
                || c.paths.server_exe.file_name() != Some(setup::server_binary().as_ref())
            {
                return Err(format!(
                    "Choose an absolute path ending in {}",
                    setup::server_binary()
                ));
            }
            w.free = Some(setup::storage(c.paths.server_exe.parent().unwrap())?);
            if setup::locate(&c.paths.steamcmd).is_none() {
                return Err("Locate SteamCMD first".into());
            }
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.steam_job = Some(SteamJob {
            label: if bootstrap {
                "Installing SteamCMD"
            } else {
                "Installing server"
            }
            .into(),
            done: 0,
            total: 0,
            log: vec![],
            running: true,
            cancel: cancel.clone(),
        });
        self.spawn(move |send| {
            let result = if bootstrap {
                steamcmd::bootstrap(c.paths.steamcmd.parent().unwrap(), &cancel)
                    .map(|path| format!("Installed {}", path.display()))
            } else {
                steamcmd::update_server(&c, &cancel, &|p| send(Event::SteamProgress(p)))
                    .and_then(|_| {
                        if c.paths.server_exe.is_file() {
                            Ok("Server files installed".into())
                        } else {
                            Err("SteamCMD finished without installing the selected server executable".into())
                        }
                    })
            };
            send(Event::SteamFinished(result));
        });
        Ok(())
    }
    fn commit_setup(&mut self, w: &Wizard, launch: bool) -> Result<(), String> {
        let mut c = w.config(&self.config);
        c.options.steamcmd_user = w.username.clone();
        let mut p = w.profile(&c)?;
        if launch {
            let check = setup::check(&c, &p, &arma_server::build_launch_plan(&c, &p), true);
            if !check.blockers.is_empty() {
                return Err(check.blockers.join(" · "));
            }
        }
        if !w.existing {
            p.config_file = w.game.create(&self.folder, p.port)?;
            if cfg!(windows) {
                p.profiles_dir = p.config_file.parent().unwrap().to_path_buf();
            }
        }
        c.servers.push(p.clone());
        if !self.edit(|cfg| *cfg = c) {
            return Err("Could not save this profile".into());
        }
        self.steamcmd_user = w.username.clone();
        self.select_profile(self.config.servers.len() - 1);
        if launch {
            self.launch_selected();
        }
        Ok(())
    }
    pub(super) fn setup_screen(&mut self, ui: &mut Ui, w: &mut Wizard) -> bool {
        let mut area = body(ui);
        let width = area.width().min(900.0);
        area = Rect::from_center_size(area.center(), egui::vec2(width, area.height()));
        // Keep the repository action just below its single path and storage check.
        if w.repo && w.step == Step::Install {
            area.set_height(area.height().min(160.0));
        }
        let mut done = false;
        let mut next = false;
        let busy = self.busy();
        let top = area.top() - 54.0;
        let title = match w.step {
            Step::Welcome => "Welcome to Stepon",
            Step::Install if w.repo => "Repository workspace",
            Step::Install => "1   /   Installation",
            Step::Basics => "2   /   Server configuration",
            Step::Mods => "3   /   Choose mods",
            Step::Review => "4   /   Review and launch",
        };
        kit::text(
            ui,
            rect(area.left(), top, width, 38.0),
            title,
            Font::Bold.id(21.0),
            kit::TEXT,
            Align::Min,
        );
        kit::fill(ui, area, kit::SURFACE);
        let inner = area.shrink2(egui::vec2(24.0, 14.0));
        let y = area.bottom() + 16.0;
        let x = area.left();
        let right = area.right();
        let result = (|| -> Result<(), String> {
            if w.step == Step::Welcome {
                for (i, (label, desc)) in [
                    (
                        "Create a new server",
                        "Install the dedicated server and generate a configuration.",
                    ),
                    (
                        "Manage an existing server",
                        "Locate a server executable and keep its existing configuration.",
                    ),
                    (
                        "Set up a repository",
                        "Build and distribute modsets with Stepoff. No server required.",
                    ),
                ]
                .iter()
                .enumerate()
                {
                    let row = rect(
                        inner.left(),
                        inner.top() + 12.0 + i as f32 * 82.0,
                        inner.width(),
                        70.0,
                    );
                    kit::fill(ui, row, kit::INPUT);
                    kit::text(
                        ui,
                        kit::inset(row, 16.0, 270.0, 32.0),
                        label,
                        Font::Semi.id(14.0),
                        kit::TEXT,
                        Align::Min,
                    );
                    kit::text(
                        ui,
                        kit::inset(row, 280.0, row.width() - 410.0, 32.0),
                        desc,
                        Font::Regular.id(12.0),
                        kit::SECONDARY,
                        Align::Min,
                    );
                    let choice = ui
                        .interact(
                            rect(row.left(), row.top(), row.width() - 114.0, row.height()),
                            ui.id().with(i),
                            Sense::click(),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    choice.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, *label)
                    });
                    if kit::button("Choose")
                        .salt(i)
                        .show(ui, kit::inset_right(row, 14.0, 92.0, 32.0))
                        .clicked()
                        || choice.clicked()
                    {
                        w.existing = i == 1;
                        w.repo = i == 2;
                        w.step = Step::Install;
                    }
                }
                if kit::button("Skip setup")
                    .show(ui, rect(x, y, 120.0, 34.0))
                    .clicked()
                {
                    done = self.edit(|_| {});
                }
                return Ok(());
            }
            if kit::button(if w.step == Step::Install && !w.fresh {
                "Cancel"
            } else {
                "Back"
            })
            .enabled(!busy)
            .show(ui, rect(x, y, 96.0, 34.0))
            .clicked()
            {
                w.error.clear();
                w.step = match w.step {
                    Step::Install => {
                        done = !w.fresh;
                        Step::Welcome
                    }
                    Step::Basics => Step::Install,
                    Step::Mods => Step::Basics,
                    _ => Step::Mods,
                };
                return Ok(());
            }
            if w.step != Step::Review {
                next = kit::button(if w.repo {
                    "Create workspace"
                } else if w.step == Step::Mods {
                    "Review"
                } else {
                    "Continue"
                })
                .primary()
                .enabled(!busy)
                .show(ui, rect(right - 166.0, y, 166.0, 34.0))
                .clicked();
            }
            match w.step {
                Step::Install => {
                    let mut action = None;
                    kit::scroll(ui, inner, "installation", |ui| {
                        note(
                            ui,
                            if w.repo {
                                "Choose a workspace for builds, repositories and local sources."
                            } else {
                                "Review the detected paths. To install, choose a workspace and check storage first."
                            },
                            kit::SECONDARY,
                        );
                        for i in 0..4 {
                            if (w.repo && i > 0) || (i == 3 && !w.existing) {
                                continue;
                            }
                            let (label, value) = match i {
                                0 => ("Workspace", &mut w.root),
                                1 => ("Server executable", &mut w.exe),
                                2 => ("SteamCMD", &mut w.steam),
                                _ => ("Existing server.cfg", &mut w.cfg),
                            };
                            let (row, _) = kit::row(ui, 50.0, Sense::hover());
                            kit::text(
                                ui,
                                kit::inset(row, 0.0, 166.0, 34.0),
                                label,
                                Font::Medium.id(12.0),
                                kit::TEXT,
                                Align::Min,
                            );
                            let changed = kit::input(
                                ui,
                                kit::inset(row, 170.0, row.width() - 270.0, 34.0),
                                label,
                                value,
                                "",
                                true,
                            )
                            .changed();
                            if changed {
                                if i == 0 {
                                    w.derive();
                                }
                                w.detect();
                            }
                            if kit::button("Browse")
                                .salt(i)
                                .enabled(!busy)
                                .show(ui, kit::inset_right(row, 0.0, 88.0, 34.0))
                                .clicked()
                            {
                                self.spawn(move |send| {
                                    let dialog = rfd::FileDialog::new();
                                    if let Some(path) = if i == 0 {
                                        dialog.pick_folder()
                                    } else {
                                        dialog.pick_file()
                                    } {
                                        send(Event::WizardPick(i, path));
                                    }
                                });
                            }
                        }
                        if !w.fresh
                            && ui
                                .checkbox(&mut w.existing, "Reference an existing server.cfg")
                                .changed()
                        {
                            w.error.clear();
                        }
                        let (row, _) = kit::row(ui, 46.0, Sense::hover());
                        let action_start = if w.repo { 170.0 } else { 0.0 };
                        for (i, label) in [
                            "Check storage",
                            "Detect paths",
                            "Install SteamCMD",
                            "Install / update server",
                        ]
                        .iter()
                        .enumerate()
                        {
                            if (w.repo && i > 0) || (w.existing && i > 1) {
                                continue;
                            }
                            if kit::button(label)
                                .enabled(!busy)
                                .show(
                                    ui,
                                    kit::inset(row, action_start + i as f32 * 196.0, 186.0, 32.0),
                                )
                                .clicked()
                            {
                                action = Some(i);
                            }
                        }
                        if let Some(free) = w.free {
                            let message = format!("Writable   ·   {} free", format_bytes(free));
                            if w.repo {
                                let left = action_start + 202.0;
                                kit::text(
                                    ui,
                                    kit::inset(row, left, row.width() - left, 32.0),
                                    &message,
                                    Font::Regular.id(12.0),
                                    kit::ACCENT,
                                    Align::Min,
                                );
                            } else {
                                note(ui, &message, kit::ACCENT);
                            }
                        }
                        if !w.repo {
                            let server = if w.detected.0 {
                                "Server found"
                            } else {
                                "Server missing"
                            };
                            let steam = if w.detected.1 {
                                "SteamCMD found"
                            } else {
                                "SteamCMD missing"
                            };
                            let hint = if w.detected.0 {
                                "Continue to configure the profile."
                            } else if w.existing {
                                "Browse to the installed server."
                            } else if w.detected.1 {
                                "Install the server or continue to save a draft."
                            } else {
                                "Install SteamCMD first or continue to save a draft."
                            };
                            note(
                                ui,
                                &format!("{server}   ·   {steam}   ·   {hint}"),
                                kit::TEXT,
                            );
                        }
                        if !w.existing && !w.repo {
                            note(
                                ui,
                                "SteamCMD installs into Workspace/SteamCMD. Server downloads go to the server executable’s folder.",
                                kit::MUTED,
                            );
                        }
                        if !w.repo
                            && let Some(job) = &self.steam_job
                        {
                            note(ui, job.log.last().unwrap_or(&job.label), kit::SECONDARY);
                        }
                    });
                    match action {
                        Some(0) => w.free = Some(setup::storage(Path::new(w.root.trim()))?),
                        Some(1) => {
                            let c = setup::discover(Path::new(w.root.trim()));
                            w.exe = c.paths.server_exe.display().to_string();
                            w.steam = c.paths.steamcmd.display().to_string();
                            w.detect();
                        }
                        Some(i) => self.install(w, i == 2)?,
                        None => {}
                    }
                    if next {
                        w.free = Some(setup::storage(Path::new(w.root.trim()))?);
                        if w.repo {
                            let c = w.config(&self.config);
                            for d in [
                                &c.paths.repos,
                                &c.paths.sources,
                                &c.paths.output,
                                &c.paths.server_mods,
                            ] {
                                fs::create_dir_all(d).map_err(|e| e.to_string())?;
                            }
                            done = self.edit(|cfg| *cfg = c);
                            self.screen = Screen::Repos;
                            self.dialog = Some(Dialog::NewRepo(String::new()));
                        } else {
                            if !Path::new(w.exe.trim()).is_absolute()
                                || Path::new(w.exe.trim()).file_name().is_none()
                            {
                                return Err(
                                    "Choose an absolute path for the server executable".into()
                                );
                            }
                            if w.existing && !Path::new(w.exe.trim()).is_file() {
                                return Err("Choose an existing server executable".into());
                            }
                            if w.existing
                                && !w.cfg.trim().is_empty()
                                && !Path::new(w.cfg.trim()).is_file()
                            {
                                return Err(
                                    "Select an existing server.cfg or leave it blank".into()
                                );
                            }
                            w.check.missions = setup::missions(Path::new(w.exe.trim()));
                            w.step = Step::Basics;
                        }
                    }
                }
                Step::Basics => {
                    kit::scroll(ui, inner, "basics", |ui| {
                        line(ui, "Game port", &mut w.port, false);
                        if w.existing {
                            line(ui, "Profile name", &mut w.game.hostname, false);
                            note(
                                ui,
                                "Your server files will be referenced as they are. The profile name only identifies the server in Stepon.",
                                kit::SECONDARY,
                            );
                        } else {
                            gameplay(ui, &mut w.game);
                            rotation(ui, &mut w.game, &w.check.missions);
                        }
                    });
                    if next {
                        w.basics(&w.config(&self.config))?;
                        w.step = Step::Mods;
                    }
                }
                Step::Mods => {
                    let mut download = false;
                    kit::scroll(ui, inner, "setup-mods", |ui| {
                        let (row, _) = kit::row(ui, 52.0, Sense::hover());
                        for (i, label) in ["Vanilla", "Workshop", "Modsets", "Repository event"]
                            .iter()
                            .enumerate()
                        {
                            if kit::tab(
                                ui,
                                kit::inset(row, i as f32 * 180.0, 180.0, 34.0),
                                label,
                                None,
                                w.mode == i,
                            ) {
                                w.mode = i;
                            }
                        }
                        match w.mode {
                            0 => note(
                                ui,
                                "Start without mods. You can add Workshop items, local folders or a repository event later.",
                                kit::SECONDARY,
                            ),
                            1 => {
                                line(ui, "Workshop IDs or URLs", &mut w.item, false);
                                note(
                                    ui,
                                    "Include required items, separated by commas. Sign in once via SteamCMD in a terminal for Steam Guard.",
                                    kit::SECONDARY,
                                );
                                line(ui, "Steam username", &mut w.username, false);
                                let (r, _) = kit::row(ui, 46.0, Sense::hover());
                                download = kit::button("Download mods")
                                    .enabled(!busy)
                                    .show(ui, kit::inset(r, 0.0, 150.0, 32.0))
                                    .clicked();
                            }
                            2 => {
                                if self.config.modsets.is_empty() {
                                    empty(
                                        ui,
                                        inner,
                                        "No modsets yet. Start vanilla and create one under Mods.",
                                        kit::SECONDARY,
                                    );
                                }
                                for m in &self.config.modsets {
                                    let (r, _) = kit::row(ui, 34.0, Sense::hover());
                                    let on = w.selected.contains(&m.name);
                                    if kit::checkbox(
                                        ui,
                                        kit::inset(r, 0.0, 16.0, 16.0),
                                        &m.name,
                                        &m.name,
                                        on,
                                        true,
                                    ) {
                                        if on {
                                            w.selected.retain(|n| n != &m.name)
                                        } else {
                                            w.selected.push(m.name.clone())
                                        }
                                    }
                                    kit::text(
                                        ui,
                                        kit::inset(r, 28.0, r.width() - 28.0, 32.0),
                                        &m.name,
                                        Font::Medium.id(12.0),
                                        kit::TEXT,
                                        Align::Min,
                                    );
                                }
                            }
                            _ => {
                                note(
                                    ui,
                                    "Choose an event from a configured repository. Create events under Repositories.",
                                    kit::SECONDARY,
                                );
                                for repo in &self.config.repos {
                                    for e in &repo.events {
                                        let (r, _) = kit::row(ui, 36.0, Sense::hover());
                                        if kit::tab(
                                            ui,
                                            r,
                                            &format!("{}  /  {}", repo.name, e.name),
                                            None,
                                            w.selected_repo == repo.name && w.event == e.name,
                                        ) {
                                            w.selected_repo = repo.name.clone();
                                            w.event = e.name.clone();
                                        }
                                    }
                                }
                            }
                        }
                    });
                    if download {
                        let mut c = w.config(&self.config);
                        let p = w.profile(&c)?;
                        c.options.steamcmd_user = w.username.clone();
                        self.download_workshop(c, p.extra_mods);
                    }
                    if next {
                        w.review(&self.config)?;
                    }
                }
                Step::Review => {
                    let (p, shared, private) = w
                        .reviewed
                        .as_ref()
                        .ok_or("Go back and review the profile again")?;
                    kit::scroll(ui, inner, "review", |ui| {
                        heading(ui, &format!("{}   /   UDP {}", p.name, p.port));
                        note(ui, &w.exe, kit::SECONDARY);
                        note(
                            ui,
                            if w.existing {
                                "Use existing configuration without changing it"
                            } else {
                                "Create a new private server.cfg in the Stepon profile folder"
                            },
                            kit::TEXT,
                        );
                        note(
                            ui,
                            &format!(
                                "{} shared mods   ·   {} server-only   ·   Mission rotation · {}",
                                shared,
                                private,
                                if w.existing {
                                    "external".to_string()
                                } else {
                                    w.game.rotation.len().to_string()
                                }
                            ),
                            kit::SECONDARY,
                        );
                        if w.check.blockers.is_empty() {
                            note(
                                ui,
                                "Ready for local launch. External connectivity remains unverified.",
                                kit::ACCENT,
                            );
                        }
                        for issue in &w.check.blockers {
                            note(ui, issue, kit::DANGER);
                        }
                        for warning in &w.check.notes {
                            note(ui, warning, kit::ACCENT);
                        }
                    });
                    if kit::button("Recheck")
                        .show(ui, rect(x + 108.0, y, 104.0, 34.0))
                        .clicked()
                    {
                        w.review(&self.config)?;
                    }
                    for (i, label) in ["Save profile", "Save and start"].iter().enumerate() {
                        let b = kit::button(label);
                        let b = if i == 1 {
                            b.primary().enabled(w.check.blockers.is_empty())
                        } else {
                            b
                        };
                        if b.show(ui, rect(right - 304.0 + i as f32 * 156.0, y, 148.0, 34.0))
                            .clicked()
                        {
                            self.commit_setup(w, i == 1)?;
                            done = true;
                        }
                    }
                }
                _ => {}
            }
            Ok(())
        })();
        if let Err(error) = result {
            w.error = error;
        } else if next {
            w.error.clear();
        }
        if busy && let Some(job) = &self.steam_job {
            kit::text(
                ui,
                rect(x + 112.0, y, width - 410.0, 34.0),
                job.log.last().unwrap_or(&job.label),
                Font::Regular.id(11.0),
                kit::SECONDARY,
                Align::Min,
            );
            if kit::button("Cancel job")
                .show(ui, rect(right - 288.0, y, 110.0, 34.0))
                .clicked()
            {
                job.cancel.store(true, Ordering::Relaxed);
            }
        } else if !w.error.is_empty() {
            kit::text(
                ui,
                if w.step == Step::Review {
                    rect(x + 222.0, y, width - 536.0, 34.0)
                } else {
                    rect(x + 110.0, y, width - 292.0, 34.0)
                },
                &w.error,
                Font::Regular.id(12.0),
                kit::DANGER,
                Align::Min,
            );
        }
        done
    }
}
