//! What a repository serves: choose folders, see what is waiting to go out, and release it.
//! Ticks are only wishes until a release. Taking a folder away at once would break downloads
//! for players who still follow the published file list.

use std::collections::BTreeMap;

use super::{
    dialogs::{Dialog, LinkForm},
    onboarding::note,
    screens::empty,
    *,
};
use crate::config::Link;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Change {
    New,
    Updated,
    Removed,
    Repair,
}

impl Change {
    fn label(self) -> (&'static str, Color32) {
        match self {
            Self::New => ("New", kit::ACCENT),
            Self::Updated => ("Updated", kit::ACCENT),
            Self::Removed => ("Removed", kit::DANGER),
            Self::Repair => ("Repair link", kit::ACCENT),
        }
    }
}

/// A folder that is in a repository, or could be.
pub(super) struct Folder {
    pub link: Link,
    pub state: LinkState,
    /// The modset that builds it.
    pub modset: Option<usize>,
    pub wanted: bool,
    /// Its mods differ from the last build.
    changed: bool,
}

impl Folder {
    pub fn change(&self) -> Option<Change> {
        match (self.wanted, self.state) {
            (true, LinkState::Absent) => Some(Change::New),
            (true, LinkState::Broken) => Some(Change::Repair),
            (false, LinkState::Linked | LinkState::Broken) => Some(Change::Removed),
            (true, _) if self.changed => Some(Change::Updated),
            _ => None,
        }
    }
}

fn top(name: &str) -> &str {
    name.split('/').next().unwrap_or(name)
}

/// The part of the window below the navigation, for screens without a toolbar.
pub(super) fn frame(ui: &Ui) -> Rect {
    let full = ui.max_rect();
    Rect::from_min_max(
        pos2(20.0, 109.0),
        pos2(full.width() - 20.0, full.height() - 104.0),
    )
}

impl App {
    /// Public folders of every modset, other configured links, then folders that were put
    /// into the repository by hand.
    pub(super) fn repo_folders(&self, repository: &str) -> Vec<Folder> {
        let Some(scan) = &self.scan else {
            return Vec::new();
        };
        let inside: HashSet<&str> = scan
            .repo_info
            .get(repository)
            .map(|info| info.mods.iter().map(|name| top(name)).collect())
            .unwrap_or_default();
        let picks = self.repo_picks.get(repository);
        let folder = |link: Link, modset, changed| {
            let place = (repository.to_owned(), link.name.clone());
            let state = match scan.links.get(&place) {
                Some(state) => *state,
                None if inside.contains(link.name.as_str()) => LinkState::Real,
                None => LinkState::Absent,
            };
            let wanted = state == LinkState::Real
                || picks
                    .and_then(|picks| picks.get(&link.name).copied())
                    .unwrap_or(state != LinkState::Absent);
            Folder {
                link,
                state,
                modset,
                wanted,
                changed,
            }
        };
        let mut found: Vec<Folder> = Vec::new();
        for (index, modset) in self.config.modsets.iter().enumerate() {
            for output in modset
                .outputs
                .iter()
                .filter(|output| !output.server_only && output.active().next().is_some())
            {
                let known = self.config.links.iter();
                let link = known
                    .clone()
                    .find(|link| link.target == output.folder)
                    .cloned()
                    .unwrap_or_else(|| Link {
                        name: output.folder.clone(),
                        target: output.folder.clone(),
                    });
                let changed = self.output_changed(modset, output);
                found.push(folder(link, Some(index), changed));
            }
        }
        for link in &self.config.links {
            if !found.iter().any(|item| item.link.name == link.name) {
                found.push(folder(link.clone(), None, false));
            }
        }
        let mut own: Vec<&str> = inside
            .into_iter()
            .filter(|name| !found.iter().any(|item| item.link.name == *name))
            .collect();
        own.sort_unstable();
        for name in own {
            found.push(Folder {
                link: Link {
                    name: name.to_owned(),
                    target: String::new(),
                },
                state: LinkState::Real,
                modset: None,
                wanted: true,
                changed: false,
            });
        }
        found
    }

    fn output_changed(&self, modset: &Modset, output: &Output) -> bool {
        let Some(built) = self.state.built.get(&modset.name) else {
            return false;
        };
        let keys: HashSet<String> = output
            .active()
            .map(|item| engine::key(output, item))
            .collect();
        let start = format!("{}|", output.folder);
        output
            .active()
            .any(|item| self.status(modset, output, item) == Status::Changed)
            || built
                .keys()
                .any(|key| key.starts_with(&start) && !keys.contains(key))
    }

    /// Everything the next release would change for players.
    pub(super) fn waiting(&self, repository: &str) -> Vec<(String, Change)> {
        let folders = self.repo_folders(repository);
        let mut found = BTreeMap::new();
        let diff = self.repo_diffs.get(repository);
        if let Some(diff) = diff {
            for (names, change) in [
                (&diff.added_mods, Change::New),
                (&diff.updated_mods, Change::Updated),
                (&diff.removed_mods, Change::Removed),
            ] {
                found.extend(names.iter().map(|name| (name.clone(), change)));
            }
        }
        for item in &folders {
            let Some(change) = item.change() else {
                continue;
            };
            let name = &item.link.name;
            if change == Change::Updated {
                if !found.keys().any(|other| top(other) == name) {
                    found.insert(name.clone(), change);
                }
            } else {
                found.retain(|other, _| top(other) != name);
                found.insert(name.clone(), change);
            }
        }
        let mut found: Vec<_> = found.into_iter().collect();
        if diff.is_some_and(|diff| diff.events_changed) {
            found.push(("Events".into(), Change::Updated));
        }
        if diff.is_some_and(|diff| diff.settings_changed) {
            found.push(("Player settings".into(), Change::Updated));
        }
        found
    }

    /// Mods players can get from a repository, including ticked folders that aren't in it yet.
    pub(super) fn offered_mods(&self, repository: &str) -> Vec<String> {
        let mut mods: Vec<String> = self
            .scan
            .as_ref()
            .and_then(|scan| scan.repo_info.get(repository))
            .map(|info| info.mods.clone())
            .unwrap_or_default();
        for item in self.repo_folders(repository) {
            if item.change() == Some(Change::New) && item.link.name.starts_with('@') {
                mods.push(item.link.name);
            }
        }
        mods
    }

    fn pick_folder(&mut self, repository: &str, item: &Folder, on: bool) {
        if item.state == LinkState::Real {
            return;
        }
        let picks = self.repo_picks.entry(repository.to_owned()).or_default();
        if on == (item.state != LinkState::Absent) {
            picks.remove(&item.link.name);
        } else {
            picks.insert(item.link.name.clone(), on);
        }
    }

    /// Links to make and to remove so the repository matches the ticks.
    pub(super) fn folder_changes(&self, repository: &str) -> (Vec<Link>, Vec<Link>) {
        let (mut add, mut remove) = (Vec::new(), Vec::new());
        for item in self.repo_folders(repository) {
            match item.change() {
                Some(Change::New | Change::Repair) => add.push(item.link),
                Some(Change::Removed) => remove.push(item.link),
                _ => {}
            }
        }
        (add, remove)
    }

    pub(super) fn publish_only(&mut self) {
        let repository = self.selected_repo.clone();
        let (add, remove) = self.folder_changes(&repository);
        self.start_release(release::Request {
            repository,
            add,
            remove,
            note: self.repo_note.clone(),
            ..Default::default()
        });
    }

    /// Compares a repository with what is published whenever either may have changed.
    pub(super) fn refresh_diff(&mut self, name: &str) {
        if self.scan.is_some()
            && !self.scanning
            && !self.busy()
            && !self.diffs_asked.contains_key(name)
        {
            self.preview_repo_diff(name.to_owned());
        }
    }

    pub(super) fn repo_contents_tab(&mut self, ui: &mut Ui, area: Rect, repository: &str) {
        let split = area.left() + (area.width() * 0.6).round();
        let left = Rect::from_min_max(area.min + vec2(18.0, 10.0), pos2(split, area.bottom()));
        let right = Rect::from_min_max(
            pos2(split + 20.0, area.top() + 14.0),
            area.max - vec2(18.0, 16.0),
        );
        kit::text(
            ui,
            rect(left.left(), left.top(), left.width(), 20.0),
            "What players get",
            Font::Semi.id(12.5),
            kit::TEXT,
            Align::Min,
        );
        kit::text(
            ui,
            rect(left.left(), left.top() + 20.0, left.width() - 150.0, 18.0),
            "Changes go out with the next release",
            Font::Regular.id(11.0),
            kit::SECONDARY,
            Align::Min,
        );
        if kit::button("Add single folder")
            .icon("plus")
            .size(11.0)
            .show(
                ui,
                rect(left.right() - 142.0, left.top() + 4.0, 142.0, 30.0),
            )
            .on_hover_text("Add a Workshop item or folder that isn't part of a modset")
            .clicked()
        {
            self.dialog = Some(Dialog::Link(LinkForm {
                name: String::new(),
                target: String::new(),
                error: None,
            }));
        }
        let rows = Rect::from_min_max(left.min + vec2(0.0, 46.0), left.max - vec2(0.0, 10.0));
        let folders = self.repo_folders(repository);
        if self.scan.is_none() {
            empty(ui, rows, "Reading repositories", kit::SECONDARY);
        } else if folders.is_empty() {
            empty(
                ui,
                rows,
                "Make a modset under Mods first. Then tick it here.",
                kit::SECONDARY,
            );
        } else {
            self.folder_rows(ui, rows, repository, &folders);
        }
        self.waiting_box(ui, right, repository);
    }

    fn folder_rows(&mut self, ui: &mut Ui, area: Rect, repository: &str, folders: &[Folder]) {
        let sizes = self
            .scan
            .as_ref()
            .and_then(|scan| scan.repo_info.get(repository))
            .map(|info| info.mod_sizes.clone())
            .unwrap_or_default();
        let mut flips: Vec<(usize, bool)> = Vec::new();
        kit::scroll(ui, area, "repo-contents", |ui| {
            let mut index = 0;
            while index < folders.len() {
                let modset = folders[index].modset;
                let end = folders[index..]
                    .iter()
                    .position(|item| item.modset != modset)
                    .map_or(folders.len(), |count| index + count);
                let group = &folders[index..end];
                let on = group.iter().filter(|item| item.wanted).count();
                let (row, response) = kit::row(ui, 38.0, Sense::click());
                kit::row_background(ui, row, false, false, response.hovered());
                match modset.map(|at| &self.config.modsets[at]) {
                    Some(modset) => {
                        let all = on == group.len();
                        let locked = group.iter().all(|item| item.state == LinkState::Real);
                        let spot = kit::inset(row, 4.0, 16.0, 16.0);
                        let label = format!("Include {}", modset.name);
                        let flipped = kit::checkbox(
                            ui,
                            spot,
                            ("repo-set", &modset.name),
                            &label,
                            all,
                            !locked,
                        );
                        if on > 0 && !all {
                            kit::fill(ui, spot.shrink2(vec2(4.0, 7.0)), kit::ACCENT);
                        }
                        kit::text(
                            ui,
                            kit::inset(row, 32.0, row.width() - 172.0, 38.0),
                            &modset.name,
                            Font::Semi.id(12.5),
                            if on > 0 { kit::TEXT } else { kit::SECONDARY },
                            Align::Min,
                        );
                        let missing = self.missing(modset).len();
                        let changes = group.iter().filter(|item| item.change().is_some()).count();
                        let (word, color) = if on > 0 && missing > 0 {
                            (
                                format!("{} missing", kit::count(missing, "mod")),
                                kit::DANGER,
                            )
                        } else if changes > 0 {
                            (format!("{changes} to release"), kit::ACCENT)
                        } else if on == 0 {
                            ("Not included".into(), kit::MUTED)
                        } else {
                            ("No changes".into(), kit::MUTED)
                        };
                        kit::text(
                            ui,
                            kit::inset_right(row, 8.0, 130.0, 38.0),
                            &word,
                            Font::Medium.id(11.0),
                            color,
                            Align::Max,
                        );
                        if flipped || (response.clicked() && !locked) {
                            flips.extend((index..end).map(|at| (at, !all)));
                        }
                    }
                    None => {
                        kit::text(
                            ui,
                            kit::inset(row, 4.0, row.width() - 12.0, 38.0),
                            "Other folders",
                            Font::Semi.id(12.5),
                            kit::SECONDARY,
                            Align::Min,
                        );
                    }
                }
                for (at, item) in folders.iter().enumerate().take(end).skip(index) {
                    let (row, response) = kit::row(ui, 32.0, Sense::click());
                    kit::row_background(ui, row, false, false, response.hovered());
                    let locked = item.state == LinkState::Real;
                    let flipped = kit::checkbox(
                        ui,
                        kit::inset(row, 32.0, 15.0, 15.0),
                        ("repo-folder", at),
                        &item.link.name,
                        item.wanted,
                        !locked,
                    );
                    kit::text(
                        ui,
                        kit::inset(row, 58.0, row.width() - 198.0, 32.0),
                        &item.link.name,
                        Font::Medium.id(12.0),
                        if item.wanted { kit::TEXT } else { kit::MUTED },
                        Align::Min,
                    );
                    let size: u64 = sizes
                        .iter()
                        .filter(|(name, _)| top(name) == item.link.name)
                        .map(|(_, bytes)| bytes)
                        .sum();
                    let (word, color) = match item.change() {
                        Some(change) => change.label(),
                        None if locked => ("Own folder", kit::MUTED),
                        None => ("", kit::MUTED),
                    };
                    let word = if word.is_empty() && size > 0 {
                        format_bytes(size)
                    } else {
                        word.to_owned()
                    };
                    kit::text(
                        ui,
                        kit::inset_right(row, 8.0, 130.0, 32.0),
                        &word,
                        Font::Medium.id(11.0),
                        color,
                        Align::Max,
                    );
                    if flipped || (response.clicked() && !locked) {
                        flips.push((at, !item.wanted));
                    }
                    if locked {
                        response.on_hover_text(
                            "A real folder inside the repository. Stepon never moves or removes it",
                        );
                    }
                }
                index = end;
            }
        });
        for (at, on) in flips {
            self.pick_folder(repository, &folders[at], on);
        }
    }

    fn waiting_box(&mut self, ui: &mut Ui, area: Rect, repository: &str) {
        kit::fill(ui, area, kit::CANVAS);
        let inner = area.shrink2(vec2(16.0, 12.0));
        let releasing = self
            .job
            .as_ref()
            .filter(|job| job.releases() && job.modset == repository);
        let running = releasing.filter(|job| job.running());
        kit::text(
            ui,
            rect(inner.left(), inner.top(), inner.width(), 22.0),
            if running.is_some() {
                "Releasing"
            } else {
                "Waiting to go out"
            },
            Font::Semi.id(12.5),
            kit::TEXT,
            Align::Min,
        );
        let list = Rect::from_min_max(inner.min + vec2(0.0, 28.0), inner.max);
        if let Some(job) = running {
            for (index, step) in job.steps.iter().enumerate() {
                let row = rect(
                    list.left(),
                    list.top() + index as f32 * 28.0,
                    list.width(),
                    28.0,
                );
                if index < job.step {
                    kit::icon(
                        ui,
                        kit::inset(row, 0.0, 13.0, 13.0),
                        "check",
                        kit::SECONDARY,
                    );
                }
                kit::text(
                    ui,
                    kit::inset(row, 22.0, row.width() - 22.0, 28.0),
                    step,
                    if index == job.step {
                        Font::Semi
                    } else {
                        Font::Regular
                    }
                    .id(12.0),
                    if index == job.step {
                        kit::ACCENT
                    } else {
                        kit::SECONDARY
                    },
                    Align::Min,
                );
            }
            return;
        }
        let failed = releasing.and_then(|job| job.result.as_ref()?.as_ref().err().cloned());
        let waiting = self.waiting(repository);
        let diff = self.repo_diffs.get(repository);
        let mut problems: Vec<String> = Vec::new();
        if let Some(report) = self.repo_checks.get(repository).filter(|check| !check.ok()) {
            let first = report.issues.first().map(String::as_str);
            problems.push(format!(
                "The last file check found a problem: {}",
                first.unwrap_or("the signature is invalid")
            ));
        }
        if let Some(diff) = diff {
            problems.extend(diff.blockers.iter().chain(&diff.warnings).cloned());
        }
        let ready = diff.is_some();
        let mut show_log = false;
        kit::scroll(ui, list, "repo-waiting", |ui| {
            if let Some(error) = &failed {
                note(
                    ui,
                    &format!("The last release stopped. {error}"),
                    kit::DANGER,
                );
                let (row, _) = kit::row(ui, 40.0, Sense::hover());
                show_log = kit::button("Show log")
                    .size(11.0)
                    .show(ui, kit::inset(row, 0.0, 96.0, 28.0))
                    .clicked();
            }
            for problem in &problems {
                note(ui, problem, kit::DANGER);
            }
            for (name, change) in &waiting {
                let (row, _) = kit::row(ui, 28.0, Sense::hover());
                kit::text(
                    ui,
                    kit::inset(row, 0.0, row.width() - 90.0, 28.0),
                    name,
                    Font::Medium.id(12.0),
                    kit::TEXT,
                    Align::Min,
                );
                let (word, color) = change.label();
                kit::text(
                    ui,
                    kit::inset_right(row, 0.0, 84.0, 28.0),
                    word,
                    Font::Medium.id(11.0),
                    color,
                    Align::Max,
                );
            }
            if waiting.is_empty() {
                let published = self
                    .scan
                    .as_ref()
                    .and_then(|scan| scan.repo_info.get(repository))
                    .is_some_and(|info| info.meta.is_some());
                let text = match (ready, published) {
                    (false, _) => "Comparing files…",
                    (true, true) => "Nothing. Players have the latest version.",
                    (true, false) => "Nothing yet. Tick what players should get.",
                };
                note(ui, text, kit::SECONDARY);
            }
        });
        if show_log {
            self.screen = Screen::Builds;
        }
    }

    /// The dock on the Repositories screen: the note and the one main button.
    pub(super) fn release_bar(&mut self, ui: &mut Ui, y: f32, width: f32) {
        if self.selected_repo.is_empty() {
            kit::text(
                ui,
                rect(20.0, y, width - 40.0, 34.0),
                "Make a repository first. Players download from it with Stepoff.",
                Font::Medium.id(12.0),
                kit::SECONDARY,
                Align::Min,
            );
            return;
        }
        let repository = self.selected_repo.clone();
        kit::text(
            ui,
            rect(20.0, y, 104.0, 34.0),
            "Note for players",
            Font::Medium.id(12.0),
            kit::SECONDARY,
            Align::Min,
        );
        kit::input(
            ui,
            rect(130.0, y, width - 494.0, 34.0),
            "Note for players",
            &mut self.repo_note,
            "Optional, e.g. Updated ACE",
            false,
        );
        let waiting = self.waiting(&repository).len();
        let ready = self.repo_diffs.contains_key(&repository);
        let text = match (waiting, ready) {
            (0, false) => "Comparing files…".into(),
            (0, true) => "Nothing to release".into(),
            (count, _) => format!("{} to release", kit::count(count, "change")),
        };
        kit::text(
            ui,
            rect(width - 350.0, y, 160.0, 34.0),
            &text,
            Font::Medium.id(12.0),
            kit::SECONDARY,
            Align::Max,
        );
        // Stays available without changes: it can also fetch Workshop updates first.
        let button = kit::button("Release").enabled(!self.busy() && self.scan.is_some());
        let button = if waiting > 0 {
            button.primary()
        } else {
            button
        };
        if button
            .show(ui, rect(width - 176.0, y, 156.0, 34.0))
            .clicked()
        {
            self.flush_repo_form();
            self.open_release(repository);
        }
    }
}
