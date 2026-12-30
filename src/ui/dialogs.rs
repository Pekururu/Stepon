//! Dialogs: editing a mod, naming a modset, missing sources and confirmations.

use std::{collections::BTreeSet, fs};

use eframe::egui::{self, Align, Context, Rect, Ui, ViewportCommand, vec2};

use super::{
    App, Screen,
    browse::{BrowseForm, folder_name},
    contents::Change,
    format_bytes,
    kit::{self, Font, rect},
    repos, scope, screens,
};
use crate::{
    config::{Config, Copy, Link, Mod, Modset, Output, workshop_id},
    depends,
    engine::Leftover,
    release, server,
};

pub enum Dialog {
    Mod(ModForm),
    Browse(BrowseForm),
    Modset(String),
    NewRepo(String),
    Link(LinkForm),
    Release(ReleaseForm),
    QuitWithServers(usize),
    Missing {
        modset: String,
        only: Option<String>,
    },
    Confirm(Action),
}

pub struct LinkForm {
    pub name: String,
    pub target: String,
    pub error: Option<String>,
}

pub struct ReleaseForm {
    pub repository: String,
    /// Name, whether to build it, and whether a release needs that build.
    pub modsets: Vec<(String, bool, bool)>,
    pub update: bool,
    /// Why SteamCMD or the server keys can't be used, or nothing.
    pub no_update: &'static str,
    pub no_keys: &'static str,
    pub sync_keys: bool,
    pub retire: bool,
    pub skip_missing: bool,
}

pub enum Action {
    RemoveModset(String),
    RemoveMod(usize, usize, usize),
    RemoveLink(usize),
    CleanBackups(u64),
    Restore(String),
    Unlink(String, String),
    RemoveKeys,
    StopServer(String, u8),
    RestartServer(String, u8),
    RemoveServer(String),
    RemoveRepository(String),
    RemoveGroup(String, usize),
    RemoveEvent(String, usize),
    RemoveFavorite(String, usize),
    Retire(Vec<Leftover>),
}

pub struct ModForm {
    modset: usize,
    /// Output and index of the mod being edited; `None` adds one.
    place: Option<(usize, usize)>,
    folder: String,
    item: Mod,
    exclude: String,
    advanced: bool,
    error: Option<String>,
}

/// A whole mod in a folder of its own, as opposed to one merged into a pack.
fn stands_alone(item: &Mod) -> bool {
    item.copy == Copy::Mod && item.into.is_empty()
}

impl ModForm {
    pub fn new(index: usize, modset: &Modset, sign: bool) -> Self {
        Self {
            modset: index,
            place: None,
            folder: modset.outputs.first().map_or_else(
                || format!("@{}", modset.name),
                |output| output.folder.clone(),
            ),
            item: Mod {
                name: String::new(),
                source: String::new(),
                // PBOs that aren't signed again need the author's signatures beside them.
                copy: if sign { Copy::Pbos } else { Copy::Addons },
                into: String::new(),
                sign,
                group: String::new(),
                enabled: true,
                exclude: Vec::new(),
            },
            exclude: String::new(),
            advanced: false,
            error: None,
        }
    }

    pub fn workshop(index: usize, m: &Modset, id: &str, title: &str) -> Self {
        let mut f = Self::new(index, m, false);
        f.item.name = title.into();
        f.item.source = id.into();
        f.item.sign = false;
        f.item.copy = Copy::Addons;
        f.folder = format!("@{id}");
        f
    }
    pub fn edit(modset: usize, output: usize, index: usize, from: &Modset) -> Self {
        let item = from.outputs[output].mods[index].clone();
        let custom = !item.into.is_empty() || !item.group.is_empty() || !item.exclude.is_empty();
        Self {
            advanced: custom,
            modset,
            place: Some((output, index)),
            folder: from.outputs[output].folder.clone(),
            exclude: item.exclude.join("\n"),
            item,
            error: None,
        }
    }

    fn finish(&self) -> Result<(String, Mod), String> {
        let mut item = self.item.clone();
        for text in [
            &mut item.name,
            &mut item.source,
            &mut item.into,
            &mut item.group,
        ] {
            *text = text.trim().to_owned();
        }
        // A pasted Workshop address works too.
        if let Some((_, id)) = item.source.split_once("?id=") {
            item.source = id.chars().take_while(char::is_ascii_digit).collect();
        }
        item.exclude = self
            .exclude
            .lines()
            .map(|line| line.trim().to_owned())
            .filter(|line| !line.is_empty())
            .collect();
        if item.name.is_empty() {
            return Err("Give the mod a name".into());
        }
        if item.source.is_empty() {
            return Err("Enter a Workshop ID or folder".into());
        }
        if item
            .exclude
            .iter()
            .any(|pattern| pattern.chars().all(|c| "*.".contains(c)))
        {
            return Err("An exclusion would leave out everything".into());
        }
        let mut folder = self.folder.trim().to_owned();
        if folder.is_empty() && stands_alone(&item) {
            folder = folder_name(&item.name);
        }
        Ok((folder, item))
    }

    /// A mod of its own can't share its folder: a build replaces that folder as a whole.
    fn conflict(&self, config: &Config, folder: &str, item: &Mod) -> Option<String> {
        let modset = config.modsets.get(self.modset)?;
        let (o, output) = modset
            .outputs
            .iter()
            .enumerate()
            .find(|(_, output)| output.folder.eq_ignore_ascii_case(folder))?;
        let mut others = output
            .mods
            .iter()
            .enumerate()
            .filter(|(index, _)| self.place != Some((o, *index)))
            .map(|(_, other)| other);
        let clash = if stands_alone(item) {
            others.next()
        } else {
            others.find(|other| stands_alone(other))
        };
        clash.map(|other| format!("{folder} holds {}. Choose another folder", other.name))
    }
}

pub(super) fn label(ui: &Ui, x: f32, y: f32, text: &str) {
    kit::text(
        ui,
        rect(x, y, 280.0, 18.0),
        text,
        Font::Medium.id(11.5),
        kit::SECONDARY,
        Align::Min,
    );
}

pub(super) fn title(ui: &Ui, area: Rect, title: &str, detail: &str) {
    let x = area.left() + 28.0;
    let width = area.width() - 56.0;
    kit::text(
        ui,
        rect(x, area.top() + 22.0, width, 26.0),
        title,
        Font::Bold.id(18.0),
        kit::TEXT,
        Align::Min,
    );
    kit::paragraph(
        ui,
        rect(x, area.top() + 50.0, width, 30.0),
        detail,
        Font::Regular.id(11.5),
        kit::SECONDARY,
        Align::Min,
    );
}

/// Cancel and the accepting button, bottom right.
pub(super) fn answer(ui: &Ui, area: Rect, accept: &str, enabled: bool) -> (bool, bool) {
    let y = area.bottom() - 54.0;
    let accepted = kit::button(accept)
        .primary()
        .enabled(enabled)
        .show(ui, rect(area.right() - 168.0, y, 140.0, 34.0))
        .clicked();
    let cancelled = kit::button("Cancel")
        .show(ui, rect(area.right() - 266.0, y, 90.0, 34.0))
        .clicked();
    (accepted, cancelled)
}

impl App {
    pub(super) fn show_dialog(&mut self, ctx: &Context) {
        // Taken out while shown; put back unless it closed or opened another.
        let keep = match self.dialog.take() {
            None => return,
            Some(Dialog::Mod(form)) => self.mod_dialog(ctx, form),
            Some(Dialog::Browse(form)) => self.browse_dialog(ctx, form),
            Some(Dialog::Modset(name)) => self.modset_dialog(ctx, name),
            Some(Dialog::NewRepo(name)) => self.new_repo_dialog(ctx, name),
            Some(Dialog::Link(form)) => self.link_dialog(ctx, form),
            Some(Dialog::Release(form)) => self.release_dialog(ctx, form),
            Some(Dialog::QuitWithServers(count)) => self.quit_with_servers_dialog(ctx, count),
            Some(Dialog::Missing { modset, only }) => self.missing_dialog(ctx, modset, only),
            Some(Dialog::Confirm(action)) => self.confirm_dialog(ctx, action),
        };
        if self.dialog.is_none() {
            self.dialog = keep;
        }
    }

    fn new_repo_dialog(&mut self, ctx: &Context, mut name: String) -> Option<Dialog> {
        let (mut create, mut close) = (false, false);
        let dismissed = kit::modal(ctx, "new-repo", vec2(460.0, 210.0), |ui, area| {
            title(
                ui,
                area,
                "New Repository Folder",
                "Creates a folder under Repositories so you can link mods and publish.",
            );
            let field = rect(
                area.left() + 28.0,
                area.top() + 88.0,
                area.width() - 56.0,
                34.0,
            );
            kit::input(ui, field, "Repository name", &mut name, "Main", false);
            (create, close) = answer(ui, area, "Create Repo", !name.trim().is_empty());
        });
        if create {
            let trimmed = name.trim().to_owned();
            if trimmed.contains(['/', '\\', ':']) || trimmed.starts_with('.') || trimmed.is_empty()
            {
                self.notify(Err("Enter a simple folder name (no slashes or dots)".into()));
                return Some(Dialog::NewRepo(name));
            }
            let dir = self.config.paths.repos.join(&trimmed);
            match fs::create_dir_all(&dir) {
                Ok(()) => {
                    self.selected_repo = trimmed.clone();
                    self.rescan_scoped(scope::REPOS);
                    self.notify(Ok(format!("Created repository folder {trimmed}")));
                    return None;
                }
                Err(err) => self.notify(Err(format!("Could not create repo folder: {err}"))),
            }
        }
        (!close && !dismissed).then_some(Dialog::NewRepo(name))
    }

    fn link_dialog(&mut self, ctx: &Context, mut form: LinkForm) -> Option<Dialog> {
        let (mut save, mut close) = (false, false);
        let dismissed = kit::modal(ctx, "new-link", vec2(500.0, 276.0), |ui, area| {
            title(
                ui,
                area,
                "Add Repository Link",
                "Target is an output folder (e.g. @My_Mods) or a Workshop ID.",
            );
            let x = area.left() + 28.0;
            let w = area.width() - 56.0;
            label(ui, x, area.top() + 82.0, "Link name inside repositories");
            kit::input(
                ui,
                rect(x, area.top() + 102.0, w, 32.0),
                "Link name",
                &mut form.name,
                "@My_Mods",
                true,
            );
            label(
                ui,
                x,
                area.top() + 144.0,
                "Target (output folder or Workshop ID)",
            );
            kit::input(
                ui,
                rect(x, area.top() + 164.0, w, 32.0),
                "Link target",
                &mut form.target,
                "@My_Mods or 450814997",
                true,
            );
            if let Some(err) = &form.error {
                kit::text(
                    ui,
                    rect(x, area.bottom() - 80.0, w, 20.0),
                    err,
                    Font::Medium.id(11.0),
                    kit::DANGER,
                    Align::Min,
                );
            }
            let valid = !form.name.trim().is_empty() && !form.target.trim().is_empty();
            (save, close) = answer(ui, area, "Add Link", valid);
        });
        if save {
            let entry = Link {
                name: form.name.trim().to_owned(),
                target: form.target.trim().to_owned(),
            };
            if self.edit_scoped(scope::REPOS | scope::KEYS | scope::WORKSHOP, |config| {
                config.links.push(entry);
            }) {
                if self.screen == Screen::Repos {
                    let picks = self.repo_picks.entry(self.selected_repo.clone());
                    picks.or_default().insert(form.name.trim().to_owned(), true);
                }
                return None;
            }
            form.error = self.notice.as_ref().map(|n| n.text.clone());
        }
        (!close && !dismissed).then_some(Dialog::Link(form))
    }

    /// Opens the release dialog for a repository, with what changed already chosen.
    pub(super) fn open_release(&mut self, repository: String) {
        self.preview_repo_diff(repository.clone());
        let folders = self.repo_folders(&repository);
        let modsets = self
            .config
            .modsets
            .iter()
            .enumerate()
            .filter_map(|(index, modset)| {
                let mut wanted = folders
                    .iter()
                    .filter(|item| item.wanted && item.modset == Some(index))
                    .peekable();
                wanted.peek()?;
                let needed = wanted.any(|item| {
                    item.state != server::LinkState::Real
                        && !self.config.link_target(&item.link).is_dir()
                });
                let chosen = needed || self.changes(modset) > 0;
                Some((modset.name.clone(), chosen, needed))
            })
            .collect();
        let paths = &self.config.paths;
        let no_keys = if !paths.server_keys.is_dir() {
            "no server yet"
        } else if self.scan.as_ref().is_none_or(|scan| scan.keys.is_err()) {
            "unreadable"
        } else {
            ""
        };
        self.dialog = Some(Dialog::Release(ReleaseForm {
            repository,
            modsets,
            update: false,
            no_update: if crate::setup::locate(&paths.steamcmd).is_some() {
                ""
            } else {
                "needs SteamCMD"
            },
            no_keys,
            sync_keys: no_keys.is_empty(),
            retire: false,
            skip_missing: false,
        }));
    }

    /// What a release would do, in words, with problems marked.
    fn release_plan(&self, form: &ReleaseForm, chosen: &[&Modset]) -> Vec<(String, bool)> {
        let mut lines = Vec::new();
        for modset in chosen {
            let changed = self.changes(modset);
            let first = !self.state.built.contains_key(&modset.name);
            lines.push((
                match (first, changed) {
                    (true, _) => format!("Build {} for the first time", modset.name),
                    (_, 0) => format!("Build {} again, without changes", modset.name),
                    _ => format!("Build {}: {}", modset.name, kit::count(changed, "change")),
                },
                false,
            ));
            let missing = self.missing(modset);
            if !missing.is_empty() {
                let names: Vec<&str> = missing.iter().map(|item| item.name.as_str()).collect();
                lines.push((format!("{} misses {}", modset.name, names.join(", ")), true));
            }
        }
        for (name, change) in self.waiting(&form.repository) {
            lines.push((
                match change {
                    Change::New => format!("Add {name}"),
                    Change::Updated => format!("Update {name}"),
                    Change::Removed => format!("Remove {name}"),
                    Change::Repair => format!("Repair the link of {name}"),
                },
                false,
            ));
        }
        let keys = self.key_count();
        if form.sync_keys && keys > 0 {
            lines.push((
                format!("Install or update {}", kit::count(keys, "server key")),
                false,
            ));
        }
        for item in self.scan.iter().flat_map(|scan| scan.leftovers.iter()) {
            lines.push(if form.retire {
                (format!("Move {} to the backups", item.folder), false)
            } else {
                (
                    format!("{} is still live, but no modset builds it", item.folder),
                    !item.links.is_empty(),
                )
            });
        }
        if let Some(diff) = self.repo_diffs.get(&form.repository) {
            for problem in &diff.blockers {
                lines.push((problem.clone(), true));
            }
            for warning in &diff.warnings {
                lines.push((warning.clone(), true));
            }
            lines.push((
                format!("Publish revision {}, then check it", diff.next_revision),
                false,
            ));
        } else {
            lines.push(("Publish. Comparing files…".into(), false));
        }
        lines
    }

    fn release_dialog(&mut self, ctx: &Context, mut form: ReleaseForm) -> Option<Dialog> {
        let (mut run, mut close) = (false, false);
        let chosen: Vec<&Modset> = self
            .config
            .modsets
            .iter()
            .filter(|modset| {
                form.modsets
                    .iter()
                    .any(|(name, on, _)| *on && *name == modset.name)
            })
            .collect();
        let missing: usize = chosen.iter().map(|modset| self.missing(modset).len()).sum();
        let ask_missing = missing > 0 && self.config.options.stop_on_missing;
        let lines = self.release_plan(&form, &chosen);
        let status: std::collections::HashMap<_, _> = self
            .config
            .modsets
            .iter()
            .map(|modset| (modset.name.clone(), self.summary(modset)))
            .collect();
        let leftovers = self.scan.as_ref().map_or(0, |scan| scan.leftovers.len());
        let (no_update, no_keys) = (form.no_update, form.no_keys);
        let dismissed = kit::modal(ctx, "release", vec2(660.0, 540.0), |ui, area| {
            title(
                ui,
                area,
                &format!("Release {}", form.repository),
                "Builds, publishes and checks in one go. Players see everything together at the end.",
            );
            let x = area.left() + 28.0;
            let w = area.width() - 56.0;
            let mut y = area.top() + 78.0;
            label(ui, x, y, "Modsets to build");
            let list = rect(x, y + 20.0, w, 96.0);
            kit::fill(ui, list, kit::CANVAS);
            if form.modsets.is_empty() {
                screens::empty(ui, list, "No modsets in this repository", kit::SECONDARY);
            }
            kit::scroll(ui, list, "release-modsets", |ui| {
                for (index, (name, on, needed)) in form.modsets.iter_mut().enumerate() {
                    let (row, response) = kit::row(ui, 30.0, egui::Sense::click());
                    kit::row_background(ui, row, false, false, response.hovered());
                    let flipped = kit::checkbox(
                        ui,
                        kit::inset(row, 12.0, 14.0, 14.0),
                        ("release", index),
                        &format!("Build {name}"),
                        *on,
                        !*needed,
                    );
                    kit::text(
                        ui,
                        kit::inset(row, 34.0, row.width() - 200.0, 30.0),
                        name,
                        Font::Medium.id(11.5),
                        if *on { kit::TEXT } else { kit::MUTED },
                        Align::Min,
                    );
                    if let Some((word, color)) = status.get(name) {
                        kit::text(
                            ui,
                            kit::inset_right(row, 14.0, 130.0, 30.0),
                            word,
                            Font::Medium.id(11.0),
                            *color,
                            Align::Max,
                        );
                    }
                    if (flipped || response.clicked()) && !*needed {
                        *on = !*on;
                    }
                }
            });
            y = list.bottom() + 12.0;
            let leftovers = format!("Move {} out of use", kit::count(leftovers, "old folder"));
            let missing = format!("Build without {}", kit::count(missing, "missing mod"));
            let updating = form.update;
            let options = [
                (
                    "Get Workshop updates first",
                    &mut form.update,
                    no_update,
                    true,
                ),
                ("Update server keys", &mut form.sync_keys, no_keys, true),
                (
                    leftovers.as_str(),
                    &mut form.retire,
                    "",
                    !leftovers.contains(" 0 "),
                ),
                (missing.as_str(), &mut form.skip_missing, "", ask_missing),
            ];
            for (index, (text, on, problem, _)) in
                options.into_iter().filter(|option| option.3).enumerate()
            {
                let enabled = problem.is_empty();
                let at = rect(
                    x + (index % 2) as f32 * (w / 2.0),
                    y + (index / 2) as f32 * 26.0,
                    w / 2.0,
                    20.0,
                );
                let flipped = kit::checkbox(
                    ui,
                    rect(at.left(), at.top() + 2.0, 15.0, 15.0),
                    ("release-option", index),
                    text,
                    *on && enabled,
                    enabled,
                );
                let words = if enabled {
                    text.to_owned()
                } else {
                    format!("{text}  ·  {problem}")
                };
                kit::text(
                    ui,
                    rect(at.left() + 24.0, at.top(), at.width() - 32.0, 20.0),
                    &words,
                    Font::Medium.id(11.5),
                    if enabled { kit::TEXT } else { kit::MUTED },
                    Align::Min,
                );
                if flipped {
                    *on = !*on;
                }
            }
            if form.update && !updating {
                // What Steam brings isn't known yet, so build everything players get.
                for (_, on, _) in &mut form.modsets {
                    *on = true;
                }
            }
            y += 62.0;
            label(ui, x, y, "What happens");
            let list = Rect::from_min_max(
                egui::pos2(x, y + 20.0),
                egui::pos2(x + w, area.bottom() - 66.0),
            );
            kit::fill(ui, list, kit::CANVAS);
            kit::scroll(ui, list, "release-plan", |ui| {
                for (text, problem) in &lines {
                    let (row, response) = kit::row(ui, 24.0, egui::Sense::hover());
                    kit::text(
                        ui,
                        kit::inset(row, 12.0, row.width() - 24.0, 24.0),
                        text,
                        Font::Regular.id(11.5),
                        if *problem {
                            kit::DANGER
                        } else {
                            kit::SECONDARY
                        },
                        Align::Min,
                    );
                    response.on_hover_text(text);
                }
            });
            let ready = !ask_missing || form.skip_missing;
            (run, close) = answer(ui, area, "Release Now", ready);
        });
        if run {
            let update = if form.update {
                let ids: BTreeSet<String> = chosen
                    .iter()
                    .flat_map(|modset| depends::ids(modset))
                    .collect();
                ids.into_iter().collect()
            } else {
                Vec::new()
            };
            let (add, remove) = self.folder_changes(&form.repository);
            let request = release::Request {
                modsets: chosen.iter().map(|modset| modset.name.clone()).collect(),
                update,
                skip_missing: form.skip_missing || !self.config.options.stop_on_missing,
                retire: match &self.scan {
                    Some(scan) if form.retire => scan.leftovers.to_vec(),
                    _ => Vec::new(),
                },
                link: false,
                add,
                remove,
                sync_keys: form.sync_keys,
                repository: form.repository,
                note: self.repo_note.clone(),
            };
            self.start_release(request);
            return None;
        }
        (!close && !dismissed).then_some(Dialog::Release(form))
    }

    fn quit_with_servers_dialog(&mut self, ctx: &Context, count: usize) -> Option<Dialog> {
        let (mut stop_all, mut leave, mut cancel) = (false, false, false);
        let dismissed = kit::modal(ctx, "quit-servers", vec2(520.0, 168.0), |ui, area| {
            title(
                ui,
                area,
                &format!("{} still running", kit::count(count, "server")),
                "Stop them cleanly, or leave them running? Stepon finds them again next time.",
            );
            let y = area.bottom() - 54.0;
            cancel = kit::button("Cancel")
                .show(ui, rect(area.left() + 28.0, y, 86.0, 34.0))
                .clicked();
            leave = kit::button("Leave Running")
                .show(ui, rect(area.right() - 294.0, y, 128.0, 34.0))
                .clicked();
            stop_all = kit::button("Stop All & Quit")
                .danger()
                .show(ui, rect(area.right() - 158.0, y, 130.0, 34.0))
                .clicked();
        });
        if stop_all {
            self.server_mgr.begin_stop_all(&self.config.servers);
            self.closing = true;
            self.notify(Ok(
                "Stopping servers. The window closes once they are down".into()
            ));
            return None;
        }
        if leave {
            self.allow_close_with_servers = true;
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return None;
        }
        (!cancel && !dismissed).then_some(Dialog::QuitWithServers(count))
    }

    fn mod_dialog(&mut self, ctx: &Context, mut form: ModForm) -> Option<Dialog> {
        let modset = self.config.modsets.get(form.modset)?;
        let detail = format!("In {}", modset.name);
        let packs: Vec<String> = modset
            .outputs
            .iter()
            .filter(|output| !output.mods.iter().any(stands_alone))
            .map(|output| output.folder.clone())
            .collect();
        let installed = self.scan.as_ref().map(|scan| scan.installed.clone());
        let installed: Vec<&server::Installed> =
            installed.iter().flat_map(|list| list.iter()).collect();
        let choices: Vec<String> = installed
            .iter()
            .map(|item| format!("{}  ·  {}", item.name, item.source))
            .collect();
        let height = if form.advanced { 624.0 } else { 372.0 };
        let (mut save, mut close, mut remove) = (false, false, false);
        let dismissed = kit::modal(ctx, "mod", vec2(640.0, height), |ui, area| {
            title(
                ui,
                area,
                if form.place.is_some() {
                    "Edit Mod"
                } else {
                    "Add Mod"
                },
                &detail,
            );
            let (x, y) = (area.left() + 28.0, area.top());
            let second = x + 300.0;
            let item = &mut form.item;
            label(ui, x, y + 80.0, "Name");
            kit::input(
                ui,
                rect(x, y + 102.0, 284.0, 34.0),
                "Name",
                &mut item.name,
                "CUP_Terrains_Core",
                false,
            );
            label(ui, second, y + 80.0, "Workshop ID, link or own folder");
            let field = kit::input(
                ui,
                rect(second, y + 102.0, 248.0, 34.0),
                "Source",
                &mut item.source,
                "583496184",
                true,
            );
            let mut sourced = field.changed() || field.lost_focus();
            if let Some(choice) = kit::picker(
                ui,
                rect(second + 252.0, y + 102.0, 32.0, 34.0),
                "Choose installed mod",
                choices.iter().map(String::as_str),
            ) && let Some(index) = choices.iter().position(|other| *other == choice)
            {
                item.source = installed[index].source.clone();
                item.name = installed[index].name.clone();
                sourced = true;
            }
            if sourced {
                let id = server_source(&item.source);
                if item.name.trim().is_empty()
                    && let Some(known) = installed.iter().find(|other| other.source == id)
                {
                    item.name = known.name.clone();
                }
                if form.place.is_none() && item.source.to_lowercase().ends_with(".pbo") {
                    item.copy = Copy::File;
                }
            }

            let own = stands_alone(item);
            let merged = item.into.is_empty() && item.copy != Copy::Mod;
            for (index, (name, on)) in [("Merge into a pack", merged), ("Keep as its own mod", own)]
                .into_iter()
                .enumerate()
            {
                let at = rect(x + index as f32 * 146.0, y + 152.0, 146.0, 34.0);
                if kit::tab(ui, at, name, None, on) && !on {
                    item.into.clear();
                    if index == 0 {
                        item.copy = if item.sign { Copy::Pbos } else { Copy::Addons };
                        form.folder = packs.first().cloned().unwrap_or_default();
                    } else {
                        item.copy = Copy::Mod;
                        // Kept as the author made it, signatures included.
                        item.sign = false;
                        form.folder.clear();
                    }
                }
            }
            kit::paragraph(
                ui,
                rect(second + 8.0, y + 150.0, 276.0, 38.0),
                if own {
                    "Players and servers load it as a separate @folder"
                } else {
                    "Its PBOs join the other mods in one @folder"
                },
                Font::Regular.id(11.5),
                kit::MUTED,
                Align::Min,
            );
            label(
                ui,
                x,
                y + 200.0,
                if own { "Mod folder" } else { "Pack folder" },
            );
            let hint = if own && !item.name.trim().is_empty() {
                folder_name(&item.name)
            } else {
                "@My_Mods".into()
            };
            kit::input(
                ui,
                rect(x, y + 222.0, if own { 284.0 } else { 248.0 }, 34.0),
                "Output folder",
                &mut form.folder,
                &hint,
                false,
            );
            if !own
                && let Some(folder) = kit::picker(
                    ui,
                    rect(x + 252.0, y + 222.0, 32.0, 34.0),
                    "Choose pack folder",
                    packs.iter().map(String::as_str),
                )
            {
                form.folder = folder;
            }
            if kit::checkbox(
                ui,
                rect(second, y + 231.0, 16.0, 16.0),
                "advanced",
                "Advanced options",
                form.advanced,
                true,
            ) {
                form.advanced = !form.advanced;
            }
            kit::text(
                ui,
                rect(second + 26.0, y + 222.0, 250.0, 34.0),
                "Advanced options",
                Font::Medium.id(12.0),
                kit::TEXT,
                Align::Min,
            );
            if form.advanced {
                label(ui, x, y + 268.0, "Copy");
                for (index, (copy, name)) in [
                    (Copy::Pbos, "PBOs"),
                    (Copy::Addons, "Addons folder"),
                    (Copy::Mod, "Whole mod"),
                    (Copy::File, "One file"),
                ]
                .into_iter()
                .enumerate()
                {
                    if kit::tab(
                        ui,
                        rect(x + index as f32 * 146.0, y + 288.0, 146.0, 32.0),
                        name,
                        None,
                        item.copy == copy,
                    ) {
                        item.copy = copy;
                    }
                }
                label(ui, x, y + 332.0, "Subfolder inside the pack");
                kit::input(
                    ui,
                    rect(x, y + 352.0, 284.0, 32.0),
                    "Subfolder",
                    &mut item.into,
                    "None",
                    false,
                );
                label(ui, second, y + 332.0, "Seasonal group");
                kit::input(
                    ui,
                    rect(second, y + 352.0, 284.0, 32.0),
                    "Seasonal group",
                    &mut item.group,
                    "None",
                    false,
                );
                if kit::checkbox(
                    ui,
                    rect(x, y + 398.0, 16.0, 16.0),
                    "sign",
                    "Sign with the configured key",
                    item.sign,
                    true,
                ) {
                    item.sign = !item.sign;
                }
                let signing = if item.sign {
                    "Sign with the configured key"
                } else {
                    "Sign with the configured key (off: the author's signatures are kept)"
                };
                kit::text(
                    ui,
                    rect(x + 26.0, y + 396.0, 540.0, 20.0),
                    signing,
                    Font::Medium.id(12.0),
                    kit::TEXT,
                    Align::Min,
                );
                label(ui, x, y + 428.0, "Leave out files, one pattern per line");
                let box_ = rect(x, y + 448.0, 584.0, 84.0);
                kit::fill(ui, box_, kit::CANVAS);
                let mut child =
                    ui.new_child(egui::UiBuilder::new().max_rect(box_.shrink2(vec2(12.0, 8.0))));
                child.set_clip_rect(box_);
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(&mut child, |ui| {
                        let editor = egui::TextEdit::multiline(&mut form.exclude)
                            .frame(false)
                            .margin(egui::Vec2::ZERO)
                            .desired_width(f32::INFINITY)
                            .desired_rows(5);
                        ui.add(
                            editor
                                .font(Font::Mono.id(11.0))
                                .text_color(kit::TEXT)
                                .hint_text("cup_terrains_maps_intro.*"),
                        );
                    });
            }
            if let Some(error) = &form.error {
                kit::text(
                    ui,
                    rect(x, area.bottom() - 84.0, 584.0, 20.0),
                    error,
                    Font::Medium.id(11.5),
                    kit::DANGER,
                    Align::Min,
                );
            }
            if form.place.is_some() {
                let button = kit::button("Remove Mod").icon("trash").danger();
                remove = button
                    .show(ui, rect(x, area.bottom() - 54.0, 124.0, 34.0))
                    .clicked();
            }
            (save, close) = answer(ui, area, "Save Mod", true);
        });
        if let (true, Some((output, index))) = (remove, form.place) {
            return Some(Dialog::Confirm(Action::RemoveMod(
                form.modset,
                output,
                index,
            )));
        }
        if save {
            let checked = form.finish().and_then(|(folder, item)| {
                match form.conflict(&self.config, &folder, &item) {
                    Some(problem) => Err(problem),
                    None => Ok((folder, item)),
                }
            });
            match checked {
                Err(error) => form.error = Some(error),
                Ok((folder, item)) => {
                    let (modset, place) = (form.modset, form.place);
                    let saved = self.edit(|config| {
                        let outputs = &mut config.modsets[modset].outputs;
                        let target = outputs
                            .iter()
                            .position(|output| output.folder.eq_ignore_ascii_case(&folder));
                        match (place, target) {
                            (Some((output, index)), Some(target)) if output == target => {
                                outputs[output].mods[index] = item
                            }
                            (_, target) => {
                                if let Some((output, index)) = place {
                                    outputs[output].mods.remove(index);
                                }
                                // An own mod that only got a new folder name stays Server-Only.
                                let server_only = place.is_some_and(|(output, _)| {
                                    outputs[output].server_only && outputs[output].mods.is_empty()
                                });
                                match target {
                                    Some(target) => outputs[target].mods.push(item),
                                    None => outputs.push(Output {
                                        folder,
                                        server_only,
                                        mods: vec![item],
                                    }),
                                }
                                outputs.retain(|output| !output.mods.is_empty());
                            }
                        }
                    });
                    if saved {
                        return None;
                    }
                    form.error = self.notice.as_ref().map(|notice| notice.text.clone());
                }
            }
        }
        (!close && !dismissed).then_some(Dialog::Mod(form))
    }

    fn modset_dialog(&mut self, ctx: &Context, mut name: String) -> Option<Dialog> {
        let (mut save, mut close) = (false, false);
        let dismissed = kit::modal(ctx, "modset", vec2(460.0, 210.0), |ui, area| {
            title(
                ui,
                area,
                "New Modset",
                "Add its mods and output folders afterwards.",
            );
            let field = rect(
                area.left() + 28.0,
                area.top() + 88.0,
                area.width() - 56.0,
                34.0,
            );
            kit::input(ui, field, "Modset name", &mut name, "My_Mods", false);
            (save, close) = answer(ui, area, "Create Modset", !name.trim().is_empty());
        });
        if save {
            let modset = Modset {
                name: name.trim().to_owned(),
                outputs: Vec::new(),
            };
            if self.edit(|config| config.modsets.push(modset)) {
                self.selected = self.config.modsets.len() - 1;
                return None;
            }
        }
        (!close && !dismissed).then_some(Dialog::Modset(name))
    }

    fn missing_dialog(
        &mut self,
        ctx: &Context,
        name: String,
        only: Option<String>,
    ) -> Option<Dialog> {
        let modset = self
            .config
            .modsets
            .iter()
            .find(|modset| modset.name == name)?;
        let missing: Vec<(String, String)> = self
            .missing(modset)
            .into_iter()
            .map(|item| (item.name.clone(), item.source.clone()))
            .collect();
        let (mut skip, mut again, mut close, mut steam) = (false, false, false, None);
        let scanning = self.scanning;
        let heading = if missing.is_empty() {
            format!("{name} can be built")
        } else {
            format!("{name} can't be built yet")
        };
        let detail = format!(
            "{} missing. Nothing has been changed.",
            kit::count(missing.len(), "source")
        );
        let dismissed = kit::modal(ctx, "missing", vec2(600.0, 384.0), |ui, area| {
            title(ui, area, &heading, &detail);
            let x = area.left() + 28.0;
            kit::scroll(
                ui,
                rect(x, area.top() + 88.0, area.width() - 56.0, 220.0),
                "missing",
                |ui| {
                    for (index, (name, source)) in missing.iter().enumerate() {
                        let (row, _) = kit::row(ui, 44.0, egui::Sense::hover());
                        kit::row_background(ui, row, true, false, false);
                        kit::icon(
                            ui,
                            kit::inset(row, 14.0, 14.0, 14.0),
                            "warning",
                            kit::DANGER,
                        );
                        kit::text(
                            ui,
                            kit::inset(row, 40.0, 230.0, 44.0),
                            name,
                            Font::Semi.id(12.5),
                            kit::TEXT,
                            Align::Min,
                        );
                        kit::text(
                            ui,
                            kit::inset(row, 280.0, 140.0, 44.0),
                            source,
                            Font::Mono.id(10.5),
                            kit::MUTED,
                            Align::Min,
                        );
                        if let Some(id) = workshop_id(source)
                            && kit::button("Open in Steam")
                                .salt(index)
                                .size(11.0)
                                .show(ui, kit::inset_right(row, 10.0, 104.0, 28.0))
                                .clicked()
                        {
                            steam = Some(id.to_owned());
                        }
                    }
                },
            );
            let y = area.bottom() - 54.0;
            close = kit::button("Cancel")
                .show(ui, rect(x, y, 90.0, 34.0))
                .clicked();
            let label = if missing.is_empty() {
                "Build"
            } else {
                "Build Without Them"
            };
            skip = kit::button(label)
                .enabled(!scanning)
                .show(ui, rect(area.right() - 316.0, y, 160.0, 34.0))
                .clicked();
            again = kit::button("Check Again")
                .icon("refresh")
                .primary()
                .enabled(!scanning)
                .show(ui, rect(area.right() - 148.0, y, 120.0, 34.0))
                .clicked();
        });
        if let Some(id) = steam {
            self.open(format!("steam://url/CommunityFilePage/{id}"));
        }
        if again {
            self.rescan();
        }
        if skip {
            self.build(name, only, true);
            return None;
        }
        (!close && !dismissed).then_some(Dialog::Missing { modset: name, only })
    }

    fn confirm_dialog(&mut self, ctx: &Context, action: Action) -> Option<Dialog> {
        let (heading, detail, accept) = match &action {
            Action::RemoveModset(name) => (
                format!("Remove {name}?"),
                "Its mod list is deleted, which Undo brings back. Stepon then offers to retire its folders."
                    .to_owned(),
                "Remove Modset",
            ),
            Action::RemoveMod(modset, output, index) => {
                let item = self
                    .config
                    .modsets
                    .get(*modset)?
                    .outputs
                    .get(*output)?
                    .mods
                    .get(*index)?;
                (
                    format!("Remove {}?", item.name),
                    "It leaves the modset at the next build.".into(),
                    "Remove Mod",
                )
            }
            Action::RemoveLink(idx) => {
                let link = self.config.links.get(*idx)?;
                (
                    format!("Remove link '{}'?", link.name),
                    "Removes it from config.toml. Existing folders/symlinks on disk stay untouched."
                        .into(),
                    "Remove Link",
                )
            }
            Action::CleanBackups(bytes) => (
                "Clean previous build backups?".into(),
                format!(
                    "Deletes .previous rollback folders, freeing {}. Live modsets stay untouched.",
                    format_bytes(*bytes)
                ),
                "Clean Backups",
            ),
            Action::Restore(name) => (
                format!("Restore the previous {name}?"),
                "The current build is kept, so you can switch back.".into(),
                "Restore Build",
            ),
            Action::Unlink(repository, link) => (
                format!("Unlink {link}?"),
                format!("The link leaves {repository}. The modset folder itself stays."),
                "Remove Link",
            ),
            Action::RemoveKeys => (
                "Remove unused server keys?".into(),
                "Players using a mod that needs one can't join. Keys are backed up.".into(),
                "Remove Keys",
            ),
            Action::StopServer(name, players) => (
                format!("Stop {name}?"),
                format!(
                    "{} currently online. Stopping will disconnect everyone.",
                    kit::count(*players as usize, "player")
                ),
                "Stop Anyway",
            ),
            Action::RestartServer(name, players) => (
                format!("Restart {name}?"),
                format!(
                    "{} currently online. Restarting will disconnect everyone.",
                    kit::count(*players as usize, "player")
                ),
                "Restart Anyway",
            ),
            Action::RemoveServer(name) => (
                format!("Remove {name}?"),
                "The profile goes, and Undo brings it back. The server's own files stay.".into(),
                "Remove Profile",
            ),
            Action::RemoveRepository(name) => (
                format!("Remove {name}?"),
                "Players can't download it any more. Its events and settings go too. \
                 The folder is kept in .removed, and your modsets stay."
                    .into(),
                "Remove Repository",
            ),
            Action::RemoveGroup(repository, index) => {
                let config = self.config.repo_config(repository);
                let group = config.addon_groups.get(*index)?;
                let users = config
                    .events
                    .iter()
                    .filter(|event| event.groups.contains(&group.name))
                    .count();
                (
                    format!("Remove the group {}?", group.name),
                    format!("It also leaves the {} that use it.", kit::count(users, "event")),
                    "Remove Group",
                )
            }
            Action::RemoveEvent(repository, index) => {
                let config = self.config.repo_config(repository);
                let event = config.events.get(*index)?;
                let users = self.config.servers.iter().filter(|profile| {
                    profile.repository == *repository && profile.event == event.name
                });
                let users: Vec<&str> = users.map(|profile| profile.name.as_str()).collect();
                (
                    format!("Remove the event {}?", event.name),
                    if users.is_empty() {
                        "No server profile uses it.".into()
                    } else {
                        format!("These servers won't start until you choose another event: {}", users.join(", "))
                    },
                    "Remove Event",
                )
            }
            Action::RemoveFavorite(repository, index) => {
                let config = self.config.repo_config(repository);
                let server = config.servers.get(*index)?;
                (
                    format!("Remove {} from the favorites?", server.name),
                    "Players no longer get it from this repository.".into(),
                    "Remove Server",
                )
            }
            Action::Retire(folders) => (
                format!("Move {} out of use?", kit::count(folders.len(), "old folder")),
                "No modset builds these any more, but servers and players can still load them. \
                 They move to the backups."
                    .into(),
                "Move Folders",
            ),
        };
        let folders: &[Leftover] = match &action {
            Action::Retire(folders) => folders,
            _ => &[],
        };
        let list_height = if folders.is_empty() {
            0.0
        } else {
            12.0 + 28.0 * folders.len().min(8) as f32
        };
        let (mut accepted, mut close) = (false, false);
        let dismissed = kit::modal(
            ctx,
            "confirm",
            vec2(480.0, 156.0 + list_height),
            |ui, area| {
                title(ui, area, &heading, &detail);
                let list = rect(
                    area.left() + 28.0,
                    area.top() + 88.0,
                    area.width() - 56.0,
                    list_height - 12.0,
                );
                if !folders.is_empty() {
                    kit::fill(ui, list, kit::CANVAS);
                    kit::scroll(ui, list, "old-folders", |ui| {
                        for item in folders {
                            let (row, response) = kit::row(ui, 28.0, egui::Sense::hover());
                            kit::text(
                                ui,
                                kit::inset(row, 12.0, 220.0, 28.0),
                                &item.folder,
                                Font::Medium.id(12.0),
                                kit::TEXT,
                                Align::Min,
                            );
                            let place = match (item.server_only, item.links.len()) {
                                (true, _) => "Server-Only mods".to_owned(),
                                (_, 0) => "Not in a repository".to_owned(),
                                (_, count) => format!("In {}", kit::count(count, "repository")),
                            };
                            kit::text(
                                ui,
                                kit::inset_right(row, 12.0, 160.0, 28.0),
                                &place,
                                Font::Regular.id(11.0),
                                if item.links.is_empty() {
                                    kit::MUTED
                                } else {
                                    kit::DANGER
                                },
                                Align::Max,
                            );
                            response.on_hover_text(item.path.display().to_string());
                        }
                    });
                }
                (accepted, close) = answer(ui, area, accept, true);
            },
        );
        if accepted {
            match action {
                Action::RemoveModset(name) => {
                    if self.edit(|config| config.modsets.retain(|modset| modset.name != name)) {
                        self.ask_leftovers = true;
                    }
                }
                Action::RemoveMod(modset, output, index) => {
                    self.edit(|config| {
                        let outputs = &mut config.modsets[modset].outputs;
                        outputs[output].mods.remove(index);
                        if outputs[output].mods.is_empty() {
                            outputs.remove(output);
                        }
                    });
                }
                Action::RemoveLink(idx) => {
                    self.edit_scoped(scope::REPOS | scope::KEYS | scope::WORKSHOP, |config| {
                        if idx < config.links.len() {
                            config.links.remove(idx);
                        }
                    });
                }
                Action::CleanBackups(_) => {
                    self.clean_previous_backups();
                }
                Action::Restore(name) if !self.busy() => self.restore(&name),
                Action::Restore(_) => self.notify(Err("Wait for the build to finish".into())),
                Action::Unlink(repository, link) => {
                    self.change_links(vec![(repository, link, false)])
                }
                Action::RemoveKeys => self.change_keys(server::remove_unused_keys, "removed"),
                Action::StopServer(name, _) => self.stop_server(&name, false),
                Action::RestartServer(name, _) => self.stop_server(&name, true),
                Action::RemoveServer(name) => {
                    if self.edit_scoped(scope::SERVERS, |config| {
                        config.servers.retain(|profile| profile.name != name);
                    }) {
                        self.flow.game = None;
                        self.selected_server = self.selected_server.saturating_sub(1);
                        self.server_form.reset();
                    }
                }
                Action::RemoveRepository(name) => self.remove_repository(&name),
                Action::RemoveGroup(repository, index) => {
                    if self.edit_scoped(scope::SERVERS, |config| {
                        config.remove_group(&repository, index);
                    }) {
                        self.selected_group = self.selected_group.saturating_sub(1);
                        self.repo_form = repos::RepoForm::default();
                    }
                }
                Action::RemoveEvent(repository, index) => {
                    if self.edit_scoped(scope::SERVERS, |config| {
                        config.remove_event(&repository, index);
                    }) {
                        self.selected_event = self.selected_event.saturating_sub(1);
                        // The forms may still name the event and would bring it back.
                        self.repo_form = repos::RepoForm::default();
                        self.server_form.reset();
                    }
                }
                Action::RemoveFavorite(repository, index) => {
                    self.edit_scoped(scope::NONE, |config| {
                        let servers = &mut config.repo_config_mut(&repository).servers;
                        if index < servers.len() {
                            servers.remove(index);
                        }
                    });
                }
                Action::Retire(folders) => self.retire(folders),
            }
            return None;
        }
        if close || dismissed {
            if let Action::Retire(folders) = action {
                self.kept.extend(folders.into_iter().map(|item| item.path));
            }
            return None;
        }
        Some(Dialog::Confirm(action))
    }

    pub(super) fn stop_server(&mut self, name: &str, restart: bool) {
        let profile = self.config.servers.iter().find(|p| p.name == name).cloned();
        if let Some(profile) = profile {
            self.live_info.remove(name);
            self.server_mgr.begin_stop(&profile, restart);
            self.notify(Ok(if restart {
                format!("{name} is restarting")
            } else {
                format!("{name} is stopping")
            }));
        }
    }

    pub(super) fn review_modset(&mut self, index: usize) {
        self.selected = index;
        self.screen = Screen::Modsets;
        self.search.clear();
    }
}

/// The source as it gets saved: Workshop addresses become plain IDs.
fn server_source(text: &str) -> String {
    match text.split_once("?id=") {
        Some((_, id)) => id.chars().take_while(char::is_ascii_digit).collect(),
        None => text.trim().to_owned(),
    }
}
