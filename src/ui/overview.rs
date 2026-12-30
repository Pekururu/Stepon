//! The landing page: mods, repositories and servers in the order the work goes, what needs
//! attention, and the next step.

use eframe::egui::{Align, Color32, Rect, Sense, Ui, WidgetInfo, WidgetType, pos2};

use super::{
    App, Screen,
    contents::frame,
    dialogs::{Action, Dialog},
    flow::{label, row},
    kit::{self, Font, rect},
    onboarding::note,
    screens::{empty, list_area, pane, pane_foot, pane_with_actions},
};
use crate::arma_server::ServerStatus;

/// What the main button on Overview does.
enum Step {
    NewModset,
    AddMods(usize),
    MissingMods,
    Build(usize),
    NewRepository,
    Repository(String),
    Keys,
    NewServer,
    Server(usize),
}

/// One line in a column: name, detail, and a short state with its colour.
struct Line {
    name: String,
    detail: String,
    state: (String, Color32),
}

/// A numbered column. Returns whether **New** was clicked, and which line was.
fn column(
    ui: &mut Ui,
    area: Rect,
    title: &str,
    lines: &[Line],
    (nothing, foot): (&str, &str),
    may_add: bool,
) -> (bool, Option<usize>) {
    pane_with_actions(ui, area, title, "", 84.0);
    let new = kit::button("New")
        .icon("plus")
        .size(11.0)
        .salt(title)
        .enabled(may_add)
        .show(ui, rect(area.right() - 86.0, area.top() + 8.0, 70.0, 28.0))
        .clicked();
    let list = list_area(area, 44.0);
    if lines.is_empty() {
        empty(ui, list, nothing, kit::SECONDARY);
    }
    let mut picked = None;
    kit::scroll(ui, list, title, |ui| {
        for (index, line) in lines.iter().enumerate() {
            let (row, response) = kit::row(ui, 50.0, Sense::click());
            response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, &line.name));
            kit::row_background(ui, row, false, false, response.hovered());
            let width = kit::text(
                ui,
                rect(row.right() - 126.0, row.top() + 6.0, 110.0, 20.0),
                &line.state.0,
                Font::Semi.id(11.0),
                line.state.1,
                Align::Max,
            );
            label(
                ui,
                rect(
                    row.left() + 16.0,
                    row.top() + 6.0,
                    row.width() - 44.0 - width,
                    20.0,
                ),
                &line.name,
                kit::TEXT,
            );
            kit::text(
                ui,
                rect(
                    row.left() + 16.0,
                    row.top() + 25.0,
                    row.width() - 32.0,
                    18.0,
                ),
                &line.detail,
                Font::Regular.id(11.0),
                kit::MUTED,
                Align::Min,
            );
            if response.clicked() {
                picked = Some(index);
            }
        }
    });
    pane_foot(ui, area, foot, "");
    (new, picked)
}

impl App {
    fn repository_names(&self) -> Vec<String> {
        self.scan
            .as_ref()
            .and_then(|scan| scan.repositories.as_ref().ok())
            .map(|list| (**list).clone())
            .unwrap_or_default()
    }

    fn published(&self, repository: &str) -> bool {
        self.scan
            .as_ref()
            .and_then(|scan| scan.repo_info.get(repository))
            .is_some_and(|info| info.meta.is_some())
    }

    pub(super) fn overview(&mut self, ui: &mut Ui) {
        let area = frame(ui);
        let repositories = self.repository_names();
        for name in &repositories {
            if self.published(name) {
                self.refresh_diff(name);
            }
        }
        let top = (area.height() * 0.56).floor();
        let width = ((area.width() - 32.0) / 3.0).floor();
        let card = |index: usize| {
            let left = area.left() + index as f32 * (width + 16.0);
            rect(left, area.top(), width, top)
        };
        let may_add = !self.busy() && self.may_save;

        let lines: Vec<Line> = self
            .config
            .modsets
            .iter()
            .map(|modset| Line {
                name: modset.name.clone(),
                detail: kit::count(
                    modset
                        .outputs
                        .iter()
                        .map(|output| output.active().count())
                        .sum(),
                    "mod",
                ),
                state: self.summary(modset),
            })
            .collect();
        let (new, picked) = column(
            ui,
            card(0),
            "1   Mods",
            &lines,
            (
                "Make a modset and add mods to it",
                "Choose mods and build them",
            ),
            may_add,
        );
        if new {
            self.screen = Screen::Modsets;
            self.dialog = Some(Dialog::Modset(String::new()));
        }
        if let Some(index) = picked {
            self.review_modset(index);
        }

        let lines: Vec<Line> = repositories
            .iter()
            .map(|name| {
                let (detail, color) = self.repo_status(name);
                let waiting = self.waiting(name).len();
                let state = if color == kit::DANGER {
                    ("Problem".into(), color)
                } else if waiting > 0 {
                    (format!("{waiting} to release"), kit::ACCENT)
                } else if self.published(name) {
                    ("Live".into(), kit::MUTED)
                } else {
                    ("Not live".into(), kit::MUTED)
                };
                Line {
                    name: name.clone(),
                    detail,
                    state,
                }
            })
            .collect();
        let (new, picked) = column(
            ui,
            card(1),
            "2   Repositories",
            &lines,
            (
                "Make a repository, so players can download your mods",
                "Release mods to players",
            ),
            may_add,
        );
        if new {
            self.screen = Screen::Repos;
            self.dialog = Some(Dialog::NewRepo(String::new()));
        }
        if let Some(index) = picked {
            self.show_repository(repositories[index].clone(), 0, 0);
        }

        let lines: Vec<Line> = self
            .config
            .servers
            .iter()
            .enumerate()
            .map(|(index, server)| Line {
                name: server.name.clone(),
                detail: self.summary_status(server),
                state: match self.server_mgr.status(&server.name) {
                    ServerStatus::Running { .. } => ("Running".into(), kit::ACCENT),
                    ServerStatus::Crashed { .. } => ("Crashed".into(), kit::DANGER),
                    ServerStatus::Stopping => ("Stopping".into(), kit::SECONDARY),
                    ServerStatus::Stopped if self.blocker(index).is_some() => {
                        ("Not ready".into(), kit::DANGER)
                    }
                    ServerStatus::Stopped => ("Stopped".into(), kit::MUTED),
                },
            })
            .collect();
        let (new, picked) = column(
            ui,
            card(2),
            "3   Servers",
            &lines,
            (
                "Set up a server to play on. Skip this if you only share mods",
                "Start the game server",
            ),
            may_add,
        );
        if new {
            self.new_server();
        }
        if let Some(index) = picked {
            self.select_profile(index);
        }

        let below = area.top() + top + 16.0;
        let half = ((area.width() - 16.0) / 2.0).floor();
        let left = rect(area.left(), below, half, area.bottom() - below);
        let right = Rect::from_min_max(pos2(left.right() + 16.0, below), area.max);
        self.attention(ui, left);
        pane(ui, right, "Recent activity", "");
        kit::scroll(ui, list_area(right, 44.0), "recent", |ui| {
            self.activity_rows(ui)
        });
    }

    fn blocker(&self, server: usize) -> Option<&String> {
        let ready = self.scan.as_ref()?.readiness.get(server)?;
        ready.blockers.first()
    }

    /// Problems the columns above don't explain, in the same order.
    fn attention(&mut self, ui: &mut Ui, area: Rect) {
        pane_with_actions(
            ui,
            area,
            "Needs attention",
            if self.scanning { "Checking" } else { "" },
            50.0,
        );
        if kit::icon_button("refresh", "Check again")
            .enabled(!self.scanning)
            .show(ui, rect(area.right() - 50.0, area.top() + 8.0, 34.0, 28.0))
            .on_hover_text("Check files, keys and repositories again")
            .clicked()
        {
            self.rescan();
        }
        let (mut server, mut review, mut repository) = (None, None, None);
        kit::scroll(ui, list_area(area, 44.0), "attention", |ui| {
            let mut found = false;
            if !self.may_save {
                note(
                    ui,
                    "   Configuration damaged. Saving is off. Settings opens its folder.",
                    kit::DANGER,
                );
                found = true;
            }
            if let Some(scan) = &self.scan {
                let missing = self.missing_items();
                if missing > 0 {
                    found = true;
                    if row(
                        ui,
                        &format!("{} missing", kit::count(missing, "Workshop mod")),
                        "Download them, or check your Steam library.",
                        "Show mods",
                        1,
                    ) {
                        self.show_missing();
                        return;
                    }
                }
                for (index, modset) in self.config.modsets.iter().enumerate() {
                    let missing = self.missing(modset).len();
                    if missing > 0 {
                        found = true;
                        let detail = format!("{} can't be found", kit::count(missing, "mod"));
                        if row(ui, &modset.name, &detail, "Review mods", ("modset", index)) {
                            review = Some(index);
                        }
                    }
                }
                if !scan.leftovers.is_empty() {
                    found = true;
                    let names: Vec<&str> =
                        scan.leftovers.iter().map(|l| l.folder.as_str()).collect();
                    let title = format!(
                        "{} still live",
                        kit::count(scan.leftovers.len(), "old folder")
                    );
                    if row(ui, &title, &names.join(", "), "Review folders", 2) {
                        self.dialog =
                            Some(Dialog::Confirm(Action::Retire(scan.leftovers.to_vec())));
                    }
                }
                for (name, info) in scan.repo_info.iter() {
                    if let Some(error) = &info.error {
                        found = true;
                        if row(ui, name, error, "Review repo", ("repo", name)) {
                            repository = Some(name.clone());
                        }
                    }
                }
                let keys = self.key_count();
                if keys > 0 {
                    found = true;
                    if row(
                        ui,
                        &format!("{} to install", kit::count(keys, "server key")),
                        "Without them, players with those mods can't join.",
                        "Review keys",
                        0,
                    ) {
                        self.screen = Screen::Keys;
                    }
                }
                for (index, ready) in scan.readiness.iter().enumerate() {
                    if let Some(profile) = self.config.servers.get(index)
                        && let Some(problem) = ready.blockers.first().or(ready.notes.first())
                    {
                        found = true;
                        if row(ui, &profile.name, problem, "Review", ("server", index)) {
                            server = Some(index);
                        }
                    }
                }
            }
            if !found {
                let text = if self.scanning {
                    "Checking files…"
                } else {
                    "Nothing. All good."
                };
                empty(ui, list_area(area, 44.0), text, kit::SECONDARY);
            }
        });
        if let Some(index) = server {
            self.select_profile(index);
        }
        if let Some(index) = review {
            self.review_modset(index);
        }
        if let Some(name) = repository {
            self.show_repository(name, 0, 0);
        }
    }

    fn missing_items(&self) -> usize {
        self.scan
            .iter()
            .flat_map(|scan| scan.workshop.iter())
            .filter(|item| item.modified.is_none() && !item.used_in.is_empty())
            .count()
    }

    fn show_missing(&mut self) {
        self.screen = Screen::Workshop;
        self.workshop_tab = 2;
        self.search.clear();
    }

    /// The first thing left to do: its reason, the button, and whether it is worth amber.
    fn next_step(&self) -> Option<(String, &'static str, Step, bool)> {
        let modsets = &self.config.modsets;
        let servers = &self.config.servers;
        let repositories = self.repository_names();
        let step = |text: String, button, step| Some((text, button, step, true));
        if modsets.is_empty() && servers.is_empty() {
            return step(
                "Start with a modset: the mods you want to play with.".into(),
                "Make a modset",
                Step::NewModset,
            );
        }
        let filled = |index: usize| {
            modsets[index]
                .outputs
                .iter()
                .any(|o| o.active().next().is_some())
        };
        if let Some(index) = (0..modsets.len()).find(|index| !filled(*index)) {
            return step(
                format!("{} has no mods yet.", modsets[index].name),
                "Add mods",
                Step::AddMods(index),
            );
        }
        let missing = self.missing_items();
        if missing > 0 {
            return step(
                format!("{} missing.", kit::count(missing, "Workshop mod")),
                "Get missing mods",
                Step::MissingMods,
            );
        }
        let built = |index: usize| self.state.built.contains_key(&modsets[index].name);
        let none_built = !(0..modsets.len()).any(built);
        let fresh = (0..modsets.len()).find(|index| !built(*index));
        if let Some(index) = (0..modsets.len())
            .find(|index| self.changes(&modsets[*index]) > 0)
            .or(fresh.filter(|_| none_built))
        {
            let name = &modsets[index].name;
            let text = if built(index) {
                format!("{name} has changes to build.")
            } else {
                format!("{name} is ready to build.")
            };
            return step(text, "Build it", Step::Build(index));
        }
        if repositories.is_empty() && servers.is_empty() {
            return step(
                "Your mods are built. Players download them from a repository.".into(),
                "Make a repository",
                Step::NewRepository,
            );
        }
        if let Some(name) = repositories
            .iter()
            .find(|name| !self.waiting(name).is_empty())
        {
            return step(
                format!("{name} has changes that players don't have yet."),
                "Review release",
                Step::Repository(name.clone()),
            );
        }
        if let Some(name) = repositories.first()
            && !modsets.is_empty()
            && !repositories.iter().any(|name| self.published(name))
        {
            return step(
                format!("Nothing is live yet. Tick what players get from {name}, then release."),
                "Choose mods",
                Step::Repository(name.clone()),
            );
        }
        if servers.is_empty() {
            return Some((
                "Players can download your mods. A server is the last step, if you want one."
                    .into(),
                "Set up a server",
                Step::NewServer,
                false,
            ));
        }
        if let Some(index) = (0..servers.len()).find(|index| self.blocker(*index).is_some()) {
            let problem = self.blocker(index)?;
            return step(
                format!("{}: {problem}", servers[index].name),
                "Review server",
                Step::Server(index),
            );
        }
        let keys = self.key_count();
        if keys > 0 {
            return step(
                format!("{} to install.", kit::count(keys, "server key")),
                "Review keys",
                Step::Keys,
            );
        }
        // Not every modset has to be built.
        let index = fresh?;
        Some((
            format!("{} was never built.", modsets[index].name),
            "Build it",
            Step::Build(index),
            false,
        ))
    }

    /// The dock on Overview.
    pub(super) fn next_bar(&mut self, ui: &mut Ui, y: f32, width: f32) {
        let hint = |text: &str| {
            label(ui, rect(20.0, y, width - 230.0, 34.0), text, kit::SECONDARY);
        };
        if !self.may_save {
            hint("The configuration is damaged. Repair it before you go on.");
            return;
        }
        if self.scan.is_none() {
            hint("Checking files…");
            return;
        }
        let Some((text, button, step, urgent)) = self.next_step() else {
            hint("Everything is up to date.");
            return;
        };
        hint(&format!("Next:  {text}"));
        let button = kit::button(button).enabled(!self.busy());
        let button = if urgent { button.primary() } else { button };
        if !button
            .show(ui, rect(width - 196.0, y, 176.0, 34.0))
            .clicked()
        {
            return;
        }
        match step {
            Step::NewModset => {
                self.screen = Screen::Modsets;
                self.dialog = Some(Dialog::Modset(String::new()));
            }
            Step::AddMods(index) => {
                self.review_modset(index);
                self.browse(Vec::new(), String::new());
            }
            Step::MissingMods => self.show_missing(),
            Step::Build(index) => {
                self.selected = index;
                self.request_build(index, None);
            }
            Step::NewRepository => {
                self.screen = Screen::Repos;
                self.dialog = Some(Dialog::NewRepo(String::new()));
            }
            Step::Repository(name) => self.show_repository(name, 0, 0),
            Step::Keys => self.screen = Screen::Keys,
            Step::NewServer => self.new_server(),
            Step::Server(index) => self.select_profile(index),
        }
    }
}
