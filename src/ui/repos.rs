//! Repositories screen: the list, the header with its menus, player settings, events with their
//! groups, and the history. What a repository contains and its release live in `contents.rs`.

use std::fs;

use eframe::egui::{self, Align, Color32, Rect, Sense, Ui, pos2, vec2};

use super::{
    App, Event, Screen,
    contents::frame,
    dialogs::{Action, Dialog},
    format_bytes,
    kit::{self, Font, rect},
    scope,
    screens::{
        detail_header, detail_tabs, empty, list_area, more_menu, pane_foot, pane_with_actions,
    },
};
use crate::{
    arma_server::ServerStatus,
    config::{AddonGroup, LaunchOptions, RepoAuth, RepoConfig, RepoEvent, ServerEntry},
    repo::{self, AUTOCONFIG_EXT, AUTOCONFIG_FILE, META_DIR},
};

/// Shown under the Events tab.
const GROUPS: usize = 4;

#[derive(Default)]
pub(super) struct RepoForm {
    loaded_for: String,
    base_url: String,
    mirrors: String,
    extra_local: String,
    max_connections: String,
    default_event: String,
    auth_kind: String,
    auth_user: String,
    auth_secret: String,
    launch_extra: String,
    launch_malloc: String,
    new_server_name: String,
    new_server_host: String,
    new_server_port: String,
    new_server_pass: String,
    new_server_event: String,
    new_server_ts3: String,
    group_name: String,
    group_desc: String,
    loaded_group: Option<(String, usize)>,
    event_name: String,
    event_desc: String,
    event_server: String,
    loaded_event: Option<(String, usize)>,
    /// Which parts of the player settings are open: access, servers, advanced.
    open: [bool; 3],
}

impl RepoForm {
    fn sync_repo(&mut self, cfg: &RepoConfig) {
        if self.loaded_for == cfg.name {
            return;
        }
        self.loaded_for = cfg.name.clone();
        self.base_url = cfg.base_url.clone();
        self.mirrors = cfg.mirrors.join("\n");
        self.extra_local = cfg.extra_local.join("\n");
        self.max_connections = cfg.max_connections.max(1).to_string();
        self.default_event = cfg.default_event.clone();
        if let Some(auth) = &cfg.auth {
            self.auth_kind = auth.kind.clone();
            self.auth_user = auth.username.clone();
            self.auth_secret = if auth.kind.eq_ignore_ascii_case("bearer") {
                auth.token.clone()
            } else {
                auth.password.clone()
            };
        } else {
            self.auth_kind.clear();
            self.auth_user.clear();
            self.auth_secret.clear();
        }
        self.launch_extra = cfg.launch_options.extra_params.join(" ");
        self.launch_malloc = cfg.launch_options.malloc.clone();
        self.new_server_port = "2302".into();
        self.loaded_group = None;
        self.loaded_event = None;
    }

    fn sync_group(&mut self, repo_name: &str, index: usize, group: Option<&AddonGroup>) {
        let key = (repo_name.to_owned(), index);
        if self.loaded_group.as_ref() == Some(&key) {
            return;
        }
        self.loaded_group = Some(key);
        if let Some(group) = group {
            self.group_name = group.name.clone();
            self.group_desc = group.description.clone();
        } else {
            self.group_name.clear();
            self.group_desc.clear();
        }
    }

    fn sync_event(&mut self, repo_name: &str, index: usize, event: Option<&RepoEvent>) {
        let key = (repo_name.to_owned(), index);
        if self.loaded_event.as_ref() == Some(&key) {
            return;
        }
        self.loaded_event = Some(key);
        if let Some(event) = event {
            self.event_name = event.name.clone();
            self.event_desc = event.description.clone();
            self.event_server = event.server.clone();
        } else {
            self.event_name.clear();
            self.event_desc.clear();
            self.event_server.clear();
        }
    }
}

// Keep every entry reachable even when names outgrow a single row.
fn selector_strip(ui: &mut Ui, area: Rect, salt: &str, content: impl FnOnce(&mut Ui)) {
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area).id_salt(salt));
    child.set_clip_rect(area.intersect(ui.clip_rect()));
    child.spacing_mut().item_spacing = vec2(5.0, 0.0);
    egui::ScrollArea::horizontal()
        .auto_shrink([false, false])
        .show(&mut child, |ui| {
            ui.horizontal(content);
        });
}

fn selector_tabs<'a>(
    ui: &mut Ui,
    area: Rect,
    salt: &str,
    names: impl Iterator<Item = &'a str>,
    selected: usize,
) -> Option<usize> {
    let mut picked = None;
    selector_strip(ui, area, salt, |ui| {
        let key = ui.id().with("selection");
        let reveal = ui.data_mut(|data| {
            let previous = data.get_temp::<usize>(key);
            data.insert_temp(key, selected);
            previous != Some(selected)
        });
        for (index, name) in names.enumerate() {
            let width = ui.fonts(|f| {
                f.layout_no_wrap(name.into(), Font::Semi.id(11.5), kit::TEXT)
                    .size()
                    .x
            });
            let (_, tab) = ui.allocate_space(vec2((width + 24.0).clamp(80.0, 220.0), 28.0));
            if reveal && index == selected {
                ui.scroll_to_rect(tab, None);
            }
            if kit::tab(ui, tab, name, None, index == selected) {
                picked = Some(index);
            }
        }
    });
    picked
}

/// The line above a list, next to `actions` points of buttons.
fn subtitle(ui: &Ui, area: Rect, text: &str, actions: f32) {
    kit::text(
        ui,
        rect(
            area.left() + 18.0,
            area.top() + 8.0,
            area.width() - 24.0 - actions,
            28.0,
        ),
        text,
        Font::Medium.id(11.5),
        kit::SECONDARY,
        Align::Min,
    );
}

fn multiline_box(ui: &mut Ui, area: Rect, salt: &str, value: &mut String, hint: &str) -> bool {
    kit::fill(ui, area, kit::CANVAS);
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area.shrink2(vec2(10.0, 6.0))));
    child.set_clip_rect(area.intersect(ui.clip_rect()));
    let mut changed = false;
    egui::ScrollArea::vertical()
        .id_salt(salt)
        .auto_shrink([false, false])
        .show(&mut child, |ui| {
            let editor = egui::TextEdit::multiline(value)
                .frame(false)
                .margin(egui::Vec2::ZERO)
                .desired_width(f32::INFINITY)
                .desired_rows(3)
                .font(Font::Mono.id(11.0))
                .text_color(kit::TEXT)
                .hint_text(hint);
            changed = ui.add(editor).lost_focus();
        });
    changed
}

impl App {
    pub(super) fn repos_screen(&mut self, ui: &mut Ui) {
        let area = frame(ui);
        let repositories: Vec<String> = self
            .scan
            .as_ref()
            .and_then(|scan| scan.repositories.as_ref().ok())
            .map(|list| (**list).clone())
            .unwrap_or_default();

        if repositories.is_empty() && self.scan.is_some() && !self.scanning {
            self.selected_repo.clear();
        }
        if (self.selected_repo.is_empty() || !repositories.contains(&self.selected_repo))
            && let Some(first) = repositories.first()
        {
            self.selected_repo = first.clone();
            self.selected_group = 0;
            self.selected_event = 0;
        }

        // Left pane: repository list
        let left = Rect::from_min_max(area.min, pos2(area.left() + 300.0, area.bottom()));
        pane_with_actions(ui, left, "Repositories", "", 84.0);
        if kit::button("New")
            .icon("plus")
            .size(11.0)
            .show(ui, rect(left.right() - 86.0, left.top() + 8.0, 70.0, 28.0))
            .on_hover_text("Make a new repository")
            .clicked()
        {
            self.dialog = Some(Dialog::NewRepo(String::new()));
        }
        let mut pick = None;
        let left_rows = list_area(left, 44.0);
        if self.scan.is_none() {
            empty(ui, left_rows, "Reading repositories", kit::SECONDARY);
        } else if let Some(Err(error)) = self.scan.as_ref().map(|scan| &scan.repositories) {
            empty(ui, left_rows, error, kit::DANGER);
        } else if repositories.is_empty() {
            empty(ui, left_rows, "No repository folders found", kit::SECONDARY);
        } else {
            kit::scroll(ui, left_rows, "repo-list", |ui| {
                for name in &repositories {
                    let (row, response) = kit::row(ui, 62.0, Sense::click());
                    response.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name)
                    });
                    let on = *name == self.selected_repo;
                    kit::row_background(ui, row, on, on, response.hovered());
                    kit::icon(
                        ui,
                        kit::inset(row, 16.0, 16.0, 16.0),
                        "layers",
                        if on { kit::ACCENT } else { kit::SECONDARY },
                    );
                    let font = if on { Font::Semi } else { Font::Medium };
                    kit::text(
                        ui,
                        rect(row.left() + 42.0, row.top() + 11.0, 150.0, 20.0),
                        name,
                        font.id(12.5),
                        kit::TEXT,
                        Align::Min,
                    );
                    let info = self.scan.as_ref().and_then(|scan| scan.repo_info.get(name));
                    let (sub, badge, color) = match info {
                        Some(info) if info.error.is_some() => {
                            (format!("Invalid {META_DIR}"), "Error".into(), kit::DANGER)
                        }
                        Some(info) => match &info.meta {
                            Some(meta) => {
                                let sig = if info.signed { "Signed" } else { "Unsigned" };
                                (
                                    format!(
                                        "{} · {} · {sig}",
                                        kit::count(meta.total_files as usize, "file"),
                                        format_bytes(meta.total_bytes)
                                    ),
                                    format!("Rev {}", meta.revision),
                                    kit::ACCENT,
                                )
                            }
                            None => (
                                format!("{} discovered", kit::count(info.mods.len(), "mod")),
                                "Unpublished".into(),
                                kit::MUTED,
                            ),
                        },
                        None => ("Checking".into(), "".into(), kit::MUTED),
                    };
                    kit::text(
                        ui,
                        rect(row.left() + 42.0, row.top() + 31.0, 160.0, 18.0),
                        &sub,
                        Font::Regular.id(11.0),
                        kit::MUTED,
                        Align::Min,
                    );
                    kit::text(
                        ui,
                        kit::inset_right(row, 14.0, 90.0, 62.0),
                        &badge,
                        Font::Semi.id(11.0),
                        color,
                        Align::Max,
                    );
                    if response.clicked() {
                        pick = Some(name.clone());
                    }
                }
            });
        }
        if let Some(name) = pick {
            self.flush_repo_form();
            self.selected_repo = name;
            self.selected_group = 0;
            self.selected_event = 0;
        }
        pane_foot(
            ui,
            left,
            &self.config.paths.repos.display().to_string(),
            ".stepoff-repo v1",
        );

        // Right pane
        let right = Rect::from_min_max(pos2(left.right() + 16.0, area.top()), area.max);
        if self.selected_repo.is_empty() {
            kit::fill(ui, right, kit::SURFACE);
            empty(
                ui,
                right,
                "Create a folder under Repositories to publish a Stepoff repo",
                kit::SECONDARY,
            );
            return;
        }

        let repo_name = self.selected_repo.clone();
        let cfg = self.config.repo_config(&repo_name);
        self.repo_form.sync_repo(&cfg);

        self.refresh_diff(&repo_name);
        self.repo_header(ui, right, &repo_name);
        let inner = Rect::from_min_max(right.min + vec2(0.0, 98.0), right.max);
        match self.repo_tab {
            0 => self.repo_contents_tab(ui, inner, &repo_name),
            1 => self.repo_events_tab(ui, inner, &repo_name, &cfg),
            2 => self.repo_changelogs_tab(ui, inner, &repo_name),
            3 => self.repo_config_tab(ui, inner, &repo_name, &cfg),
            _ => self.repo_groups_tab(ui, inner, &repo_name, &cfg),
        }
    }

    /// Name, what is live, the menus for rare actions, and the tabs.
    fn repo_header(&mut self, ui: &mut Ui, area: Rect, repo_name: &str) {
        let (status, color) = self.repo_status(repo_name);
        detail_header(ui, area, repo_name, (&status, color), 154.0);

        let url = {
            let base = self.repo_form.base_url.trim().trim_end_matches('/');
            (!base.is_empty()).then(|| format!("{base}/{META_DIR}/{AUTOCONFIG_FILE}"))
        };
        let share = kit::menu(
            ui,
            rect(area.right() - 150.0, area.top() + 12.0, 86.0, 34.0),
            kit::button("Share").icon("external-link"),
            &[
                (
                    "Copy link for players",
                    if url.is_some() {
                        "Paste it into Stepoff"
                    } else {
                        "Needs a public address in Player settings"
                    },
                    url.is_some(),
                ),
                (
                    "Save repository file",
                    ".sorepo, can contain passwords",
                    true,
                ),
                ("Save unit bundle", ".stepoff, passwords left out", true),
            ],
        );
        match (share, url) {
            (Some(0), Some(url)) => {
                ui.ctx().copy_text(url.clone());
                self.notify(Ok(format!("Copied {url}")));
            }
            (Some(1), _) => self.export_repo(repo_name, false),
            (Some(2), _) => self.export_repo(repo_name, true),
            _ => {}
        }
        let free = !self.busy() && self.scan.is_some();
        let more = more_menu(
            ui,
            area,
            &[
                (
                    "Publish only",
                    "Release the folders as they are, without building",
                    free,
                ),
                (
                    "Check files again",
                    "Compare every published file with the list",
                    free,
                ),
                ("All links", "Every folder in every repository", true),
                ("Rescan", "", !self.scanning),
                ("Open folder", "", true),
                (
                    "Remove repository",
                    "Players can't download from it any more",
                    free && self.may_save,
                ),
            ],
        );
        match more {
            Some(0) => {
                self.flush_repo_form();
                self.publish_only();
            }
            Some(1) => self.check_repo(repo_name.to_owned()),
            Some(2) => self.screen = Screen::Links,
            Some(3) => self.rescan_scoped(scope::REPOS),
            Some(4) => {
                let path = self.config.paths.repos.join(repo_name);
                self.open_folder(&path);
            }
            Some(5) => {
                self.dialog = Some(Dialog::Confirm(Action::RemoveRepository(
                    repo_name.to_owned(),
                )));
            }
            _ => {}
        }

        // Groups only exist to be used in events.
        let active = if self.repo_tab == GROUPS {
            1
        } else {
            self.repo_tab
        };
        let tabs = [
            ("Contents", 88.0),
            ("Events", 74.0),
            ("History", 78.0),
            ("Player settings", 124.0),
        ];
        if let Some(tab) = detail_tabs(ui, area, &tabs, active) {
            self.flush_repo_form();
            self.repo_tab = tab;
        }
    }

    pub(super) fn remove_repository(&mut self, name: &str) {
        if self.busy() || !self.may_save {
            self.notify(Err("Wait for the current operation to finish".into()));
            return;
        }
        // Its mods can be loaded straight from the repository folder.
        let running = self.config.servers.iter().find(|server| {
            server.repository.eq_ignore_ascii_case(name)
                && matches!(
                    self.server_mgr.status(&server.name),
                    ServerStatus::Running { .. } | ServerStatus::Stopping
                )
        });
        if let Some(server) = running {
            self.notify(Err(format!("Stop {} first. It uses {name}", server.name)));
            return;
        }
        let place = match repo::put_away(&self.config, name) {
            Ok(place) => place,
            Err(error) => return self.notify(Err(error)),
        };
        // Servers keep their reference, so their checks report it.
        let saved = self.edit_scoped(scope::ALL, |config| {
            config
                .repos
                .retain(|repo| !repo.name.eq_ignore_ascii_case(name));
        });
        if !saved {
            // Saving already told why it failed.
            if let Err(error) = fs::rename(&place, self.config.paths.repos.join(name)) {
                self.notify(Err(format!(
                    "Could not save, and {name} is now in {} ({error})",
                    place.display()
                )));
            }
            return;
        }
        self.repo_form = RepoForm::default();
        self.server_form.reset();
        self.selected_repo.clear();
        self.repo_picks.remove(name);
        self.repo_diffs.remove(name);
        self.repo_checks.remove(name);
        self.rescan();
        self.notify(Ok(format!("Removed {name}. Kept in {}", place.display())));
    }

    pub(super) fn repo_status(&self, repo_name: &str) -> (String, Color32) {
        let info = self
            .scan
            .as_ref()
            .and_then(|scan| scan.repo_info.get(repo_name));
        let Some(info) = info else {
            return ("Reading…".into(), kit::SECONDARY);
        };
        if let Some(error) = &info.error {
            return (error.clone(), kit::DANGER);
        }
        let Some(meta) = &info.meta else {
            return ("Not published yet".into(), kit::SECONDARY);
        };
        let checking = self
            .repo_job
            .as_ref()
            .is_some_and(|job| job.running && job.repository == repo_name);
        let check = self
            .repo_checks
            .get(repo_name)
            .filter(|check| check.revision == meta.revision);
        let (word, color) = match check {
            _ if checking => ("  ·  checking files…", kit::SECONDARY),
            Some(check) if check.ok() => ("  ·  all files checked", kit::SECONDARY),
            Some(_) => ("  ·  the file check found a problem", kit::DANGER),
            None => ("", kit::SECONDARY),
        };
        let size = format_bytes(meta.total_bytes);
        (
            format!("Revision {} is live  ·  {size}{word}", meta.revision),
            color,
        )
    }

    fn export_repo(&mut self, repo_name: &str, bundle: bool) {
        self.flush_repo_form();
        let config = self.config.clone();
        let name = repo_name.to_owned();
        self.spawn(move |send| {
            let (title, kind, extension) = if bundle {
                ("Save unit bundle", "Stepoff unit bundle", "stepoff")
            } else {
                ("Save repository file", "Stepoff repository", AUTOCONFIG_EXT)
            };
            let dialog = rfd::FileDialog::new()
                .set_title(title)
                .set_file_name(format!("{name}.{extension}"))
                .add_filter(kind, &[extension]);
            if let Some(path) = dialog.save_file() {
                let result = if bundle {
                    repo::export_stepoff_bundle(&config, &name, Some(&name), &path)
                } else {
                    repo::export_sorepo(&config, &name, &path)
                };
                send(Event::ExportedFile(result.map(|()| path)));
            }
        });
    }

    pub(super) fn flush_repo_form(&mut self) {
        if self.repo_form.loaded_for.is_empty() {
            return;
        }
        let name = self.repo_form.loaded_for.clone();
        let base_url = self.repo_form.base_url.trim().to_owned();
        let mirrors: Vec<String> = self
            .repo_form
            .mirrors
            .lines()
            .map(|line| line.trim().to_owned())
            .filter(|line| !line.is_empty())
            .collect();
        let extra_local: Vec<String> = self
            .repo_form
            .extra_local
            .lines()
            .map(|line| line.trim().replace('\\', "/"))
            .filter(|line| !line.is_empty())
            .collect();
        let max_connections = self
            .repo_form
            .max_connections
            .trim()
            .parse::<u32>()
            .unwrap_or(6)
            .clamp(1, 32);
        let default_event = self.repo_form.default_event.trim().to_owned();
        let auth_kind = self.repo_form.auth_kind.trim().to_lowercase();
        let auth = if auth_kind.is_empty()
            || (self.repo_form.auth_user.trim().is_empty()
                && self.repo_form.auth_secret.trim().is_empty())
        {
            None
        } else if auth_kind == "bearer" {
            Some(RepoAuth {
                kind: "bearer".into(),
                username: String::new(),
                password: String::new(),
                token: self.repo_form.auth_secret.trim().to_owned(),
            })
        } else {
            Some(RepoAuth {
                kind: "basic".into(),
                username: self.repo_form.auth_user.trim().to_owned(),
                password: self.repo_form.auth_secret.trim().to_owned(),
                token: String::new(),
            })
        };
        let extra_params: Vec<String> = self
            .repo_form
            .launch_extra
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        let malloc = self.repo_form.launch_malloc.trim().to_owned();

        let current = self.config.repo_config(&name);
        let new_launch = LaunchOptions {
            extra_params,
            malloc,
            ..current.launch_options.clone()
        };
        if current.base_url != base_url
            || current.mirrors != mirrors
            || current.extra_local != extra_local
            || current.max_connections != max_connections
            || current.default_event != default_event
            || current.auth != auth
            || current.launch_options != new_launch
        {
            self.edit_scoped(scope::NONE, |config| {
                let entry = config.repo_config_mut(&name);
                entry.base_url = base_url;
                entry.mirrors = mirrors;
                entry.extra_local = extra_local;
                entry.max_connections = max_connections;
                entry.default_event = default_event;
                entry.auth = auth;
                entry.launch_options = new_launch;
            });
        }
    }

    fn repo_config_tab(&mut self, ui: &mut Ui, area: Rect, repo_name: &str, cfg: &RepoConfig) {
        let mut save_form = false;
        let mut add_server = false;
        let mut remove_server: Option<usize> = None;
        let mut toggle_launch: Option<usize> = None;
        let mut toggle_strip_auth = false;
        let caption = |ui: &Ui, x: f32, y: f32, w: f32, text: &str| {
            kit::text(
                ui,
                rect(x, y, w, 18.0),
                text,
                Font::Medium.id(11.5),
                kit::SECONDARY,
                Align::Min,
            );
        };

        kit::scroll(ui, list_area(area, 6.0), "repo-config", |ui| {
            let content = ui.available_rect_before_wrap();
            let x = content.left() + 20.0;
            let w = content.width() - 40.0;
            let mut y = content.top() + 8.0;

            caption(ui, x, y, w - 240.0, "Public address");
            save_form |= kit::input(
                ui,
                rect(x, y + 20.0, w - 240.0, 32.0),
                "Public address",
                &mut self.repo_form.base_url,
                "https://mods.example.org/Main",
                true,
            )
            .lost_focus();
            let ex = x + w - 228.0;
            caption(ui, ex, y, 228.0, "Event chosen at first");
            let picker = if cfg.events.is_empty() { 0.0 } else { 38.0 };
            save_form |= kit::input(
                ui,
                rect(ex, y + 20.0, 228.0 - picker, 32.0),
                "Default event",
                &mut self.repo_form.default_event,
                "None",
                false,
            )
            .lost_focus();
            if picker > 0.0
                && let Some(value) = kit::picker(
                    ui,
                    rect(x + w - 32.0, y + 20.0, 32.0, 32.0),
                    "Choose Default event",
                    cfg.events.iter().map(|e| e.name.as_str()),
                )
            {
                self.repo_form.default_event = value;
                save_form = true;
            }
            y += 66.0;

            let kinds = [
                ("", "Open to everyone", 130.0),
                ("basic", "Username and password", 164.0),
                ("bearer", "Access token", 106.0),
            ];
            let kind = kinds
                .iter()
                .position(|(kind, ..)| self.repo_form.auth_kind.eq_ignore_ascii_case(kind))
                .unwrap_or(1);
            if kit::fold(
                ui,
                rect(x, y, w, 34.0),
                "Who can download",
                kinds[kind].1,
                self.repo_form.open[0],
            ) {
                self.repo_form.open[0] = !self.repo_form.open[0];
            }
            y += 44.0;
            if self.repo_form.open[0] {
                let mut at = x;
                for (index, (value, label, width)) in kinds.into_iter().enumerate() {
                    if kit::tab(ui, rect(at, y, width, 30.0), label, None, index == kind) {
                        self.repo_form.auth_kind = value.into();
                        save_form = true;
                    }
                    at += width;
                }
                y += 40.0;
                if kind > 0 {
                    let half = (w - 12.0) / 2.0;
                    let mut left = x;
                    if kind == 1 {
                        caption(ui, left, y, half, "Username");
                        save_form |= kit::input(
                            ui,
                            rect(left, y + 20.0, half, 32.0),
                            "Auth user",
                            &mut self.repo_form.auth_user,
                            "",
                            true,
                        )
                        .lost_focus();
                        left += half + 12.0;
                    }
                    caption(
                        ui,
                        left,
                        y,
                        half,
                        if kind == 1 { "Password" } else { "Token" },
                    );
                    save_form |= kit::input(
                        ui,
                        rect(left, y + 20.0, half, 32.0),
                        "Auth secret",
                        &mut self.repo_form.auth_secret,
                        "",
                        true,
                    )
                    .lost_focus();
                    y += 62.0;
                }
                if kit::checkbox(
                    ui,
                    rect(x, y + 2.0, 15.0, 15.0),
                    "strip-auth-publish",
                    "Strip auth on publish",
                    cfg.strip_auth_on_publish,
                    true,
                ) {
                    toggle_strip_auth = true;
                }
                kit::text(
                    ui,
                    rect(x + 24.0, y, w - 24.0, 20.0),
                    "Leave these and server passwords out of the public files (.sorepo keeps them)",
                    Font::Regular.id(11.5),
                    kit::SECONDARY,
                    Align::Min,
                );
                y += 34.0;
            }

            if kit::fold(
                ui,
                rect(x, y, w, 34.0),
                "Game servers in Stepoff",
                &kit::count(cfg.servers.len(), "server"),
                self.repo_form.open[1],
            ) {
                self.repo_form.open[1] = !self.repo_form.open[1];
            }
            y += 44.0;
            if self.repo_form.open[1] {
                let mut sy = y;
                for (idx, srv) in cfg.servers.iter().enumerate() {
                    let row = rect(x, sy, w, 28.0);
                    kit::fill(ui, row, kit::CANVAS);
                    let ev = if srv.event.is_empty() {
                        String::new()
                    } else {
                        format!(" · {}", srv.event)
                    };
                    let ts = if srv.teamspeak_url.is_empty() {
                        ""
                    } else {
                        " · TS3"
                    };
                    let label = format!("{} ({}:{}){ev}{ts}", srv.name, srv.host, srv.port);
                    kit::text(
                        ui,
                        rect(row.left() + 8.0, row.top(), row.width() - 36.0, 28.0),
                        &label,
                        Font::Mono.id(10.5),
                        kit::TEXT,
                        Align::Min,
                    );
                    if kit::icon_button("trash", "Remove server")
                        .salt(idx)
                        .show(ui, rect(row.right() - 26.0, row.top() + 2.0, 24.0, 24.0))
                        .clicked()
                    {
                        remove_server = Some(idx);
                    }
                    sy += 32.0;
                }
                let field_w = (w - 10.0) / 2.0;
                kit::input(
                    ui,
                    rect(x, sy, field_w, 28.0),
                    "Server name",
                    &mut self.repo_form.new_server_name,
                    "Name",
                    false,
                );
                kit::input(
                    ui,
                    rect(x + field_w + 10.0, sy, field_w, 28.0),
                    "Server host",
                    &mut self.repo_form.new_server_host,
                    "Host / IP",
                    true,
                );
                sy += 34.0;
                kit::input(
                    ui,
                    rect(x, sy, 62.0, 28.0),
                    "Port",
                    &mut self.repo_form.new_server_port,
                    "2302",
                    true,
                );
                kit::input(
                    ui,
                    rect(x + 68.0, sy, (w - 74.0) / 2.0, 28.0),
                    "Password",
                    &mut self.repo_form.new_server_pass,
                    "Password",
                    false,
                );
                kit::input(
                    ui,
                    rect(
                        x + 74.0 + (w - 74.0) / 2.0,
                        sy,
                        (w - 74.0) / 2.0 - if cfg.events.is_empty() { 0.0 } else { 32.0 },
                        28.0,
                    ),
                    "Bound event",
                    &mut self.repo_form.new_server_event,
                    "Event",
                    false,
                );
                if !cfg.events.is_empty()
                    && let Some(event) = kit::picker(
                        ui,
                        rect(x + w - 28.0, sy, 28.0, 28.0),
                        "Choose bound event",
                        cfg.events.iter().map(|event| event.name.as_str()),
                    )
                {
                    self.repo_form.new_server_event = event;
                }
                sy += 34.0;
                kit::input(
                    ui,
                    rect(x, sy, w - 70.0, 28.0),
                    "TeamSpeak URL",
                    &mut self.repo_form.new_server_ts3,
                    "ts3server://ts.example.org (optional)",
                    true,
                );
                if kit::button("Add")
                    .icon("plus")
                    .size(11.0)
                    .enabled(
                        !self.repo_form.new_server_name.trim().is_empty()
                            && !self.repo_form.new_server_host.trim().is_empty(),
                    )
                    .show(ui, rect(x + w - 64.0, sy, 64.0, 28.0))
                    .clicked()
                {
                    add_server = true;
                }
                y = sy + 42.0;
            }

            if kit::fold(
                ui,
                rect(x, y, w, 34.0),
                "Advanced",
                "Mirrors, launch options, connections",
                self.repo_form.open[2],
            ) {
                self.repo_form.open[2] = !self.repo_form.open[2];
            }
            y += 44.0;
            if self.repo_form.open[2] {
                caption(ui, x, y, w - 250.0, "Launch options for players");
                save_form |= kit::input(
                    ui,
                    rect(x, y + 20.0, w - 250.0, 32.0),
                    "Client params",
                    &mut self.repo_form.launch_extra,
                    "-noSplash -skipIntro",
                    true,
                )
                .lost_focus();
                caption(ui, x + w - 240.0, y, 115.0, "Memory allocator");
                save_form |= kit::input(
                    ui,
                    rect(x + w - 240.0, y + 20.0, 115.0, 32.0),
                    "Malloc",
                    &mut self.repo_form.launch_malloc,
                    "Default",
                    true,
                )
                .lost_focus();
                caption(ui, x + w - 115.0, y, 115.0, "Connections");
                save_form |= kit::input(
                    ui,
                    rect(x + w - 115.0, y + 20.0, 115.0, 32.0),
                    "Max connections",
                    &mut self.repo_form.max_connections,
                    "6",
                    true,
                )
                .lost_focus();
                y += 62.0;
                let lo = &cfg.launch_options;
                for (idx, (lbl, on)) in [
                    ("Hyper-threading", lo.enable_ht),
                    ("Large memory pages", lo.huge_pages),
                    ("File patching", lo.file_patching),
                ]
                .into_iter()
                .enumerate()
                {
                    let cx = x + idx as f32 * 160.0;
                    let at = rect(cx, y + 2.0, 15.0, 15.0);
                    if kit::checkbox(ui, at, ("rlo", idx), lbl, on, true) {
                        toggle_launch = Some(idx);
                    }
                    kit::text(
                        ui,
                        rect(cx + 24.0, y, 130.0, 20.0),
                        lbl,
                        Font::Medium.id(11.5),
                        kit::TEXT,
                        Align::Min,
                    );
                }
                y += 34.0;
                let half = (w - 16.0) / 2.0;
                caption(ui, x, y, half, "Mirrors, one address per line");
                save_form |= multiline_box(
                    ui,
                    rect(x, y + 20.0, half, 72.0),
                    "repo-mirrors",
                    &mut self.repo_form.mirrors,
                    "https://mirror.example.org/Main",
                );
                caption(ui, x + half + 16.0, y, half, "Folders Stepoff leaves alone");
                save_form |= multiline_box(
                    ui,
                    rect(x + half + 16.0, y + 20.0, half, 72.0),
                    "repo-extra-local",
                    &mut self.repo_form.extra_local,
                    "userconfig",
                );
                y += 102.0;
            }
            ui.expand_to_include_y(y + 4.0);
        });

        let sig_foot = if self.config.paths.repo_key.as_os_str().is_empty() {
            "Not signed. Optional, under Settings"
        } else {
            "Signed with the key from Settings"
        };
        pane_foot(
            ui,
            area,
            "Saved automatically. Players get changes with the next release",
            sig_foot,
        );

        if save_form {
            self.flush_repo_form();
        }
        if toggle_strip_auth {
            let name = repo_name.to_owned();
            self.edit_scoped(scope::NONE, |config| {
                let entry = config.repo_config_mut(&name);
                entry.strip_auth_on_publish = !entry.strip_auth_on_publish;
            });
        }
        if let Some(idx) = toggle_launch {
            let name = repo_name.to_owned();
            self.edit_scoped(scope::NONE, |config| {
                let lo = &mut config.repo_config_mut(&name).launch_options;
                match idx {
                    0 => lo.enable_ht = !lo.enable_ht,
                    1 => lo.huge_pages = !lo.huge_pages,
                    _ => lo.file_patching = !lo.file_patching,
                }
            });
        }
        if add_server {
            let port = self
                .repo_form
                .new_server_port
                .trim()
                .parse::<u16>()
                .unwrap_or(2302);
            let entry = ServerEntry {
                name: self.repo_form.new_server_name.trim().to_owned(),
                host: self.repo_form.new_server_host.trim().to_owned(),
                port,
                password: self.repo_form.new_server_pass.trim().to_owned(),
                event: self.repo_form.new_server_event.trim().to_owned(),
                teamspeak_url: self.repo_form.new_server_ts3.trim().to_owned(),
            };
            let name = repo_name.to_owned();
            if self.edit_scoped(scope::NONE, |config| {
                config.repo_config_mut(&name).servers.push(entry)
            }) {
                self.repo_form.new_server_name.clear();
                self.repo_form.new_server_host.clear();
                self.repo_form.new_server_pass.clear();
                self.repo_form.new_server_event.clear();
                self.repo_form.new_server_ts3.clear();
                self.repo_form.new_server_port = "2302".into();
            }
        }
        if let Some(idx) = remove_server {
            self.dialog = Some(Dialog::Confirm(Action::RemoveFavorite(
                repo_name.to_owned(),
                idx,
            )));
        }
    }

    fn repo_groups_tab(&mut self, ui: &mut Ui, area: Rect, repo_name: &str, cfg: &RepoConfig) {
        subtitle(ui, area, "Groups of mods to reuse in events", 290.0);
        if kit::button("Back to events")
            .size(11.0)
            .show(
                ui,
                rect(area.right() - 286.0, area.top() + 8.0, 116.0, 28.0),
            )
            .clicked()
        {
            self.repo_tab = 1;
        }
        let mut add_group = false;
        let mut delete_group = false;
        let mut save_group = false;
        let mut toggle_mod: Option<String> = None;

        if kit::button("New Group")
            .icon("plus")
            .size(11.0)
            .show(
                ui,
                rect(area.right() - 122.0, area.top() + 8.0, 106.0, 28.0),
            )
            .clicked()
        {
            add_group = true;
        }
        if !cfg.addon_groups.is_empty()
            && kit::icon_button("trash", "Remove group")
                .show(ui, rect(area.right() - 162.0, area.top() + 8.0, 32.0, 28.0))
                .clicked()
        {
            delete_group = true;
        }

        let inner = list_area(area, 48.0);
        if cfg.addon_groups.is_empty() {
            empty(
                ui,
                inner,
                "No groups yet. They help when several events share the same mods.",
                kit::SECONDARY,
            );
        } else {
            self.selected_group = self.selected_group.min(cfg.addon_groups.len() - 1);
            let active = &cfg.addon_groups[self.selected_group];
            self.repo_form
                .sync_group(repo_name, self.selected_group, Some(active));

            let gy = area.top() + 50.0;
            if let Some(index) = selector_tabs(
                ui,
                rect(area.left() + 16.0, gy, area.width() - 32.0, 34.0),
                "group-tabs",
                cfg.addon_groups.iter().map(|entry| entry.name.as_str()),
                self.selected_group,
            ) {
                self.selected_group = index;
                self.repo_form.loaded_group = None;
            }

            let fx = area.left() + 16.0;
            let fw = area.width() - 32.0;
            let fy = gy + 38.0;
            let half = (fw - 12.0) / 2.0;
            save_group |= kit::input(
                ui,
                rect(fx, fy, half, 30.0),
                "Group name",
                &mut self.repo_form.group_name,
                "Group name (e.g. Core)",
                false,
            )
            .lost_focus();
            save_group |= kit::input(
                ui,
                rect(fx + half + 12.0, fy, half, 30.0),
                "Group description",
                &mut self.repo_form.group_desc,
                "Description",
                false,
            )
            .lost_focus();

            let mut mods = self.offered_mods(repo_name);
            // Mods that were unlinked stay in the lists until someone takes them out.
            let known = mods.len();
            if self.scan.is_some() {
                for name in &active.mods {
                    if !mods.contains(name) {
                        mods.push(name.clone());
                    }
                }
            }
            let mods_rect = Rect::from_min_max(
                pos2(area.left(), fy + 40.0),
                pos2(area.right(), area.bottom() - 38.0),
            );
            if mods.is_empty() {
                empty(
                    ui,
                    mods_rect,
                    "Tick mods under Contents first",
                    kit::SECONDARY,
                );
            } else {
                kit::scroll(ui, mods_rect, "group-mods", |ui| {
                    for (idx, mod_name) in mods.iter().enumerate() {
                        let (row, response) = kit::row(ui, 34.0, Sense::click());
                        kit::row_background(ui, row, false, false, response.hovered());
                        let on = active.mods.contains(mod_name);
                        let flipped = kit::checkbox(
                            ui,
                            kit::inset(row, 20.0, 15.0, 15.0),
                            ("grpmod", idx),
                            mod_name,
                            on,
                            true,
                        );
                        let gone = idx >= known;
                        let label = if gone {
                            format!("{mod_name}  (not in this repository)")
                        } else {
                            mod_name.clone()
                        };
                        kit::text(
                            ui,
                            kit::inset(row, 44.0, row.width() - 64.0, 34.0),
                            &label,
                            Font::Medium.id(12.0),
                            match (gone, on) {
                                (true, _) => kit::DANGER,
                                (_, true) => kit::TEXT,
                                _ => kit::MUTED,
                            },
                            Align::Min,
                        );
                        if flipped || response.clicked() {
                            toggle_mod = Some(mod_name.clone());
                        }
                    }
                });
            }
        }

        pane_foot(
            ui,
            area,
            "Mods in a group are required in every event that uses it",
            "",
        );

        let name = repo_name.to_owned();
        if add_group {
            let count = cfg.addon_groups.len() + 1;
            let grp = AddonGroup {
                name: format!("Group {count}"),
                ..Default::default()
            };
            if self.edit_scoped(scope::SERVERS, |config| {
                config.repo_config_mut(&name).addon_groups.push(grp)
            }) {
                self.selected_group = count - 1;
                self.repo_form.loaded_group = None;
            }
        }
        if delete_group {
            self.dialog = Some(Dialog::Confirm(Action::RemoveGroup(
                name.clone(),
                self.selected_group,
            )));
        }
        if save_group {
            let idx = self.selected_group;
            let new_name = self.repo_form.group_name.trim().to_owned();
            let new_desc = self.repo_form.group_desc.trim().to_owned();
            if !new_name.is_empty() {
                let mut renamed = Ok(());
                self.edit_scoped(scope::SERVERS, |config| {
                    // Events refer to groups by name and follow along.
                    renamed = config.rename_group(&name, idx, &new_name);
                    if let Some(grp) = config.repo_config_mut(&name).addon_groups.get_mut(idx) {
                        grp.description = new_desc;
                    }
                });
                if let Err(error) = renamed {
                    self.notify(Err(error));
                    self.repo_form.loaded_group = None;
                }
            }
        }
        if let Some(mod_name) = toggle_mod {
            let idx = self.selected_group;
            self.edit_scoped(scope::SERVERS, |config| {
                if let Some(grp) = config.repo_config_mut(&name).addon_groups.get_mut(idx) {
                    if let Some(pos) = grp.mods.iter().position(|m| m == &mod_name) {
                        grp.mods.remove(pos);
                    } else {
                        grp.mods.push(mod_name);
                        grp.mods.sort();
                    }
                }
            });
        }
    }

    fn repo_events_tab(&mut self, ui: &mut Ui, area: Rect, repo_name: &str, cfg: &RepoConfig) {
        let event_summary = if let Some(active) = cfg.events.get(self.selected_event) {
            let req_mods = cfg.resolve_event_mods(&active.name, false);
            let all_def = cfg.resolve_event_mods(&active.name, true);
            let sizes = self
                .scan
                .as_ref()
                .and_then(|s| s.repo_info.get(repo_name))
                .map(|i| &i.mod_sizes);
            let req_bytes: u64 =
                sizes.map_or(0, |map| req_mods.iter().filter_map(|m| map.get(m)).sum());
            let def_bytes: u64 =
                sizes.map_or(0, |map| all_def.iter().filter_map(|m| map.get(m)).sum());
            let size_text = if def_bytes > 0 {
                if def_bytes > req_bytes {
                    format!(
                        " · {} + {}",
                        format_bytes(req_bytes),
                        format_bytes(def_bytes - req_bytes)
                    )
                } else {
                    format!(" · {}", format_bytes(req_bytes))
                }
            } else {
                String::new()
            };
            format!(
                "{} required, {} on by default{size_text}",
                req_mods.len(),
                all_def.len().saturating_sub(req_mods.len())
            )
        } else {
            kit::count(cfg.events.len(), "event")
        };
        subtitle(ui, area, &event_summary, 250.0);
        if kit::button("Groups")
            .size(11.0)
            .show(ui, rect(area.right() - 244.0, area.top() + 8.0, 74.0, 28.0))
            .on_hover_text("Sets of mods that several events share")
            .clicked()
        {
            self.repo_tab = GROUPS;
        }

        let mut add_event = false;
        let mut delete_event = false;
        let mut save_event = false;
        let mut toggle_default = false;
        let mut toggle_group: Option<String> = None;
        let mut set_mod_role: Option<(String, u8)> = None;

        if kit::button("New Event")
            .icon("plus")
            .size(11.0)
            .show(
                ui,
                rect(area.right() - 122.0, area.top() + 8.0, 106.0, 28.0),
            )
            .clicked()
        {
            add_event = true;
        }
        if !cfg.events.is_empty()
            && kit::icon_button("trash", "Remove event")
                .show(ui, rect(area.right() - 162.0, area.top() + 8.0, 32.0, 28.0))
                .clicked()
        {
            delete_event = true;
        }

        let inner = list_area(area, 48.0);
        if cfg.events.is_empty() {
            empty(
                ui,
                inner,
                "No events yet. An event says which mods a game night needs, and which are optional.",
                kit::SECONDARY,
            );
        } else {
            self.selected_event = self.selected_event.min(cfg.events.len() - 1);
            let active = &cfg.events[self.selected_event];
            self.repo_form
                .sync_event(repo_name, self.selected_event, Some(active));

            // Event selector strip
            let ey = area.top() + 50.0;
            if let Some(index) = selector_tabs(
                ui,
                rect(area.left() + 16.0, ey, area.width() - 32.0, 34.0),
                "event-tabs",
                cfg.events.iter().map(|entry| entry.name.as_str()),
                self.selected_event,
            ) {
                self.selected_event = index;
                self.repo_form.loaded_event = None;
            }

            // Event metadata fields + Default Event checkbox
            let fx = area.left() + 16.0;
            let fw = area.width() - 32.0;
            let fy = ey + 38.0;
            let col = (fw - 134.0) / 3.0;
            save_event |= kit::input(
                ui,
                rect(fx, fy, col, 30.0),
                "Event name",
                &mut self.repo_form.event_name,
                "Event name",
                false,
            )
            .lost_focus();
            save_event |= kit::input(
                ui,
                rect(fx + col + 10.0, fy, col, 30.0),
                "Event description",
                &mut self.repo_form.event_desc,
                "Description",
                false,
            )
            .lost_focus();
            let srv_x = fx + (col + 10.0) * 2.0;
            let srv_w = if cfg.servers.is_empty() {
                col
            } else {
                col - 48.0
            };
            save_event |= kit::input(
                ui,
                rect(srv_x, fy, srv_w, 30.0),
                "Event server",
                &mut self.repo_form.event_server,
                "Favorite server",
                false,
            )
            .lost_focus();
            if !cfg.servers.is_empty()
                && let Some(value) = kit::picker(
                    ui,
                    rect(srv_x + srv_w + 4.0, fy, 44.0, 30.0),
                    "Choose Favorite server",
                    cfg.servers.iter().map(|e| e.name.as_str()),
                )
            {
                self.repo_form.event_server = value;
                save_event = true;
            }
            let is_default = cfg.default_event.eq_ignore_ascii_case(&active.name);
            let def_x = fx + fw - 106.0;
            if kit::checkbox(
                ui,
                rect(def_x, fy + 7.0, 15.0, 15.0),
                "default-event",
                "Default",
                is_default,
                true,
            ) {
                toggle_default = true;
            }
            kit::text(
                ui,
                rect(def_x + 22.0, fy, 84.0, 30.0),
                "Default",
                Font::Medium.id(11.5),
                if is_default {
                    kit::ACCENT
                } else {
                    kit::SECONDARY
                },
                Align::Min,
            );

            // Included Addon Groups strip (if groups exist)
            let mut list_top = fy + 40.0;
            let gone: Vec<&String> = active
                .groups
                .iter()
                .filter(|name| !cfg.addon_groups.iter().any(|group| group.name == **name))
                .collect();
            if !cfg.addon_groups.is_empty() || !gone.is_empty() {
                kit::text(
                    ui,
                    rect(fx, list_top, 100.0, 26.0),
                    "Groups:",
                    Font::Medium.id(11.0),
                    kit::SECONDARY,
                    Align::Min,
                );
                selector_strip(
                    ui,
                    rect(fx + 98.0, list_top, fw - 98.0, 30.0),
                    "event-groups",
                    |ui| {
                        for (gidx, grp) in cfg.addon_groups.iter().enumerate() {
                            let included = active.groups.contains(&grp.name);
                            let width = ui.fonts(|f| {
                                f.layout_no_wrap(grp.name.clone(), Font::Semi.id(11.0), kit::TEXT)
                                    .size()
                                    .x
                            });
                            let (_, button) =
                                ui.allocate_space(vec2((width + 22.0).clamp(64.0, 200.0), 24.0));
                            let btn = kit::button(&grp.name).size(10.5).salt(("evgrp", gidx));
                            let btn = if included { btn.primary() } else { btn };
                            if btn.show(ui, button).clicked() {
                                toggle_group = Some(grp.name.clone());
                            }
                        }
                        for name in gone {
                            let (_, button) = ui.allocate_space(vec2(180.0, 24.0));
                            if kit::button(&format!("{name} (gone)"))
                                .size(10.5)
                                .danger()
                                .show(ui, button)
                                .on_hover_text("This group no longer exists. Click to remove it")
                                .clicked()
                            {
                                toggle_group = Some(name.clone());
                            }
                        }
                    },
                );
                list_top += 34.0;
            }

            // Mod list with 4 states: Off / Required / Default ON / Optional
            let mut mods = self.offered_mods(repo_name);
            // Mods that were unlinked stay in the lists until someone takes them out.
            let known = mods.len();
            if self.scan.is_some() {
                for name in active
                    .required
                    .iter()
                    .chain(&active.optional_default_on)
                    .chain(&active.optional)
                {
                    if !mods.contains(name) {
                        mods.push(name.clone());
                    }
                }
            }
            let mods_rect = Rect::from_min_max(
                pos2(area.left(), list_top),
                pos2(area.right(), area.bottom() - 38.0),
            );
            if mods.is_empty() {
                empty(
                    ui,
                    mods_rect,
                    "Tick mods under Contents first",
                    kit::SECONDARY,
                );
            } else {
                kit::scroll(ui, mods_rect, "event-mods", |ui| {
                    for (idx, mod_name) in mods.iter().enumerate() {
                        let (row, _) = kit::row(ui, 34.0, Sense::hover());
                        kit::row_background(ui, row, false, false, ui.rect_contains_pointer(row));
                        let in_group = active.groups.iter().any(|gname| {
                            cfg.addon_groups
                                .iter()
                                .find(|g| g.name == *gname)
                                .is_some_and(|g| g.mods.contains(mod_name))
                        });
                        let role = if active.required.contains(mod_name) {
                            1u8
                        } else if active.optional_default_on.contains(mod_name) {
                            2u8
                        } else if active.optional.contains(mod_name) {
                            3u8
                        } else {
                            0u8
                        };
                        let gone = idx >= known;
                        let text_color = if gone {
                            kit::DANGER
                        } else if in_group || role == 1 {
                            kit::TEXT
                        } else if role == 2 {
                            kit::ACCENT
                        } else if role == 3 {
                            kit::SECONDARY
                        } else {
                            kit::MUTED
                        };
                        let label = if gone {
                            format!("{mod_name}  (not in this repository)")
                        } else if in_group {
                            format!("{mod_name}  (via group)")
                        } else {
                            mod_name.clone()
                        };
                        kit::text(
                            ui,
                            kit::inset(row, 20.0, row.width() - 340.0, 34.0),
                            &label,
                            Font::Medium.id(12.0),
                            text_color,
                            Align::Min,
                        );
                        for (state, text, offset, bw) in [
                            (0u8, "Off", 252.0, 50.0),
                            (1u8, "Required", 180.0, 68.0),
                            (2u8, "Default ON", 92.0, 84.0),
                            (3u8, "Optional", 16.0, 72.0),
                        ] {
                            let btn = kit::button(text).size(10.5).salt((idx, state));
                            let btn = if role == state { btn.primary() } else { btn };
                            if btn
                                .show(ui, kit::inset_right(row, offset, bw, 24.0))
                                .clicked()
                                && role != state
                            {
                                set_mod_role = Some((mod_name.clone(), state));
                            }
                        }
                    }
                });
            }
        }

        pane_foot(
            ui,
            area,
            "Players can turn off mods marked Default ON, but not Required ones",
            "",
        );

        let name = repo_name.to_owned();
        if add_event {
            let count = cfg.events.len() + 1;
            let event = RepoEvent {
                name: format!("Event {count}"),
                ..Default::default()
            };
            if self.edit_scoped(scope::SERVERS, |config| {
                config.repo_config_mut(&name).events.push(event)
            }) {
                self.selected_event = count - 1;
                self.repo_form.loaded_event = None;
            }
        }
        if delete_event {
            self.dialog = Some(Dialog::Confirm(Action::RemoveEvent(
                name.clone(),
                self.selected_event,
            )));
        }
        if save_event {
            let idx = self.selected_event;
            let new_name = self.repo_form.event_name.trim().to_owned();
            let new_desc = self.repo_form.event_desc.trim().to_owned();
            let new_srv = self.repo_form.event_server.trim().to_owned();
            if !new_name.is_empty() {
                let mut renamed = Ok(());
                self.edit_scoped(scope::SERVERS, |config| {
                    // The default event, favorite servers and server profiles follow along.
                    renamed = config.rename_event(&name, idx, &new_name);
                    if let Some(ev) = config.repo_config_mut(&name).events.get_mut(idx) {
                        ev.description = new_desc;
                        ev.server = new_srv;
                    }
                });
                // These forms still hold the old name and would write it back.
                self.repo_form.default_event = self.config.repo_config(&name).default_event;
                self.server_form.reset();
                if let Err(error) = renamed {
                    self.notify(Err(error));
                    self.repo_form.loaded_event = None;
                }
            }
        }
        if toggle_default {
            let active_name = cfg
                .events
                .get(self.selected_event)
                .map(|ev| ev.name.clone())
                .unwrap_or_default();
            let was = cfg.default_event.eq_ignore_ascii_case(&active_name);
            let next = if was { String::new() } else { active_name };
            if self.edit_scoped(scope::NONE, |config| {
                config.repo_config_mut(&name).default_event = next.clone()
            }) {
                self.repo_form.default_event = next;
            }
        }
        if let Some(group_name) = toggle_group {
            let idx = self.selected_event;
            self.edit_scoped(scope::SERVERS, |config| {
                if let Some(ev) = config.repo_config_mut(&name).events.get_mut(idx) {
                    if let Some(pos) = ev.groups.iter().position(|g| g == &group_name) {
                        ev.groups.remove(pos);
                    } else {
                        ev.groups.push(group_name);
                        ev.groups.sort();
                    }
                }
            });
        }
        if let Some((mod_name, role)) = set_mod_role {
            let idx = self.selected_event;
            self.edit_scoped(scope::SERVERS, |config| {
                if let Some(ev) = config.repo_config_mut(&name).events.get_mut(idx) {
                    ev.required.retain(|m| m != &mod_name);
                    ev.optional_default_on.retain(|m| m != &mod_name);
                    ev.optional.retain(|m| m != &mod_name);
                    match role {
                        1 => {
                            ev.required.push(mod_name);
                            ev.required.sort();
                        }
                        2 => {
                            ev.optional_default_on.push(mod_name);
                            ev.optional_default_on.sort();
                        }
                        3 => {
                            ev.optional.push(mod_name);
                            ev.optional.sort();
                        }
                        _ => {}
                    }
                }
            });
        }
    }

    fn repo_changelogs_tab(&mut self, ui: &mut Ui, area: Rect, repo_name: &str) {
        let changelogs = self
            .scan
            .as_ref()
            .and_then(|scan| scan.repo_info.get(repo_name))
            .map(|info| info.changelogs.clone())
            .unwrap_or_default();
        let rows = list_area(area, 6.0);
        if changelogs.is_empty() {
            empty(
                ui,
                rows,
                "Every release is listed here, with its note and changes",
                kit::SECONDARY,
            );
        } else {
            kit::scroll(ui, rows, "repo-changelogs", |ui| {
                for entry in &changelogs {
                    let (row, response) = kit::row(ui, 62.0, Sense::hover());
                    kit::row_background(ui, row, false, false, response.hovered());
                    let title = if entry.note.is_empty() {
                        format!("Revision {}  ·  {}", entry.revision, entry.built_at)
                    } else {
                        format!(
                            "Revision {}  ·  {}  —  {}",
                            entry.revision, entry.built_at, entry.note
                        )
                    };
                    kit::text(
                        ui,
                        rect(
                            row.left() + 20.0,
                            row.top() + 10.0,
                            row.width() - 196.0,
                            20.0,
                        ),
                        &title,
                        Font::Semi.id(12.0),
                        kit::TEXT,
                        Align::Min,
                    );
                    let mut parts = Vec::new();
                    if !entry.added_mods.is_empty() {
                        parts.push(format!("+{}", entry.added_mods.join(", ")));
                    }
                    if !entry.updated_mods.is_empty() {
                        parts.push(format!("~{}", entry.updated_mods.join(", ")));
                    }
                    if !entry.removed_mods.is_empty() {
                        parts.push(format!("-{}", entry.removed_mods.join(", ")));
                    }
                    let mod_summary = if parts.is_empty() {
                        "No mod changes".into()
                    } else {
                        parts.join("  ·  ")
                    };
                    kit::text(
                        ui,
                        rect(
                            row.left() + 20.0,
                            row.top() + 32.0,
                            row.width() - 196.0,
                            18.0,
                        ),
                        &mod_summary,
                        Font::Regular.id(11.0),
                        kit::SECONDARY,
                        Align::Min,
                    );
                    let stats = format!(
                        "+{} ~{} -{} files",
                        entry.added_files, entry.updated_files, entry.removed_files
                    );
                    kit::text(
                        ui,
                        kit::inset_right(row, 16.0, 150.0, 62.0),
                        &stats,
                        Font::Mono.id(10.5),
                        kit::MUTED,
                        Align::Max,
                    );
                }
            });
        }
        pane_foot(
            ui,
            area,
            &format!("{repo_name}/{META_DIR}/changelogs.json"),
            "",
        );
    }
}
