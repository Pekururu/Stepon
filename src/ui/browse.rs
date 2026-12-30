//! Choosing installed mods from a list, also from a launcher preset or a list of required mods.

use std::collections::BTreeSet;

use eframe::egui::{self, Align, Context, Rect, Sense, pos2, vec2};

use super::{
    App,
    dialogs::{Dialog, ModForm, answer, label, title},
    kit::{self, Font, rect},
    screens::empty,
};
use crate::{
    config::{Config, Copy, Mod, Modset, Output, workshop_id},
    preset::Preset,
    server::Installed,
};

pub struct BrowseForm {
    /// An existing modset, or the name of one to make.
    target: String,
    /// The folder that merged mods go into.
    folder: String,
    separate: bool,
    search: String,
    chosen: BTreeSet<String>,
    /// Wanted mods that aren't on this computer yet.
    absent: Vec<Installed>,
    /// Shows only chosen mods.
    only_chosen: bool,
    hint: String,
    error: Option<String>,
}

/// A folder name made from a mod's title.
pub(super) fn folder_name(title: &str) -> String {
    let name: String = title
        .trim()
        .trim_start_matches('@')
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\'' => ' ',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    format!("@{}", name.trim_end_matches('.').trim())
}

fn pack(modset: Option<&Modset>, name: &str) -> String {
    modset
        .and_then(|modset| modset.outputs.iter().find(|output| !output.server_only))
        .map_or_else(|| folder_name(name), |output| output.folder.clone())
}

fn mod_of(item: &Installed, separate: bool, sign: bool) -> Mod {
    Mod {
        name: item.name.clone(),
        source: item.source.clone(),
        copy: match (item.file, separate, sign) {
            (true, ..) => Copy::File,
            (_, true, _) => Copy::Mod,
            (_, _, true) => Copy::Pbos,
            _ => Copy::Addons,
        },
        into: String::new(),
        // Separate mods stay as their author made them, signatures included.
        sign: sign && (!separate || item.file),
        group: String::new(),
        enabled: true,
        exclude: Vec::new(),
    }
}

/// Adds `items` to a modset, making the modset when there is none of that name.
fn add(
    config: &mut Config,
    target: &str,
    folder: &str,
    separate: bool,
    items: &[Installed],
) -> usize {
    let sign = !config.paths.private_key.as_os_str().is_empty();
    let mut taken: BTreeSet<String> = config
        .modsets
        .iter()
        .flat_map(|modset| &modset.outputs)
        .map(|output| output.folder.to_lowercase())
        .collect();
    let mut found = config.modsets.iter();
    let index = found
        .position(|modset| modset.name.eq_ignore_ascii_case(target))
        .unwrap_or_else(|| {
            config.modsets.push(Modset {
                name: target.to_owned(),
                outputs: Vec::new(),
            });
            config.modsets.len() - 1
        });
    let outputs = &mut config.modsets[index].outputs;
    for item in items {
        let entry = mod_of(item, separate, sign);
        if separate {
            let base = folder_name(item.name.trim_end_matches(".pbo"));
            let mut name = base.clone();
            let mut number = 2;
            while !taken.insert(name.to_lowercase()) {
                name = format!("{base} {number}");
                number += 1;
            }
            outputs.push(Output {
                folder: name,
                server_only: false,
                mods: vec![entry],
            });
        } else if let Some(output) = outputs
            .iter_mut()
            .find(|output| output.folder.eq_ignore_ascii_case(folder))
        {
            output.mods.push(entry);
        } else {
            outputs.push(Output {
                folder: folder.to_owned(),
                server_only: false,
                mods: vec![entry],
            });
        }
    }
    index
}

impl App {
    /// Opens the list for the selected modset with `wanted` already chosen.
    pub(super) fn browse(&mut self, wanted: Vec<Installed>, hint: String) {
        let modset = self.config.modsets.get(self.selected);
        let target = modset.map(|modset| modset.name.clone()).unwrap_or_default();
        let installed = self.scan.as_ref().map(|scan| scan.installed.clone());
        let known = |source: &str| {
            installed
                .iter()
                .flat_map(|list| list.iter())
                .any(|item| item.source == source)
        };
        let folder = pack(modset, &target);
        self.dialog = Some(Dialog::Browse(BrowseForm {
            folder,
            target,
            separate: false,
            search: String::new(),
            only_chosen: !wanted.is_empty(),
            chosen: wanted.iter().map(|item| item.source.clone()).collect(),
            absent: wanted
                .into_iter()
                .filter(|item| !known(&item.source))
                .collect(),
            hint,
            error: None,
        }));
    }

    /// Workshop items by ID, with the best title known.
    pub(super) fn wanted(&self, items: impl Iterator<Item = (String, String)>) -> Vec<Installed> {
        items
            .map(|(id, title)| {
                let known = self
                    .scan
                    .iter()
                    .flat_map(|scan| scan.installed.iter())
                    .find(|item| item.source == id);
                known.cloned().unwrap_or(Installed {
                    name: if title.is_empty() { id.clone() } else { title },
                    source: id,
                    own: false,
                    file: false,
                })
            })
            .collect()
    }

    pub(super) fn open_preset(&mut self, preset: Preset) {
        let mut wanted = self.wanted(
            preset
                .mods
                .iter()
                .filter_map(|item| Some((item.id.clone()?, item.name.clone()))),
        );
        // Local mods carry no ID, so look for a folder of that name.
        let mut unknown = Vec::new();
        for local in preset.mods.iter().filter(|item| item.id.is_none()) {
            let plain = |name: &str| name.trim_start_matches('@').to_lowercase();
            let own = self
                .scan
                .iter()
                .flat_map(|scan| scan.installed.iter())
                .find(|item| item.own && plain(&item.name) == plain(&local.name));
            match own {
                Some(item) => wanted.push(item.clone()),
                None => unknown.push(local.name.clone()),
            }
        }
        let hint = if unknown.is_empty() {
            format!("{} in this preset", kit::count(preset.mods.len(), "mod"))
        } else {
            format!("Not found in your own mods: {}", unknown.join(", "))
        };
        self.browse(wanted, hint);
        // A preset is a list of its own, so suggest a modset of that name.
        let name = folder_name(&preset.name)
            .trim_start_matches('@')
            .replace(' ', "_");
        if let Some(Dialog::Browse(form)) = &mut self.dialog
            && !name.is_empty()
        {
            let modset = self
                .config
                .modsets
                .iter()
                .find(|modset| modset.name.eq_ignore_ascii_case(&name));
            form.folder = pack(modset, &name);
            form.target = name;
        }
    }

    pub(super) fn browse_dialog(&mut self, ctx: &Context, mut form: BrowseForm) -> Option<Dialog> {
        let (mut save, mut close, mut single, mut retarget) = (false, false, false, None);
        let installed = self.scan.as_ref().map(|scan| scan.installed.clone());
        let target = self
            .config
            .modsets
            .iter()
            .find(|modset| modset.name.eq_ignore_ascii_case(form.target.trim()));
        let present: BTreeSet<&str> = target
            .iter()
            .flat_map(|modset| &modset.outputs)
            .flat_map(|output| &output.mods)
            .map(|item| item.source.as_str())
            .collect();
        let words = form.search.trim().to_lowercase();
        let items: Vec<(&Installed, bool)> = form
            .absent
            .iter()
            .map(|item| (item, false))
            .chain(
                installed
                    .iter()
                    .flat_map(|list| list.iter())
                    .map(|item| (item, true)),
            )
            .collect();
        let adding: Vec<Installed> = items
            .iter()
            .filter(|(item, _)| {
                form.chosen.contains(&item.source) && !present.contains(item.source.as_str())
            })
            .map(|(item, _)| (*item).clone())
            .collect();
        let shown: Vec<&(&Installed, bool)> = items
            .iter()
            .filter(|(item, _)| {
                (!form.only_chosen || form.chosen.contains(&item.source))
                    && (item.name.to_lowercase().contains(&words)
                        || item.source.to_lowercase().contains(&words))
            })
            .collect();
        let mut flip = Vec::new();
        let dismissed = kit::modal(ctx, "browse", vec2(760.0, 604.0), |ui, area| {
            title(
                ui,
                area,
                "Add mods",
                if form.hint.is_empty() {
                    "Workshop downloads and your own mods on this computer."
                } else {
                    &form.hint
                },
            );
            let (x, w) = (area.left() + 28.0, area.width() - 56.0);
            let y = area.top() + 82.0;
            label(ui, x, y, "Modset (a new name makes one)");
            let before = form.target.clone();
            kit::input(
                ui,
                rect(x, y + 20.0, 220.0, 32.0),
                "Target modset",
                &mut form.target,
                "My_Mods",
                false,
            );
            if let Some(name) = kit::picker(
                ui,
                rect(x + 224.0, y + 20.0, 32.0, 32.0),
                "Choose modset",
                self.config
                    .modsets
                    .iter()
                    .map(|modset| modset.name.as_str()),
            ) {
                form.target = name;
            }
            if form.target != before {
                retarget = Some(form.target.clone());
            }
            label(ui, x + 276.0, y, "How to add them");
            for (index, name) in ["Merge into a pack", "Keep as own mods"]
                .into_iter()
                .enumerate()
            {
                let at = rect(x + 276.0 + index as f32 * 136.0, y + 20.0, 136.0, 32.0);
                if kit::tab(ui, at, name, None, form.separate == (index == 1)) {
                    form.separate = index == 1;
                }
            }
            if form.separate {
                kit::paragraph(
                    ui,
                    rect(x + 562.0, y + 18.0, w - 562.0, 36.0),
                    "One @folder each, original signatures",
                    Font::Regular.id(11.0),
                    kit::MUTED,
                    Align::Min,
                );
            } else {
                label(ui, x + 562.0, y, "Pack folder");
                kit::input(
                    ui,
                    rect(x + 562.0, y + 20.0, w - 562.0, 32.0),
                    "Pack folder",
                    &mut form.folder,
                    "@My_Mods",
                    false,
                );
            }
            let y = y + 64.0;
            kit::input(
                ui,
                rect(x, y, 400.0, 32.0),
                "Find installed mods",
                &mut form.search,
                "Search names and IDs",
                false,
            );
            for (index, name) in ["All", "Chosen"].into_iter().enumerate() {
                let at = rect(x + 416.0 + index as f32 * 80.0, y, 80.0, 32.0);
                if kit::tab(ui, at, name, None, form.only_chosen == (index == 1)) {
                    form.only_chosen = index == 1;
                }
            }
            let open: Vec<&str> = shown
                .iter()
                .map(|(item, _)| item.source.as_str())
                .filter(|source| !present.contains(source))
                .collect();
            let all = !open.is_empty() && open.iter().all(|source| form.chosen.contains(*source));
            if kit::button(if all { "Choose none" } else { "Choose all" })
                .enabled(!open.is_empty())
                .show(ui, rect(x + w - 108.0, y, 108.0, 32.0))
                .clicked()
            {
                let changed = open
                    .iter()
                    .filter(|source| form.chosen.contains(**source) == all);
                flip.extend(changed.map(|source| (*source).to_owned()));
            }
            let list = Rect::from_min_max(pos2(x, y + 42.0), pos2(x + w, area.bottom() - 86.0));
            kit::fill(ui, list, kit::CANVAS);
            if shown.is_empty() {
                let text = match (&installed, words.is_empty()) {
                    (None, _) => "Reading installed mods",
                    (_, false) => "Nothing matches the search",
                    _ => "No mods found on this computer",
                };
                empty(ui, list, text, kit::SECONDARY);
            }
            kit::scroll(ui, list, "browse-mods", |ui| {
                for (item, here) in &shown {
                    let (row, response) = kit::row(ui, 32.0, Sense::click());
                    if !ui.is_rect_visible(row) {
                        continue;
                    }
                    let added = present.contains(item.source.as_str());
                    let on = added || form.chosen.contains(&item.source);
                    kit::row_background(ui, row, false, false, response.hovered() && !added);
                    let flipped = kit::checkbox(
                        ui,
                        kit::inset(row, 12.0, 15.0, 15.0),
                        ("browse", &item.source),
                        &format!("Choose {}", item.name),
                        on,
                        !added,
                    );
                    let color = if added { kit::MUTED } else { kit::TEXT };
                    kit::text(
                        ui,
                        kit::inset(row, 38.0, 340.0, 32.0),
                        &item.name,
                        Font::Medium.id(12.0),
                        color,
                        Align::Min,
                    );
                    kit::text(
                        ui,
                        kit::inset(row, 390.0, 160.0, 32.0),
                        &item.source,
                        Font::Mono.id(10.5),
                        kit::MUTED,
                        Align::Min,
                    );
                    let (word, color) = if added {
                        ("In this modset", kit::MUTED)
                    } else if !here {
                        ("Not downloaded", kit::DANGER)
                    } else if item.own {
                        ("Own mod", kit::SECONDARY)
                    } else {
                        ("Workshop", kit::MUTED)
                    };
                    kit::text(
                        ui,
                        kit::inset_right(row, 16.0, 120.0, 32.0),
                        word,
                        Font::Medium.id(11.0),
                        color,
                        Align::Max,
                    );
                    if !added && (flipped || response.clicked()) {
                        flip.push(item.source.clone());
                    }
                }
            });
            if let Some(error) = &form.error {
                kit::text(
                    ui,
                    rect(x, area.bottom() - 80.0, w, 20.0),
                    error,
                    Font::Medium.id(11.5),
                    kit::DANGER,
                    Align::Min,
                );
            }
            let accept = format!("Add {}", kit::count(adding.len(), "Mod"));
            let ready = !adding.is_empty() && !form.target.trim().is_empty();
            (save, close) = answer(ui, area, &accept, ready);
            single = kit::button("Add by link or folder")
                .enabled(target.is_some())
                .show(ui, rect(x, area.bottom() - 54.0, 170.0, 34.0))
                .on_hover_text("For a mod that isn't in this list")
                .clicked();
        });
        for source in flip {
            if !form.chosen.remove(&source) {
                form.chosen.insert(source);
            }
        }
        if single
            && let Some(index) = self
                .config
                .modsets
                .iter()
                .position(|modset| modset.name.eq_ignore_ascii_case(form.target.trim()))
        {
            self.selected = index;
            return Some(Dialog::Mod(ModForm::new(
                index,
                &self.config.modsets[index],
                !self.config.paths.private_key.as_os_str().is_empty(),
            )));
        }
        // The pack belongs to the modset, so it changes along.
        if let Some(name) = retarget {
            let modset = self
                .config
                .modsets
                .iter()
                .find(|modset| modset.name.eq_ignore_ascii_case(name.trim()));
            form.folder = pack(modset, &name);
        }
        if save {
            let (target, folder) = (form.target.trim(), form.folder.trim());
            let separate = form.separate;
            let mut index = 0;
            if self.edit(|config| index = add(config, target, folder, separate, &adding)) {
                self.selected = index;
                self.screen = super::Screen::Modsets;
                let absent: Vec<String> = form
                    .absent
                    .iter()
                    .filter(|item| adding.contains(item))
                    .filter_map(|item| workshop_id(&item.source).map(str::to_owned))
                    .collect();
                let text = format!("{} added to {target}", kit::count(adding.len(), "mod"));
                if absent.is_empty() {
                    self.notify(Ok(text));
                } else {
                    // Ready for one click on the Workshop screen.
                    let count = kit::count(absent.len(), "mod");
                    self.flow.selected = absent.into_iter().collect();
                    self.workshop_tab = 2;
                    self.notify(Ok(format!(
                        "{text}. {count} not downloaded yet: use Update selected under Workshop"
                    )));
                }
                return None;
            }
            form.error = self.notice.as_ref().map(|notice| notice.text.clone());
        }
        (!close && !dismissed).then_some(Dialog::Browse(form))
    }
}

/// Lets the rows of a list be dragged to another place. Returns the row dropped on this one.
pub(super) fn reorder(
    ui: &egui::Ui,
    row: Rect,
    response: &egui::Response,
    list: egui::Id,
    index: usize,
) -> Option<usize> {
    response.dnd_set_drag_payload((list, index));
    let held = response.dnd_hover_payload::<(egui::Id, usize)>()?;
    let (from, source) = *held;
    if from != list || source == index {
        return None;
    }
    // The dragged row lands on the side it came from the other of.
    let y = if source < index {
        row.bottom() - 2.0
    } else {
        row.top()
    };
    ui.painter()
        .rect_filled(rect(row.left(), y, row.width(), 2.0), 0.0, kit::ACCENT);
    response
        .dnd_release_payload::<(egui::Id, usize)>()
        .map(|held| held.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str, source: &str) -> Installed {
        Installed {
            name: name.into(),
            source: source.into(),
            own: false,
            file: name.ends_with(".pbo"),
        }
    }

    #[test]
    fn folder_names_are_safe() {
        assert_eq!(folder_name("@CBA_A3"), "@CBA_A3");
        assert_eq!(folder_name(" RHS: AFRF / 0.5 "), "@RHS AFRF 0.5");
        assert_eq!(folder_name("What?.."), "@What");
    }

    #[test]
    fn adds_to_new_and_existing_modsets() {
        let mut config = Config::default();
        let items = [item("CBA_A3", "450814997"), item("one.pbo", "one.pbo")];
        assert_eq!(add(&mut config, "Pack", "@Pack", false, &items), 0);
        assert_eq!(config.modsets[0].outputs.len(), 1);
        assert_eq!(config.modsets[0].outputs[0].mods[0].copy, Copy::Addons);
        assert_eq!(config.modsets[0].outputs[0].mods[1].copy, Copy::File);

        // Separate folders never collide with ones that exist.
        assert_eq!(add(&mut config, "pack", "", true, &items[..1]), 0);
        assert_eq!(add(&mut config, "Other", "", true, &items[..1]), 1);
        assert_eq!(config.modsets[0].outputs[1].folder, "@CBA_A3");
        assert_eq!(config.modsets[1].outputs[0].folder, "@CBA_A3 2");
        assert_eq!(config.modsets[1].outputs[0].mods[0].copy, Copy::Mod);
    }
}
