//! The search window: finds a screen, modset, mod, repository, event, server or setting and goes
//! there. Laid out like Stepoff's.

use eframe::egui::{Align, Context, Key, Modifiers, Rect, Sense, pos2, vec2};

use super::{
    App, Screen,
    kit::{self, Font, rect},
    screens::empty,
};

#[derive(Default)]
pub(super) struct Search {
    query: String,
    index: usize,
}

#[derive(Clone)]
enum Jump {
    Screen(Screen),
    Settings(usize),
    Modset(usize),
    /// A mod in a modset, by name.
    Mod(usize, String),
    /// A Workshop item, and the tab that lists it.
    Workshop(String, usize),
    Repository(String),
    Event(String, usize),
    Server(usize),
    /// Shows only what matches in the list of the current screen.
    Filter,
}

struct Hit {
    jump: Jump,
    icon: &'static str,
    label: String,
    detail: String,
}

const SCREENS: [(Screen, &str, &str); 8] = [
    (
        Screen::Overview,
        "Overview",
        "Servers and what needs attention",
    ),
    (Screen::Modsets, "Modsets", "Choose mods and build them"),
    (Screen::Workshop, "Workshop", "Download and update mods"),
    (Screen::Builds, "Builds", "Earlier builds and their logs"),
    (Screen::Repos, "Repositories", "What players download"),
    (
        Screen::Links,
        "All links",
        "Every folder in every repository",
    ),
    (Screen::Servers, "Servers", "Set up, start and stop"),
    (
        Screen::Keys,
        "Server keys",
        "Which mods players may join with",
    ),
];
const SETTINGS: [(&str, &str); 5] = [
    (
        "Folders",
        "Workshop, sources, output, repositories and keys",
    ),
    ("Signing", "Signer, private key and repository key"),
    ("Building", "Missing sources and previous builds"),
    ("Server & SteamCMD", "Server executable, SteamCMD and login"),
    ("Notifications", "Discord webhook"),
];

impl App {
    fn hits(&self, query: &str) -> Vec<Hit> {
        let query = query.trim().to_lowercase();
        let hit = |text: &str| text.to_lowercase().contains(&query);
        let mut found = Vec::new();
        let mut add = |jump, icon, label: &str, detail: String| {
            found.push(Hit {
                jump,
                icon,
                label: label.to_owned(),
                detail,
            });
        };
        for (screen, label, detail) in SCREENS {
            if hit(label) || hit(detail) {
                add(Jump::Screen(screen), "chevron-right", label, detail.into());
            }
        }
        for (index, (label, detail)) in SETTINGS.into_iter().enumerate() {
            if hit(label) || hit(detail) {
                let detail = format!("Settings  ·  {detail}");
                add(Jump::Settings(index), "settings", label, detail);
            }
        }
        // Without a query the screens are enough.
        if query.is_empty() {
            return found;
        }
        for (index, server) in self.config.servers.iter().enumerate() {
            if hit(&server.name) {
                let detail = format!("Server  ·  Port {}", server.port);
                add(Jump::Server(index), "play", &server.name, detail);
            }
        }
        let repositories = self
            .scan
            .as_ref()
            .and_then(|scan| scan.repositories.as_ref().ok());
        for name in repositories.iter().flat_map(|list| list.iter()) {
            if hit(name) {
                let jump = Jump::Repository(name.clone());
                add(jump, "link", name, "Repository".into());
            }
            let events = self.config.repo_config(name).events;
            for (index, event) in events.iter().enumerate() {
                if hit(&event.name) {
                    let jump = Jump::Event(name.clone(), index);
                    add(jump, "link", &event.name, format!("Event in {name}"));
                }
            }
        }
        for (index, modset) in self.config.modsets.iter().enumerate() {
            if hit(&modset.name) {
                add(Jump::Modset(index), "layers", &modset.name, "Modset".into());
            }
        }
        if matches!(self.screen, Screen::Modsets | Screen::Workshop) {
            let label = format!("Show only “{query}” in this list");
            add(
                Jump::Filter,
                "search",
                &label,
                "Until you choose Show all".into(),
            );
        }
        for (index, modset) in self.config.modsets.iter().enumerate() {
            for item in modset.outputs.iter().flat_map(|output| &output.mods) {
                if hit(&item.name) || hit(&item.source) {
                    let detail = format!("Mod in {}", modset.name);
                    let jump = Jump::Mod(index, item.name.clone());
                    add(jump, "folder", &item.name, detail);
                }
            }
        }
        for item in self.scan.iter().flat_map(|scan| scan.workshop.iter()) {
            if hit(&item.name) || hit(&item.id) {
                let unused = item.used_in.is_empty();
                let detail = if unused {
                    "Workshop mod  ·  Not in a modset"
                } else {
                    "Workshop mod"
                };
                let jump = Jump::Workshop(item.id.clone(), usize::from(unused));
                add(jump, "external-link", &item.name, detail.into());
            }
        }
        found.truncate(60);
        found
    }

    fn jump(&mut self, jump: Jump, query: &str) {
        // Text fields of the screen that is left behind.
        self.flush_repo_form();
        self.flush_server_form();
        match jump {
            Jump::Screen(screen) => self.screen = screen,
            Jump::Settings(tab) => {
                self.screen = Screen::Settings;
                self.settings_tab = tab;
            }
            Jump::Modset(index) => self.review_modset(index),
            Jump::Mod(index, name) => {
                self.review_modset(index);
                self.search = name;
            }
            Jump::Workshop(id, tab) => {
                self.screen = Screen::Workshop;
                self.workshop_tab = tab;
                self.search = id;
            }
            Jump::Repository(name) => self.show_repository(name, 0, 0),
            Jump::Event(name, event) => self.show_repository(name, 1, event),
            Jump::Server(index) => {
                if self.keep_game() {
                    self.select_profile(index);
                }
            }
            Jump::Filter => self.search = query.trim().to_owned(),
        }
    }

    pub(super) fn show_repository(&mut self, name: String, tab: usize, event: usize) {
        self.screen = Screen::Repos;
        self.selected_repo = name;
        self.selected_group = 0;
        self.selected_event = event;
        self.repo_tab = tab;
    }

    pub(super) fn search_dialog(&mut self, ctx: &Context) {
        let Some(mut search) = self.finder.take() else {
            return;
        };
        let (up, down, enter) = ctx.input_mut(|input| {
            (
                input.consume_key(Modifiers::NONE, Key::ArrowUp),
                input.consume_key(Modifiers::NONE, Key::ArrowDown),
                input.key_pressed(Key::Enter),
            )
        });
        let (mut jump, mut close) = (None, false);
        let closed = kit::modal(ctx, "search", vec2(620.0, 428.0), |ui, area| {
            let before = search.query.clone();
            kit::input(
                ui,
                rect(area.left() + 20.0, area.top() + 18.0, 494.0, 36.0),
                "Search",
                &mut search.query,
                "Search mods, modsets, repositories, servers, settings",
                false,
            )
            .request_focus();
            if search.query != before {
                search.index = 0;
            }
            close = kit::button("Close")
                .show(ui, rect(area.right() - 96.0, area.top() + 18.0, 76.0, 36.0))
                .clicked();
            let hits = self.hits(&search.query);
            if down {
                search.index += 1;
            }
            if up {
                search.index = search.index.saturating_sub(1);
            }
            search.index = search.index.min(hits.len().saturating_sub(1));
            let list = Rect::from_min_max(
                pos2(area.left() + 12.0, area.top() + 68.0),
                pos2(area.right() - 12.0, area.bottom() - 40.0),
            );
            if hits.is_empty() {
                empty(
                    ui,
                    list,
                    "Nothing found. Try part of a name.",
                    kit::SECONDARY,
                );
            }
            kit::scroll(ui, list, "search-hits", |ui| {
                for (index, hit) in hits.iter().enumerate() {
                    let active = index == search.index;
                    let (row, response) = kit::row(ui, 48.0, Sense::click());
                    response.widget_info(|| {
                        eframe::egui::WidgetInfo::labeled(
                            eframe::egui::WidgetType::Button,
                            true,
                            format!("Go to {}", hit.label),
                        )
                    });
                    kit::row_background(ui, row, active, active, response.hovered());
                    if active && (up || down) {
                        response.scroll_to_me(None);
                    }
                    kit::icon(
                        ui,
                        kit::inset(row, 14.0, 16.0, 16.0),
                        hit.icon,
                        if active { kit::ACCENT } else { kit::SECONDARY },
                    );
                    let line = |y: f32, height: f32| {
                        rect(row.left() + 42.0, row.top() + y, row.width() - 60.0, height)
                    };
                    kit::text(
                        ui,
                        line(6.0, 19.0),
                        &hit.label,
                        Font::Semi.id(12.5),
                        kit::TEXT,
                        Align::Min,
                    );
                    kit::text(
                        ui,
                        line(25.0, 16.0),
                        &hit.detail,
                        Font::Regular.id(11.0),
                        kit::MUTED,
                        Align::Min,
                    );
                    if response.clicked() || (active && enter) {
                        jump = Some(hit.jump.clone());
                    }
                }
            });
            kit::text(
                ui,
                rect(area.left() + 20.0, area.bottom() - 36.0, 460.0, 32.0),
                "↑↓ to choose  ·  Enter to open  ·  Esc to close",
                Font::Regular.id(11.0),
                kit::MUTED,
                Align::Min,
            );
        });
        match jump {
            Some(jump) => self.jump(jump, &search.query),
            None if !closed && !close => self.finder = Some(search),
            None => {}
        }
    }
}
