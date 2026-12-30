//! Mods, Workshop, Builds, Server Keys, Links and Settings, and the layout every screen shares.

use std::sync::atomic::Ordering;

use chrono::{DateTime, Local};
use eframe::egui::{self, Align, Color32, Rect, Sense, Ui, pos2};

use super::{
    App, Status,
    browse::reorder,
    contents::frame,
    dialogs::{Action, Dialog, LinkForm, ModForm},
    flow::Overlay,
    format_bytes,
    kit::{self, Font, rect},
    scope, when,
};
use crate::{
    config::{Copy, Outcome},
    server::{self, KeyState, LinkState},
};

/// Space under the title of a setup step.
pub(super) fn body(ui: &Ui) -> Rect {
    let full = ui.max_rect();
    Rect::from_min_max(
        pos2(20.0, 124.0),
        pos2(full.width() - 20.0, full.height() - 104.0),
    )
}

pub(super) fn pane(ui: &Ui, area: Rect, title: &str, right: &str) {
    pane_with_actions(ui, area, title, right, 0.0);
}

/// Reserve the trailing controls before laying out the title and summary.
pub(super) fn pane_with_actions(ui: &Ui, area: Rect, title: &str, right: &str, actions: f32) {
    kit::fill(ui, area, kit::SURFACE);
    let available = area.width() - 32.0 - actions;
    let title_width = ui.fonts(|f| {
        f.layout_no_wrap(title.into(), Font::Semi.id(11.5), kit::TEXT)
            .size()
            .x
    });
    let limit = if right.is_empty() {
        available
    } else {
        available * 0.46
    };
    let width = (title_width + 24.0).clamp(140.0, limit.max(140.0));
    let tab = rect(area.left() + 16.0, area.top() + 8.0, width, 28.0);
    kit::fill(ui, tab, kit::INPUT);
    kit::fill(
        ui,
        rect(tab.left(), tab.bottom() - 2.0, tab.width(), 2.0),
        kit::ACCENT,
    );
    kit::text(
        ui,
        tab.shrink2(egui::vec2(8.0, 0.0)),
        title,
        Font::Semi.id(11.5),
        kit::TEXT,
        Align::Center,
    );
    let info = rect(
        tab.right() + 12.0,
        area.top() + 4.0,
        available - width - 12.0,
        36.0,
    );
    kit::caption(ui, info, right, Align::Max);
}

pub(super) fn pane_foot(ui: &Ui, area: Rect, left: &str, right: &str) {
    let y = area.bottom() - 36.0;
    let available = area.width() - 32.0;
    let right_width = ui
        .fonts(|f| {
            f.layout_no_wrap(right.into(), Font::Medium.id(11.0), kit::SECONDARY)
                .size()
                .x
                .ceil()
        })
        .min(available * 0.60);
    let left_width = if right.is_empty() {
        available
    } else {
        available - right_width - 12.0
    };
    kit::text(
        ui,
        rect(area.left() + 16.0, y, left_width, 36.0),
        left,
        Font::Regular.id(11.0),
        kit::SECONDARY,
        Align::Min,
    );
    kit::text(
        ui,
        rect(area.right() - 16.0 - right_width, y, right_width, 36.0),
        right,
        Font::Medium.id(11.0),
        kit::SECONDARY,
        Align::Max,
    );
}

pub(super) fn list_area(area: Rect, top: f32) -> Rect {
    Rect::from_min_max(
        pos2(area.left(), area.top() + top),
        pos2(area.right(), area.bottom() - 38.0),
    )
}

/// Centred words for an empty or failed list.
pub(super) fn empty(ui: &Ui, area: Rect, text: &str, color: Color32) {
    kit::paragraph(
        ui,
        area.shrink2(egui::vec2(20.0, 8.0)),
        text,
        Font::Regular.id(12.0),
        color,
        Align::Center,
    );
}

/// Room that `detail_header` and `detail_tabs` take at the top of a pane.
pub(super) const HEADER: f32 = 58.0;
pub(super) const TABS: f32 = 98.0;

/// Name and state of what a pane shows. Leaves `actions` free for buttons on the right.
pub(super) fn detail_header(
    ui: &Ui,
    area: Rect,
    title: &str,
    (status, color): (&str, Color32),
    actions: f32,
) {
    kit::fill(ui, area, kit::SURFACE);
    let (x, width) = (area.left() + 18.0, area.width() - 36.0 - actions);
    kit::text(
        ui,
        rect(x, area.top() + 9.0, width, 24.0),
        title,
        Font::Semi.id(17.0),
        kit::TEXT,
        Align::Min,
    );
    kit::text(
        ui,
        rect(x, area.top() + 34.0, width, 18.0),
        status,
        Font::Regular.id(11.5),
        color,
        Align::Min,
    );
}

/// The menu with everything that isn't needed every day, at the top right of a pane.
pub(super) fn more_menu(ui: &Ui, area: Rect, items: &[(&str, &str, bool)]) -> Option<usize> {
    kit::menu(
        ui,
        rect(area.right() - 54.0, area.top() + 12.0, 36.0, 34.0),
        kit::icon_button("more-dots", "More"),
        items,
    )
}

/// Tabs under a `detail_header`. Returns the one that was clicked.
pub(super) fn detail_tabs(
    ui: &Ui,
    area: Rect,
    tabs: &[(&str, f32)],
    active: usize,
) -> Option<usize> {
    let (mut x, mut picked) = (area.left() + 10.0, None);
    for (index, (label, width)) in tabs.iter().enumerate() {
        let at = rect(x, area.top() + 60.0, *width, 36.0);
        if kit::tab(ui, at, label, None, index == active) {
            picked = Some(index);
        }
        x += width;
    }
    kit::fill(
        ui,
        rect(area.left(), area.top() + 96.0, area.width(), 1.0),
        kit::BORDER,
    );
    picked
}

struct Column(&'static str, f32, f32, Align);

fn columns(ui: &Ui, area: Rect, columns: &[Column]) {
    for Column(label, x, width, align) in columns {
        kit::caption(
            ui,
            rect(area.left() + x, area.top() + 46.0, *width, 28.0),
            label,
            *align,
        );
    }
    ui.painter().rect_filled(
        rect(
            area.left() + 16.0,
            area.top() + 74.0,
            area.width() - 32.0,
            1.0,
        ),
        0.0,
        kit::BORDER,
    );
}

enum RowAction {
    Toggle(usize, Vec<usize>, bool),
    ToggleServerOnly(usize),
    Fold(String),
    Edit(usize, usize),
    Move(usize, usize, usize),
    /// Puts a dragged mod where another one is.
    Drop(usize, usize, usize),
    Build(String),
}

impl App {
    // ---------- modsets ----------

    pub(super) fn modsets_screen(&mut self, ui: &mut Ui) {
        let area = frame(ui);
        let summaries: Vec<_> = self
            .config
            .modsets
            .iter()
            .map(|modset| self.summary(modset))
            .collect();
        let left = Rect::from_min_max(area.min, pos2(area.left() + 300.0, area.bottom()));
        pane_with_actions(ui, left, "Modsets", "", 84.0);
        let new = kit::menu(
            ui,
            rect(left.right() - 86.0, left.top() + 8.0, 70.0, 28.0),
            kit::button("New").icon("plus").size(11.0),
            &[
                ("Empty modset", "Then add mods to it", true),
                (
                    "Import launcher preset",
                    "A mod list from the Arma 3 Launcher",
                    true,
                ),
            ],
        );
        match new {
            Some(0) => self.dialog = Some(Dialog::Modset(String::new())),
            Some(1) => self.pick_preset(),
            _ => {}
        }
        let mut select = None;
        kit::scroll(ui, list_area(left, 44.0), "modsets", |ui| {
            for (index, (status, color)) in summaries.iter().enumerate() {
                let modset = &self.config.modsets[index];
                let (row, response) = kit::row(ui, 62.0, Sense::click());
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &modset.name)
                });
                let on = index == self.selected;
                kit::row_background(ui, row, on, on, response.hovered());
                kit::icon(
                    ui,
                    kit::inset(row, 18.0, 16.0, 16.0),
                    "layers",
                    if on { kit::ACCENT } else { kit::SECONDARY },
                );
                let font = if on { Font::Semi } else { Font::Medium };
                let text = |y: f32, height: f32| {
                    rect(
                        row.left() + 46.0,
                        row.top() + y,
                        row.width() - 172.0,
                        height,
                    )
                };
                kit::text(
                    ui,
                    text(11.0, 20.0),
                    &modset.name,
                    font.id(12.5),
                    kit::TEXT,
                    Align::Min,
                );
                let sources = modset
                    .outputs
                    .iter()
                    .map(|output| output.active().count())
                    .sum();
                let info = format!(
                    "{}  ·  {}",
                    kit::count(sources, "source"),
                    kit::count(
                        modset
                            .outputs
                            .iter()
                            .filter(|output| output.active().next().is_some())
                            .count(),
                        "output"
                    )
                );
                kit::text(
                    ui,
                    text(31.0, 18.0),
                    &info,
                    Font::Regular.id(11.0),
                    kit::MUTED,
                    Align::Min,
                );
                let width = kit::text(
                    ui,
                    kit::inset_right(row, 16.0, 100.0, 62.0),
                    status,
                    Font::Semi.id(11.0),
                    *color,
                    Align::Max,
                );
                if *color != kit::MUTED {
                    kit::dot(
                        ui,
                        pos2(row.right() - 28.0 - width, row.center().y),
                        6.0,
                        *color,
                    );
                }
                if response.clicked() {
                    select = Some(index);
                }
            }
        });
        if let Some(index) = select {
            self.selected = index;
        }
        pane_foot(ui, left, &kit::count(summaries.len(), "modset"), "");
        self.contents(
            ui,
            Rect::from_min_max(pos2(left.right() + 16.0, area.top()), area.max),
        );
    }

    fn contents(&mut self, ui: &mut Ui, area: Rect) {
        let Some(modset) = self.config.modsets.get(self.selected) else {
            kit::fill(ui, area, kit::SURFACE);
            empty(ui, area, "Make a modset to begin", kit::SECONDARY);
            return;
        };
        let summary = self.summary(modset);
        detail_header(ui, area, &modset.name, (&summary.0, summary.1), 180.0);
        kit::fill(
            ui,
            rect(area.left(), area.top() + HEADER, area.width(), 1.0),
            kit::BORDER,
        );
        let mut dialog = None;
        let mut browse = false;
        if kit::button("Add mods")
            .icon("plus")
            .show(
                ui,
                rect(area.right() - 172.0, area.top() + 12.0, 108.0, 34.0),
            )
            .clicked()
        {
            browse = true;
        }
        let changed: Vec<usize> = (0..self.config.modsets.len())
            .filter(|index| self.scan.is_some() && self.changes(&self.config.modsets[*index]) > 0)
            .collect();
        let restorable = self
            .scan
            .as_ref()
            .is_some_and(|scan| scan.restorable.contains(&modset.name));
        let more = more_menu(
            ui,
            area,
            &[
                ("Preview build", "What a build would change", true),
                (
                    "Build all changed",
                    &format!("{} changed", kit::count(changed.len(), "modset")),
                    !changed.is_empty() && !self.busy(),
                ),
                (
                    "Check required mods",
                    "Ask Steam which other mods these need",
                    true,
                ),
                (
                    "Restore previous build",
                    "Go back after a bad update",
                    restorable && !self.busy(),
                ),
                ("Duplicate modset", "", true),
                ("Rescan", "Look for changed files again", !self.scanning),
                ("Remove modset", "", true),
            ],
        );
        if more == Some(6) {
            dialog = Some(Dialog::Confirm(Action::RemoveModset(modset.name.clone())));
        }
        if more == Some(3) {
            dialog = Some(Dialog::Confirm(Action::Restore(modset.name.clone())));
        }

        let searching = !self.search.trim().is_empty();
        let ready = self.scan.is_some() && !self.busy();
        let mut action = None;
        kit::scroll(ui, list_area(area, HEADER + 6.0), "contents", |ui| {
            for (o, output) in modset.outputs.iter().enumerate() {
                let visible: Vec<usize> = (0..output.mods.len())
                    .filter(|index| {
                        self.found(&output.mods[*index].name, &output.mods[*index].source)
                    })
                    .collect();
                if searching && visible.is_empty() {
                    continue;
                }
                let open = searching || !self.toggled.contains(&output.folder);
                let active = output.active().count();
                let (row, response) = kit::row(ui, 38.0, Sense::click());
                kit::row_background(ui, row, false, false, response.hovered());
                let glyph = if open {
                    "chevron-down"
                } else {
                    "chevron-right"
                };
                kit::icon(ui, kit::inset(row, 14.0, 14.0, 14.0), glyph, kit::SECONDARY);
                let all = kit::checkbox(
                    ui,
                    kit::inset(row, 34.0, 14.0, 14.0),
                    ("output", o),
                    &output.folder,
                    active > 0,
                    true,
                );
                if all {
                    action = Some(RowAction::Toggle(
                        o,
                        (0..output.mods.len()).collect(),
                        active == 0,
                    ));
                }
                kit::icon(
                    ui,
                    kit::inset(row, 58.0, 15.0, 15.0),
                    if open { "folder-open" } else { "folder" },
                    kit::TEXT,
                );
                kit::text(
                    ui,
                    kit::inset(row, 82.0, row.width() - 370.0, 38.0),
                    &output.folder,
                    Font::Semi.id(12.5),
                    kit::TEXT,
                    Align::Min,
                );
                let signed = output.active().any(|item| item.sign);
                let info = format!(
                    "{active} of {}{}",
                    output.mods.len(),
                    if output.server_only {
                        "  ·  Server-Only"
                    } else if signed {
                        "  ·  Signed"
                    } else {
                        "  ·  Original signatures"
                    }
                );
                kit::text(
                    ui,
                    kit::inset_right(row, 56.0, 220.0, 38.0),
                    &info,
                    Font::Regular.id(11.0),
                    if output.server_only {
                        kit::ACCENT
                    } else {
                        kit::MUTED
                    },
                    Align::Max,
                );
                let options = kit::menu(
                    ui,
                    kit::inset_right(row, 14.0, 30.0, 26.0),
                    kit::icon_button("more-dots", "Folder options").salt(("folder", o)),
                    &[
                        ("Build only this folder", "", ready && active > 0),
                        if output.server_only {
                            ("Share with players", "Goes into repositories again", true)
                        } else {
                            ("Make server-only", "Never goes to players", true)
                        },
                    ],
                );
                if options == Some(1) {
                    action = Some(RowAction::ToggleServerOnly(o));
                } else if options == Some(0) {
                    action = Some(RowAction::Build(output.folder.clone()));
                } else if response.clicked() && !all {
                    action = Some(RowAction::Fold(output.folder.clone()));
                }
                if !open {
                    continue;
                }
                let mut groups: Vec<&str> = Vec::new();
                for index in &visible {
                    let group = output.mods[*index].group.as_str();
                    if !groups.contains(&group) {
                        groups.push(group);
                    }
                }
                // Seasonal switches first, so they stay in view above long lists.
                groups.sort_by_key(|group| group.is_empty());
                for group in groups {
                    let members: Vec<usize> = visible
                        .iter()
                        .copied()
                        .filter(|index| output.mods[*index].group == group)
                        .collect();
                    let mut indent = 58.0;
                    if !group.is_empty() {
                        indent = 82.0;
                        // Groups start folded: they are switched as a whole.
                        let id = format!("{}/{group}", output.folder);
                        let open = searching || self.toggled.contains(&id);
                        let on = members
                            .iter()
                            .filter(|index| output.mods[**index].enabled)
                            .count();
                        let (row, response) = kit::row(ui, 35.0, Sense::click());
                        kit::row_background(ui, row, false, false, response.hovered());
                        kit::icon(
                            ui,
                            kit::inset(row, 36.0, 14.0, 14.0),
                            if open {
                                "chevron-down"
                            } else {
                                "chevron-right"
                            },
                            kit::SECONDARY,
                        );
                        let flipped = kit::checkbox(
                            ui,
                            kit::inset(row, 58.0, 14.0, 14.0),
                            ("group", &id),
                            group,
                            on > 0,
                            true,
                        );
                        kit::text(
                            ui,
                            kit::inset(row, 82.0, 240.0, 35.0),
                            group,
                            Font::Medium.id(12.0),
                            if on > 0 { kit::TEXT } else { kit::MUTED },
                            Align::Min,
                        );
                        kit::text(
                            ui,
                            kit::inset_right(row, 16.0, 240.0, 35.0),
                            &format!("Seasonal  ·  {on} of {} on", members.len()),
                            Font::Regular.id(11.0),
                            kit::MUTED,
                            Align::Max,
                        );
                        if flipped {
                            action = Some(RowAction::Toggle(o, members.clone(), on == 0));
                        } else if response.clicked() {
                            action = Some(RowAction::Fold(id));
                        }
                        if !open {
                            continue;
                        }
                    }
                    for (place, index) in members.iter().copied().enumerate() {
                        let item = &output.mods[index];
                        let (row, response) = kit::row(ui, 35.0, Sense::click_and_drag());
                        response.widget_info(|| {
                            egui::WidgetInfo::labeled(
                                egui::WidgetType::Button,
                                true,
                                format!("Edit {}", item.name),
                            )
                        });
                        // The arrows sit on the row, so ask for the pointer and not the row's hover.
                        let hot = ui.rect_contains_pointer(row);
                        kit::row_background(ui, row, false, false, hot);
                        if !searching {
                            let list = egui::Id::new(("mods", &output.folder, group));
                            if let Some(from) = reorder(ui, row, &response, list, index) {
                                action = Some(RowAction::Drop(o, from, index));
                            }
                        }
                        let flipped = kit::checkbox(
                            ui,
                            kit::inset(row, indent, 14.0, 14.0),
                            ("mod", o, index),
                            &item.name,
                            item.enabled,
                            true,
                        );
                        let color = if item.enabled { kit::TEXT } else { kit::MUTED };
                        let source_x = (row.width() - 500.0).clamp(250.0, 310.0);
                        kit::text(
                            ui,
                            Rect::from_min_max(
                                pos2(row.left() + indent + 24.0, row.top()),
                                pos2(row.left() + source_x - 10.0, row.bottom()),
                            ),
                            &item.name,
                            Font::Medium.id(12.0),
                            color,
                            Align::Min,
                        );
                        kit::text(
                            ui,
                            kit::inset(row, source_x, row.width() - source_x - 280.0, 35.0),
                            &item.source,
                            Font::Mono.id(10.5),
                            kit::MUTED,
                            Align::Min,
                        );
                        let mode = match item.copy {
                            Copy::File => "One file".to_owned(),
                            Copy::Pbos | Copy::Addons if item.into.is_empty() => "Merged".into(),
                            _ => item.into.clone(),
                        };
                        let mode = match item.exclude.len() {
                            0 => mode,
                            count => format!("{mode}, {count} excluded"),
                        };
                        kit::text(
                            ui,
                            kit::inset_right(row, 140.0, 132.0, 35.0),
                            &mode,
                            Font::Regular.id(11.0),
                            if item.enabled {
                                kit::SECONDARY
                            } else {
                                kit::MUTED
                            },
                            Align::Min,
                        );
                        let mut moved = false;
                        if hot && !searching {
                            for (glyph, label, x, other) in [
                                ("arrow-up", "Earlier", 112.0, place.checked_sub(1)),
                                ("arrow-down", "Later", 86.0, Some(place + 1)),
                            ] {
                                let other = other.and_then(|other| members.get(other));
                                let button = kit::icon_button(glyph, label)
                                    .salt((o, index))
                                    .enabled(other.is_some());
                                if button
                                    .show(ui, kit::inset_right(row, x, 24.0, 24.0))
                                    .clicked()
                                    && let Some(other) = other
                                {
                                    action = Some(RowAction::Move(o, index, *other));
                                    moved = true;
                                }
                            }
                        }
                        let (word, color) = match self.status(modset, output, item) {
                            Status::Off => ("Off", kit::MUTED),
                            Status::Checking => ("Checking", kit::MUTED),
                            Status::Missing => ("Missing", kit::DANGER),
                            Status::Current => ("Current", kit::MUTED),
                            Status::Changed if !self.state.built.contains_key(&modset.name) => {
                                ("New", kit::MUTED)
                            }
                            Status::Changed => ("Changed", kit::ACCENT),
                        };
                        kit::text(
                            ui,
                            kit::inset_right(row, 16.0, 66.0, 35.0),
                            word,
                            Font::Semi.id(10.5),
                            color,
                            Align::Max,
                        );
                        if flipped {
                            action = Some(RowAction::Toggle(o, vec![index], !item.enabled));
                        } else if response.clicked() && !moved {
                            action = Some(RowAction::Edit(o, index));
                        }
                    }
                }
            }
        });
        let plan = self
            .scan
            .as_ref()
            .and_then(|scan| scan.plans.get(&modset.name));
        let (clashes, error) = match plan {
            Some(Ok(plan)) => (plan.clashes.len(), String::new()),
            Some(Err(error)) => (0, error.clone()),
            None => (0, String::new()),
        };
        pane_foot(
            ui,
            area,
            "Drag mods to reorder them. Later mods win when file names clash",
            &error,
        );
        if clashes > 0
            && kit::button(&kit::count(clashes, "clash"))
                .icon("warning")
                .size(11.0)
                .show(
                    ui,
                    rect(area.right() - 136.0, area.bottom() - 31.0, 120.0, 26.0),
                )
                .on_hover_text("Show PBOs that are in two mods, and which one wins")
                .clicked()
        {
            self.flow.overlay = Some(Overlay::Clashes(self.selected));
        }

        let selected = self.selected;
        match action {
            Some(RowAction::Toggle(o, items, on)) => {
                self.edit(|config| {
                    for index in items {
                        config.modsets[selected].outputs[o].mods[index].enabled = on;
                    }
                });
            }
            Some(RowAction::ToggleServerOnly(o)) => {
                self.edit(|config| {
                    let output = &mut config.modsets[selected].outputs[o];
                    output.server_only = !output.server_only;
                });
            }
            Some(RowAction::Fold(id)) => {
                if !self.toggled.remove(&id) {
                    self.toggled.insert(id);
                }
            }
            Some(RowAction::Edit(o, index)) => {
                dialog = Some(Dialog::Mod(ModForm::edit(
                    selected,
                    o,
                    index,
                    &self.config.modsets[selected],
                )));
            }
            Some(RowAction::Move(o, from, to)) => {
                self.edit(|config| config.modsets[selected].outputs[o].mods.swap(from, to));
            }
            Some(RowAction::Drop(o, from, to)) => {
                self.edit(|config| {
                    let mods = &mut config.modsets[selected].outputs[o].mods;
                    let item = mods.remove(from);
                    mods.insert(to, item);
                });
            }
            Some(RowAction::Build(folder)) => self.request_build(selected, Some(folder)),
            None => {}
        }
        if dialog.is_some() {
            self.dialog = dialog;
        }
        if browse {
            self.browse(Vec::new(), String::new());
        }
        match more {
            Some(0) => self.flow.overlay = Some(Overlay::Build(selected)),
            Some(1) => {
                for index in changed {
                    let modset = &self.config.modsets[index];
                    let name = modset.name.clone();
                    if self.missing(modset).is_empty() {
                        self.build(name, None, false);
                    } else {
                        self.notify(Err(format!("{name} was left out because mods are missing")));
                    }
                }
            }
            Some(2) => {
                self.ask_requirements(selected);
                self.flow.overlay = Some(Overlay::Requires(selected));
            }
            Some(4) => {
                let mut index = None;
                if self.edit(|config| index = config.duplicate_modset(selected))
                    && let Some(index) = index
                {
                    self.selected = index;
                }
            }
            Some(5) => self.rescan(),
            _ => {}
        }
    }

    // ---------- workshop ----------

    pub(super) fn workshop_screen(&mut self, ui: &mut Ui) {
        let area = frame(ui);
        // Newer than the last build of any modset that uses it.
        let attention = |app: &Self, id: &str| {
            let mut worst = None;
            for modset in &app.config.modsets {
                for output in &modset.outputs {
                    for item in output
                        .active()
                        .filter(|item| item.workshop_id() == Some(id))
                    {
                        match app.status(modset, output, item) {
                            Status::Missing => return Some(Status::Missing),
                            Status::Changed if app.state.built.contains_key(&modset.name) => {
                                worst = Some(Status::Changed)
                            }
                            _ => {}
                        }
                    }
                }
            }
            worst
        };
        let mut lists: [Vec<(usize, Option<Status>)>; 3] = Default::default();
        for (index, item) in self
            .scan
            .iter()
            .flat_map(|scan| scan.workshop.iter().enumerate())
        {
            let gone = item.modified.is_none() && !item.used_in.is_empty();
            let state = if gone {
                Some(Status::Missing)
            } else {
                attention(self, &item.id)
            };
            lists[usize::from(item.used_in.is_empty())].push((index, state));
            if state.is_some() {
                lists[2].push((index, state));
            }
        }
        let total = lists[0].len() + lists[1].len();
        detail_header(
            ui,
            area,
            "Workshop mods",
            (
                &format!(
                    "{} on this computer or in a modset",
                    kit::count(total, "mod")
                ),
                kit::SECONDARY,
            ),
            54.0,
        );
        match more_menu(
            ui,
            area,
            &[
                ("Rescan", "", !self.scanning),
                ("Open Workshop folder", "", true),
            ],
        ) {
            Some(0) => self.rescan(),
            Some(1) => {
                let path = self.config.paths.workshop.clone();
                self.open_folder(&path);
            }
            _ => {}
        }
        let unused = format!("Unused ({})", lists[1].len());
        let attention = format!("Attention ({})", lists[2].len());
        let tabs = [
            ("In Use", 76.0),
            (unused.as_str(), 104.0),
            (attention.as_str(), 116.0),
        ];
        if let Some(tab) = detail_tabs(ui, area, &tabs, self.workshop_tab) {
            self.workshop_tab = tab;
        }
        // The dock updates every mod in use when none is picked.
        self.flow.used = self
            .scan
            .iter()
            .flat_map(|scan| {
                lists[0]
                    .iter()
                    .map(|(index, _)| scan.workshop[*index].id.clone())
            })
            .collect();
        let mut list = std::mem::take(&mut lists[self.workshop_tab]);
        list.sort_by_key(|(_, state)| match state {
            Some(Status::Missing) => 0,
            Some(_) => 1,
            None => 2,
        });
        // The table starts under the tabs and draws its own header 44 points down.
        let area = Rect::from_min_max(area.min + egui::vec2(0.0, TABS - 44.0), area.max);
        // While SteamCMD runs, the dock shows it.
        let ended = self
            .steam_job
            .as_ref()
            .filter(|job| !job.running)
            .and_then(|job| job.log.last());
        let steam_banner_h = if let Some(last) = ended {
            let box_r = rect(
                area.left() + 16.0,
                area.top() + 52.0,
                area.width() - 32.0,
                30.0,
            );
            kit::fill(ui, box_r, kit::CANVAS);
            kit::text(
                ui,
                box_r.shrink2(egui::vec2(10.0, 5.0)),
                last,
                Font::Mono.id(10.5),
                kit::SECONDARY,
                Align::Min,
            );
            40.0
        } else {
            0.0
        };
        let used = area.width() - 530.0 - 380.0;
        let col_area = Rect::from_min_max(pos2(area.left(), area.top() + steam_banner_h), area.max);
        columns(
            ui,
            col_area,
            &[
                Column("Mod", 36.0, 330.0, Align::Min),
                Column("Workshop ID", 380.0, 130.0, Align::Min),
                Column("Used in", 530.0, used, Align::Min),
                Column("Updated on disk", area.width() - 366.0, 170.0, Align::Min),
                Column("Status", area.width() - 176.0, 160.0, Align::Max),
            ],
        );
        let mut open = None;
        let rows = list_area(area, 78.0 + steam_banner_h);
        if let Some(scan) = &self.scan {
            let shown: Vec<_> = list
                .into_iter()
                .filter(|(index, _)| {
                    self.found(&scan.workshop[*index].name, &scan.workshop[*index].id)
                })
                .collect();
            if shown.is_empty() {
                empty(ui, rows, "No mods here", kit::SECONDARY);
            }
            kit::scroll(ui, rows, "workshop", |ui| {
                for (index, state) in shown {
                    let item = &scan.workshop[index];
                    let (row, response) = kit::row(ui, 39.0, Sense::click());
                    kit::row_background(ui, row, state.is_some(), false, response.hovered());
                    let (word, color) = match state {
                        Some(Status::Missing) => ("Missing", kit::DANGER),
                        Some(_) => ("Newer than build", kit::ACCENT),
                        None if item.used_in.is_empty() => ("Not in a modset", kit::MUTED),
                        None => ("On disk", kit::MUTED),
                    };
                    let checked = self.flow.selected.contains(&item.id);
                    if kit::checkbox(
                        ui,
                        kit::inset(row, 14.0, 16.0, 16.0),
                        &item.id,
                        &format!("Select {} for update", item.name),
                        checked,
                        true,
                    ) {
                        if !checked {
                            self.flow.selected.insert(item.id.clone());
                        } else {
                            self.flow.selected.remove(&item.id);
                        }
                    }
                    kit::text(
                        ui,
                        kit::inset(row, 36.0, 330.0, 39.0),
                        &item.name,
                        Font::Medium.id(12.0),
                        kit::TEXT,
                        Align::Min,
                    );
                    kit::text(
                        ui,
                        kit::inset(row, 380.0, 130.0, 39.0),
                        &item.id,
                        Font::Mono.id(10.5),
                        kit::MUTED,
                        Align::Min,
                    );
                    let users: Vec<_> = item.used_in.iter().map(String::as_str).collect();
                    kit::text(
                        ui,
                        kit::inset(row, 530.0, used, 39.0),
                        &users.join(", "),
                        Font::Regular.id(11.0),
                        kit::SECONDARY,
                        Align::Min,
                    );
                    let date = item.modified.map_or("Not on disk".into(), |time| {
                        when(DateTime::<Local>::from(time).timestamp())
                    });
                    kit::text(
                        ui,
                        kit::inset(row, row.width() - 366.0, 170.0, 39.0),
                        &date,
                        Font::Regular.id(11.0),
                        kit::SECONDARY,
                        Align::Min,
                    );
                    kit::text(
                        ui,
                        kit::inset_right(row, 16.0, 160.0, 39.0),
                        word,
                        Font::Medium.id(11.0),
                        color,
                        Align::Max,
                    );
                    if response
                        .on_hover_text("Select for download or add to a modset")
                        .clicked()
                    {
                        // A second click lets go of it.
                        self.flow.workshop = if self.flow.workshop == item.id {
                            String::new()
                        } else {
                            item.id.clone()
                        };
                    }
                    if ui.rect_contains_pointer(row)
                        && kit::icon_button("external-link", "View Workshop page")
                            .salt(index)
                            .show(ui, kit::inset_right(row, 150.0, 24.0, 24.0))
                            .clicked()
                    {
                        open = Some(item.id.clone());
                    }
                }
            });
        } else {
            empty(ui, rows, "Reading the Workshop folder", kit::SECONDARY);
        }
        pane_foot(
            ui,
            area,
            &self.config.paths.workshop.display().to_string(),
            "Steam downloads the updates",
        );
        if let Some(id) = open {
            self.open(format!("steam://url/CommunityFilePage/{id}"));
        }
    }

    // ---------- builds ----------

    pub(super) fn builds_screen(&mut self, ui: &mut Ui) {
        let area = frame(ui);
        let left = Rect::from_min_max(area.min, pos2(area.left() + 360.0, area.bottom()));
        pane_with_actions(ui, left, "History", "", 50.0);
        let previous = self.scan.as_ref().map_or(0, |scan| scan.previous_bytes);
        let more = kit::menu(
            ui,
            rect(left.right() - 50.0, left.top() + 8.0, 34.0, 28.0),
            kit::icon_button("more-dots", "More"),
            &[
                ("Open log folder", "", true),
                (
                    "Clean backups",
                    &if previous > 0 {
                        format!("Previous builds use {}", format_bytes(previous))
                    } else {
                        "No previous builds are kept".into()
                    },
                    previous > 0 && !self.busy(),
                ),
            ],
        );
        match more {
            Some(0) => {
                let path = self.folder.join("logs");
                self.open_folder(&path);
            }
            Some(1) => self.dialog = Some(Dialog::Confirm(Action::CleanBackups(previous))),
            _ => {}
        }
        if self.state.history.is_empty() {
            empty(ui, left, "Builds will be listed here", kit::SECONDARY);
        }
        let mut inspect_record = None;
        kit::scroll(ui, list_area(left, 44.0), "history", |ui| {
            for record in &self.state.history {
                let (row, response) = kit::row(ui, 62.0, Sense::click());
                let (word, color) = match record.result {
                    Outcome::Built => ("Built", kit::MUTED),
                    Outcome::Restored => ("Restored", kit::MUTED),
                    Outcome::Stopped => ("Stopped", kit::DANGER),
                };
                kit::row_background(ui, row, false, false, response.hovered());
                kit::dot(
                    ui,
                    pos2(row.left() + 23.0, row.center().y),
                    6.0,
                    if color == kit::MUTED {
                        kit::TEXT
                    } else {
                        color
                    },
                );
                kit::text(
                    ui,
                    rect(row.left() + 40.0, row.top() + 11.0, 220.0, 20.0),
                    &record.modset,
                    Font::Medium.id(12.5),
                    kit::TEXT,
                    Align::Min,
                );
                let info = format!("{}  ·  {}", when(record.at), record.detail);
                kit::text(
                    ui,
                    rect(row.left() + 40.0, row.top() + 31.0, 226.0, 18.0),
                    &info,
                    Font::Regular.id(11.0),
                    kit::MUTED,
                    Align::Min,
                );
                kit::text(
                    ui,
                    kit::inset_right(row, 16.0, 76.0, 62.0),
                    word,
                    Font::Semi.id(11.0),
                    color,
                    Align::Max,
                );
                if response.on_hover_text(&record.detail).clicked() {
                    inspect_record = Some(record.clone());
                }
            }
        });
        if let Some(record) = inspect_record {
            self.open_history_log(&record);
        }

        let right = Rect::from_min_max(pos2(left.right() + 16.0, area.top()), area.max);
        kit::fill(ui, right, kit::SURFACE);
        if let Some((title, lines)) = self.viewed_log.clone() {
            let (x, width) = (right.left() + 24.0, right.width() - 48.0);
            kit::text(
                ui,
                rect(x, right.top() + 16.0, width - 140.0, 26.0),
                &title,
                Font::Bold.id(16.0),
                kit::TEXT,
                Align::Min,
            );
            if kit::button("Close Log")
                .size(11.0)
                .show(
                    ui,
                    rect(right.right() - 118.0, right.top() + 14.0, 94.0, 28.0),
                )
                .clicked()
            {
                self.viewed_log = None;
            }
            let log_box = Rect::from_min_max(
                pos2(x, right.top() + 54.0),
                pos2(x + width, right.bottom() - 24.0),
            );
            kit::fill(ui, log_box, kit::CANVAS);
            let mut child = ui
                .new_child(egui::UiBuilder::new().max_rect(log_box.shrink2(egui::vec2(14.0, 8.0))));
            child.set_clip_rect(log_box);
            child.spacing_mut().item_spacing = egui::Vec2::ZERO;
            egui::ScrollArea::vertical()
                .id_salt("history-log-view")
                .auto_shrink([false, false])
                .show(&mut child, |ui| {
                    for line in &lines {
                        let (row, _) = kit::row(ui, 20.0, Sense::hover());
                        kit::text(
                            ui,
                            row,
                            line,
                            Font::Mono.id(10.5),
                            kit::SECONDARY,
                            Align::Min,
                        );
                    }
                });
            return;
        }
        let Some(job) = &self.job else {
            empty(
                ui,
                right,
                "Nothing has been built since the app started",
                kit::SECONDARY,
            );
            return;
        };
        let (x, width) = (right.left() + 24.0, right.width() - 48.0);
        let name = job.only.as_ref().unwrap_or(&job.modset);
        let verb = if job.steps.len() == crate::release::STEPS.len() {
            "released"
        } else {
            "built"
        };
        let (title, detail, color) = match &job.result {
            None => (
                job.title(),
                "The live modset stays untouched until the last step.",
                kit::SECONDARY,
            ),
            Some(Ok(detail)) => (format!("{name} is {verb}"), detail.as_str(), kit::SECONDARY),
            Some(Err(error)) => (
                format!("{name} was not {verb}"),
                error.as_str(),
                kit::DANGER,
            ),
        };
        kit::text(
            ui,
            rect(x, right.top() + 18.0, width, 26.0),
            &title,
            Font::Bold.id(18.0),
            kit::TEXT,
            Align::Min,
        );
        let line = rect(x, right.top() + 44.0, width, 20.0);
        kit::text(ui, line, detail, Font::Regular.id(11.5), color, Align::Min);
        ui.interact(line, ui.id().with("job"), Sense::hover())
            .on_hover_text(detail);
        let mut y = right.top() + 84.0;
        // Keeps room for the log in the smallest window.
        let height = if job.steps.len() > 5 { 32.0 } else { 40.0 };
        for (index, step) in job.steps.iter().enumerate() {
            let row = rect(x, y, width, height);
            let done = index < job.step || matches!(job.result, Some(Ok(_)));
            let current = index == job.step && !done;
            kit::row_background(ui, row, current, current, false);
            let failed = current && !job.running();
            if done {
                kit::icon(ui, kit::inset(row, 14.0, 14.0, 14.0), "check", kit::TEXT);
            } else if failed {
                kit::icon(
                    ui,
                    kit::inset(row, 14.0, 14.0, 14.0),
                    "warning",
                    kit::DANGER,
                );
            } else {
                kit::dot(
                    ui,
                    pos2(row.left() + 21.0, row.center().y),
                    6.0,
                    if current { kit::ACCENT } else { kit::BORDER },
                );
            }
            let font = if current { Font::Semi } else { Font::Medium };
            kit::text(
                ui,
                kit::inset(row, 44.0, 240.0, height),
                step,
                font.id(12.5),
                if done || current {
                    kit::TEXT
                } else {
                    kit::MUTED
                },
                Align::Min,
            );
            if current && job.total > 0 {
                let text = if job.total > 4 << 20 {
                    format!("{} of {} MB", job.done >> 20, job.total >> 20)
                } else {
                    format!("{} of {}", job.done, job.total)
                };
                kit::text(
                    ui,
                    kit::inset_right(row, 14.0, 300.0, height),
                    &text,
                    Font::Mono.id(10.5),
                    kit::ACCENT,
                    Align::Max,
                );
            }
            y += height;
        }
        if job.running() {
            kit::progress(
                ui,
                rect(x, y + 12.0, width, 6.0),
                (job.total > 0).then(|| job.fraction()),
            );
            let cancelling = job.cancel.load(Ordering::Relaxed);
            if cancelling {
                kit::caption(
                    ui,
                    rect(right.right() - 224.0, y + 24.0, 200.0, 28.0),
                    "Cancelling",
                    Align::Max,
                );
            }
        }
        kit::caption(ui, rect(x, y + 24.0, 200.0, 28.0), "Log", Align::Min);
        let log = Rect::from_min_max(pos2(x, y + 54.0), pos2(x + width, right.bottom() - 24.0));
        kit::fill(ui, log, kit::CANVAS);
        let mut child =
            ui.new_child(egui::UiBuilder::new().max_rect(log.shrink2(egui::vec2(14.0, 8.0))));
        child.set_clip_rect(log);
        child.spacing_mut().item_spacing = egui::Vec2::ZERO;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .show(&mut child, |ui| {
                for line in &job.log {
                    let (row, _) = kit::row(ui, 22.0, Sense::hover());
                    kit::text(
                        ui,
                        row,
                        line,
                        Font::Mono.id(10.5),
                        kit::SECONDARY,
                        Align::Min,
                    );
                }
            });
    }

    // ---------- links ----------

    pub(super) fn links_screen(&mut self, ui: &mut Ui) {
        const WIDTH: f32 = 116.0;
        let area = frame(ui);
        let scan = self.scan.as_ref();
        let repositories: Vec<String> = scan
            .and_then(|scan| scan.repositories.as_ref().ok())
            .map(|list| (**list).clone())
            .unwrap_or_default();
        let broken: Vec<(String, String)> = scan
            .map(|scan| {
                scan.links
                    .iter()
                    .filter(|(_, state)| **state == LinkState::Broken)
                    .map(|(place, _)| place.clone())
                    .collect()
            })
            .unwrap_or_default();
        detail_header(
            ui,
            area,
            "All links",
            (
                &format!(
                    "Click a cell to add or remove a link  ·  {} broken",
                    broken.len()
                ),
                kit::SECONDARY,
            ),
            500.0,
        );
        let recheck = more_menu(ui, area, &[("Check again", "", !self.scanning)]).is_some();
        let top = area.top() + 12.0;
        let mut change: Vec<(String, String, bool)> = Vec::new();
        if kit::button("Add link")
            .icon("plus")
            .show(ui, rect(area.right() - 164.0, top, 100.0, 34.0))
            .clicked()
        {
            self.dialog = Some(Dialog::Link(LinkForm {
                name: String::new(),
                target: String::new(),
                error: None,
            }));
        }
        if !broken.is_empty()
            && kit::button("Repair links")
                .icon("link")
                .primary()
                .show(ui, rect(area.right() - 296.0, top, 124.0, 34.0))
                .clicked()
        {
            change.extend(
                broken
                    .into_iter()
                    .map(|(repository, link)| (repository, link, true)),
            );
        }
        let shown = (((area.width() - 330.0) / WIDTH) as usize).max(1);
        let last = repositories.len().saturating_sub(shown);
        self.first_repository = self.first_repository.min(last);
        if last > 0 {
            for (label, x, step, on) in [
                ("Previous", 460.0, -1, self.first_repository > 0),
                ("Next", 380.0, 1, self.first_repository < last),
            ] {
                if kit::button(label)
                    .size(11.0)
                    .enabled(on)
                    .show(ui, rect(area.right() - x, top, 74.0, 34.0))
                    .clicked()
                {
                    self.first_repository = self.first_repository.saturating_add_signed(step);
                }
            }
        }
        let area = Rect::from_min_max(area.min + egui::vec2(0.0, HEADER - 40.0), area.max);
        columns(ui, area, &[Column("Folder", 36.0, 280.0, Align::Min)]);
        let page: Vec<_> = repositories
            .iter()
            .skip(self.first_repository)
            .take(shown)
            .collect();
        let cell = |index: usize| area.left() + 320.0 + index as f32 * WIDTH;
        for (index, repository) in page.iter().enumerate() {
            let head = rect(cell(index) + 4.0, area.top() + 46.0, WIDTH - 8.0, 28.0);
            kit::text(
                ui,
                head,
                repository,
                Font::Medium.id(10.5),
                kit::MUTED,
                Align::Center,
            );
            ui.interact(head, ui.id().with(("repository", index)), Sense::hover())
                .on_hover_text(*repository);
        }
        let rows = list_area(area, 78.0);
        let mut confirm = None;
        match scan.map(|scan| (&scan.repositories, scan)) {
            None => empty(ui, rows, "Reading the repositories", kit::SECONDARY),
            Some((Err(error), _)) => empty(ui, rows, error, kit::DANGER),
            Some((Ok(_), scan)) => kit::scroll(ui, rows, "links", |ui| {
                for (link_idx, link) in self.config.links.iter().enumerate() {
                    let (row, response) = kit::row(ui, 34.0, Sense::hover());
                    let hot = ui.rect_contains_pointer(row);
                    kit::row_background(ui, row, false, false, hot);
                    let ready = scan.link_ready.get(&link.name).copied().unwrap_or(false);
                    kit::text(
                        ui,
                        kit::inset(row, 36.0, 246.0, 34.0),
                        &link.name,
                        Font::Medium.id(12.0),
                        if ready { kit::TEXT } else { kit::MUTED },
                        Align::Min,
                    );
                    if hot
                        && kit::icon_button("trash", "Remove link from config")
                            .salt(("rmlink", link_idx))
                            .show(ui, kit::inset(row, 286.0, 24.0, 24.0))
                            .clicked()
                    {
                        confirm = Some(Action::RemoveLink(link_idx));
                    }
                    response.on_hover_text(self.config.link_target(link).display().to_string());
                    for (index, repository) in page.iter().enumerate() {
                        let place = ((*repository).clone(), link.name.clone());
                        let state = scan.links.get(&place).copied().unwrap_or(LinkState::Absent);
                        let spot = rect(cell(index) + 4.0, row.top() + 2.0, WIDTH - 8.0, 30.0);
                        let label = format!("{} in {repository}", link.name);
                        let response = ui.interact(spot, ui.id().with(&label), Sense::click());
                        response.widget_info(|| {
                            egui::WidgetInfo::selected(
                                egui::WidgetType::Checkbox,
                                state != LinkState::Real,
                                state == LinkState::Linked,
                                &label,
                            )
                        });
                        if response.hovered() && state != LinkState::Real {
                            kit::fill(ui, spot, kit::INPUT);
                        }
                        let word = match state {
                            LinkState::Linked => {
                                kit::icon(
                                    ui,
                                    Rect::from_center_size(spot.center(), egui::Vec2::splat(14.0)),
                                    "check",
                                    kit::TEXT,
                                );
                                ("", kit::TEXT)
                            }
                            LinkState::Absent => ("–", kit::MUTED),
                            LinkState::Broken => ("Broken", kit::DANGER),
                            LinkState::Real => ("Own folder", kit::SECONDARY),
                        };
                        kit::text(
                            ui,
                            spot,
                            word.0,
                            Font::Medium.id(11.0),
                            word.1,
                            Align::Center,
                        );
                        if response.clicked() {
                            match state {
                                LinkState::Linked => {
                                    confirm = Some(Action::Unlink(place.0, place.1))
                                }
                                LinkState::Real => {}
                                _ => change.push((place.0, place.1, true)),
                            }
                        }
                    }
                }
            }),
        }
        pane_foot(
            ui,
            area,
            &self.config.paths.repos.display().to_string(),
            if self.elevated {
                ""
            } else {
                "Links need administrator rights"
            },
        );
        if let Some(action) = confirm {
            self.dialog = Some(Dialog::Confirm(action));
        }
        if recheck {
            self.rescan();
        }
        if !change.is_empty() {
            self.change_links(change);
        }
    }

    pub(super) fn change_links(&mut self, changes: Vec<(String, String, bool)>) {
        let mut done = 0;
        let mut failed = None;
        for (repository, name, make) in changes {
            let Some(link) = self.config.links.iter().find(|link| link.name == name) else {
                continue;
            };
            let result = if make {
                server::link(&self.config, &repository, link)
            } else {
                server::unlink(&self.config, &repository, link)
            };
            match result {
                Ok(()) => done += 1,
                Err(error) => failed = Some(error),
            }
        }
        self.notify(
            failed.map_or_else(|| Ok(format!("{} updated", kit::count(done, "link"))), Err),
        );
        self.rescan();
    }

    // ---------- keys ----------

    pub(super) fn keys_screen(&mut self, ui: &mut Ui) {
        let area = frame(ui);
        let keys = self.scan.as_ref().map(|scan| &scan.keys);
        let unused = keys.and_then(|keys| keys.as_ref().ok()).map_or(0, |keys| {
            keys.iter()
                .filter(|key| key.state == KeyState::Unused)
                .count()
        });
        let ignored = self.config.options.ignored_keys.len();
        let mut status = format!("{} to install  ·  {unused} unused", self.key_count());
        if ignored > 0 {
            status += &format!("  ·  {ignored} ignored");
        }
        detail_header(ui, area, "Server Keys", (&status, kit::SECONDARY), 54.0);
        let more = more_menu(
            ui,
            area,
            &[
                ("Compare again", "", !self.scanning),
                (
                    "Remove unused keys",
                    "Keeps a backup",
                    unused > 0 && !self.scanning,
                ),
                (
                    "Stop ignoring keys",
                    "Show the ignored keys again",
                    ignored > 0,
                ),
            ],
        );
        if more == Some(1) {
            self.dialog = Some(Dialog::Confirm(Action::RemoveKeys));
        }
        let mut ignore_key: Option<String> = None;
        let area = Rect::from_min_max(area.min + egui::vec2(0.0, HEADER - 40.0), area.max);
        let needed = area.width() - 700.0 - 200.0;
        columns(
            ui,
            area,
            &[
                Column("Key", 36.0, 300.0, Align::Min),
                Column("Source", 350.0, 330.0, Align::Min),
                Column("Needed by", 700.0, needed, Align::Min),
                Column("Status", area.width() - 176.0, 160.0, Align::Max),
            ],
        );
        let rows = list_area(area, 78.0);
        match keys {
            None => empty(ui, rows, "Comparing keys", kit::SECONDARY),
            Some(Err(error)) => empty(ui, rows, error, kit::DANGER),
            Some(Ok(keys)) => kit::scroll(ui, rows, "keys", |ui| {
                for (kidx, key) in keys.iter().enumerate() {
                    let (row, _response) = kit::row(ui, 35.0, Sense::hover());
                    let hot = ui.rect_contains_pointer(row);
                    let (word, color) = match key.state {
                        KeyState::Missing => ("Not on server", kit::ACCENT),
                        KeyState::Differs => ("Outdated", kit::ACCENT),
                        KeyState::Unused => ("Unused", kit::SECONDARY),
                        KeyState::Installed => ("On server", kit::MUTED),
                    };
                    kit::row_background(ui, row, color == kit::ACCENT, false, hot);
                    kit::dot(
                        ui,
                        pos2(row.left() + 23.0, row.center().y),
                        6.0,
                        if color == kit::ACCENT {
                            color
                        } else {
                            kit::TEXT
                        },
                    );
                    kit::text(
                        ui,
                        kit::inset(row, 36.0, 300.0, 35.0),
                        &key.name,
                        Font::Medium.id(12.0),
                        kit::TEXT,
                        Align::Min,
                    );
                    let source = key.source.as_ref().map_or("None found".into(), |path| {
                        let paths = &self.config.paths;
                        let short = path
                            .strip_prefix(&paths.workshop)
                            .or_else(|_| path.strip_prefix(&paths.sources))
                            .unwrap_or(path);
                        short.display().to_string()
                    });
                    kit::text(
                        ui,
                        kit::inset(row, 350.0, 330.0, 35.0),
                        &source,
                        Font::Mono.id(10.5),
                        kit::MUTED,
                        Align::Min,
                    );
                    let users: Vec<_> = key.needed_by.iter().map(String::as_str).collect();
                    let users = if users.is_empty() {
                        "No modset".into()
                    } else {
                        users.join(", ")
                    };
                    kit::text(
                        ui,
                        kit::inset(row, 700.0, needed, 35.0),
                        &users,
                        Font::Regular.id(11.0),
                        kit::SECONDARY,
                        Align::Min,
                    );
                    if hot
                        && matches!(key.state, KeyState::Missing | KeyState::Unused)
                        && kit::button("Ignore")
                            .salt(("ignkey", kidx))
                            .size(10.0)
                            .show(ui, kit::inset_right(row, 118.0, 56.0, 22.0))
                            .on_hover_text("Ignore this .bikey in Server Keys checks")
                            .clicked()
                    {
                        ignore_key = Some(key.name.clone());
                    }
                    kit::text(
                        ui,
                        kit::inset_right(row, 16.0, 100.0, 35.0),
                        word,
                        Font::Medium.id(11.0),
                        color,
                        Align::Max,
                    );
                }
            }),
        }
        pane_foot(
            ui,
            area,
            &self.config.paths.server_keys.display().to_string(),
            "Replaced and removed keys are backed up first · optionals/ skipped unless used",
        );
        if more == Some(2) {
            self.edit_scoped(scope::KEYS, |config| config.options.ignored_keys.clear());
        }
        if let Some(name) = ignore_key {
            self.edit_scoped(scope::KEYS, |config| {
                if !config
                    .options
                    .ignored_keys
                    .iter()
                    .any(|k| k.eq_ignore_ascii_case(&name))
                {
                    config.options.ignored_keys.push(name);
                }
            });
        }
        if more == Some(0) {
            self.rescan_scoped(scope::KEYS);
        }
    }

    pub(super) fn change_keys(
        &mut self,
        change: fn(
            &crate::config::Config,
            &[server::Key],
            &std::path::Path,
        ) -> Result<usize, String>,
        verb: &'static str,
    ) {
        if self.busy() {
            self.notify(Err("Wait for the current operation to finish".into()));
            return;
        }
        self.changing_keys = true;
        let (config, backup) = (
            self.config.clone(),
            crate::release::key_backup(&self.folder),
        );
        self.spawn(move |send| {
            // Compare again right before changing anything.
            let result = server::keys(&config).and_then(|keys| change(&config, &keys, &backup));
            send(super::Event::KeysChanged(result.map(|count| {
                format!("{} {verb}", kit::count(count, "server key"))
            })));
        });
    }

    // ---------- settings ----------

    pub(super) fn settings_screen(&mut self, ui: &mut Ui) {
        let area = frame(ui);
        detail_header(
            ui,
            area,
            "Settings",
            ("Saved automatically", kit::SECONDARY),
            54.0,
        );
        if more_menu(ui, area, &[("Open config folder", "", true)]).is_some() {
            let path = self.folder.clone();
            self.open_folder(&path);
        }
        let tabs = [
            ("Folders", 82.0),
            ("Signing", 82.0),
            ("Building", 84.0),
            ("Server & SteamCMD", 152.0),
            ("Notifications", 114.0),
        ];
        if let Some(tab) = detail_tabs(ui, area, &tabs, self.settings_tab) {
            self.settings_tab = tab;
        }
        let tab = self.settings_tab;
        let area = Rect::from_min_max(area.min + egui::vec2(0.0, TABS), area.max);
        let mut save = false;
        let mut save_steam_user = false;
        let mut save_webhook = false;
        let mut test_webhook = false;
        let cached_found = self.scan.as_ref().map(|s| s.path_found);
        let cached_pubkey = self.scan.as_ref().and_then(|s| s.repo_pubkey_hint.clone());
        kit::scroll(ui, area, "settings", |ui| {
            let all = ui.available_rect_before_wrap();
            // One tab at a time. The first two have a single column.
            let half = if tab < 2 {
                all.width().min(860.0)
            } else {
                (all.width() - 16.0) / 2.0
            };
            let page = rect(all.left(), all.top() - 28.0, half, 412.0);
            let fields = [
                (0, 0, "Workshop content"),
                (0, 1, "Own sources"),
                (0, 2, "Modset output"),
                (0, 3, "Repositories folder"),
                (0, 4, "Server keys"),
                (0, 5, "Game keys"),
                (1, 0, "Signer (blank = built-in BI v3)"),
                (1, 1, "Private key"),
                (1, 2, "Repo signing key (Ed25519)"),
            ];
            let mut generate_repo_key = false;
            for (index, (part, row, label)) in fields.into_iter().enumerate() {
                if part != tab {
                    continue;
                }
                let pane = page;
                let (x, y) = (pane.left() + 20.0, pane.top() + 44.0 + row as f32 * 60.0);
                let file = index >= 6;
                let trimmed = self.paths[index].trim();
                let is_found = cached_found.is_some_and(|arr| arr[index]);
                let (word, color) = if index == 6 && trimmed.is_empty() {
                    ("Built-in", kit::MUTED)
                } else if index == 8 && trimmed.is_empty() {
                    ("Unsigned", kit::MUTED)
                } else if cached_found.is_none() {
                    ("Checking", kit::MUTED)
                } else if is_found {
                    ("Found", kit::MUTED)
                } else {
                    ("Not found", kit::DANGER)
                };
                kit::text(
                    ui,
                    rect(x, y, 300.0, 18.0),
                    label,
                    Font::Medium.id(11.5),
                    kit::SECONDARY,
                    Align::Min,
                );
                kit::text(
                    ui,
                    rect(pane.right() - 220.0, y, 200.0, 18.0),
                    word,
                    Font::Semi.id(10.5),
                    color,
                    Align::Max,
                );
                let field = rect(x, y + 20.0, half - 40.0 - 86.0, 32.0);
                let hint = match index {
                    6 => "Built-in BI v3 signer (or choose DSSignFile)",
                    8 => "Optional Ed25519 key for .stepoff-repo/repo.sig",
                    _ => "",
                };
                save |=
                    kit::input(ui, field, label, &mut self.paths[index], hint, true).lost_focus();
                if kit::button("Browse")
                    .salt(index)
                    .size(11.0)
                    .show(ui, rect(pane.right() - 98.0, y + 20.0, 78.0, 32.0))
                    .clicked()
                {
                    self.spawn(move |send| {
                        let dialog = rfd::FileDialog::new().set_title(label);
                        if let Some(path) = if file {
                            dialog.pick_file()
                        } else {
                            dialog.pick_folder()
                        } {
                            send(super::Event::Picked(index, path));
                        }
                    });
                }
            }
            if tab == 1 {
                let signing = page;
                if kit::button("Generate Ed25519 Key")
                    .icon("key")
                    .size(11.0)
                    .show(
                        ui,
                        rect(signing.left() + 20.0, signing.top() + 230.0, 176.0, 30.0),
                    )
                    .clicked()
                {
                    generate_repo_key = true;
                }
                let pub_hint = cached_pubkey
                    .clone()
                    .unwrap_or_else(|| "Optional: signs .stepoff-repo/repo.json".into());
                kit::text(
                    ui,
                    rect(
                        signing.left() + 208.0,
                        signing.top() + 230.0,
                        half - 228.0,
                        30.0,
                    ),
                    &pub_hint,
                    Font::Mono.id(10.5),
                    kit::MUTED,
                    Align::Min,
                );
                let note = rect(
                    signing.left() + 20.0,
                    signing.top() + 276.0,
                    half - 40.0,
                    48.0,
                );
                kit::fill(ui, note, kit::CANVAS);
                kit::icon(
                    ui,
                    kit::inset(note, 14.0, 14.0, 14.0),
                    "lock",
                    kit::SECONDARY,
                );
                kit::text(
                    ui,
                    Rect::from_min_max(pos2(note.left() + 40.0, note.top()), note.max),
                    "Keys stay where they are. Never put private keys inside a repo folder.",
                    Font::Regular.id(11.5),
                    kit::SECONDARY,
                    Align::Min,
                );
            }
            if generate_repo_key {
                let target = if self.paths[8].trim().is_empty() {
                    self.folder.join("stepoff-repo.key")
                } else {
                    std::path::PathBuf::from(self.paths[8].trim())
                };
                match crate::repo::generate_signing_key(&target) {
                    Ok(pub_hex) => {
                        self.paths[8] = target.display().to_string();
                        save = true;
                        self.notify(Ok(format!(
                            "Generated Ed25519 key (public {}…)",
                            &pub_hex[..16]
                        )));
                    }
                    Err(error) => self.notify(Err(error)),
                }
            }

            if tab == 2 {
                let safety = page;
                let options = &self.config.options;
                for (index, (label, info, on)) in [
                    (
                        "Stop when a source is missing",
                        "Off builds the rest and lists what was skipped",
                        options.stop_on_missing,
                    ),
                    (
                        "Keep the previous build",
                        "Lets you go back after a bad update. Uses as much space as the modset",
                        options.keep_previous,
                    ),
                ]
                .into_iter()
                .enumerate()
                {
                    let x = safety.left() + 20.0 + index as f32 * (half + 16.0);
                    if kit::checkbox(
                        ui,
                        rect(x, safety.top() + 58.0, 16.0, 16.0),
                        ("option", index),
                        label,
                        on,
                        true,
                    ) {
                        self.edit(|config| {
                            let options = &mut config.options;
                            let option = if index == 0 {
                                &mut options.stop_on_missing
                            } else {
                                &mut options.keep_previous
                            };
                            *option = !*option;
                        });
                    }
                    kit::text(
                        ui,
                        rect(x + 28.0, safety.top() + 48.0, half - 60.0, 20.0),
                        label,
                        Font::Medium.id(12.5),
                        kit::TEXT,
                        Align::Min,
                    );
                    kit::text(
                        ui,
                        rect(x + 28.0, safety.top() + 68.0, half - 60.0, 18.0),
                        info,
                        Font::Regular.id(11.0),
                        kit::MUTED,
                        Align::Min,
                    );
                }
            }
            if tab == 3 {
                let server_box = page;
                for (col, row_idx, index, is_dir, label, hint) in [
                    (
                        0usize,
                        0usize,
                        9usize,
                        false,
                        "Arma 3 Server executable",
                        "arma3server_x64",
                    ),
                    (
                        1usize,
                        0usize,
                        10usize,
                        false,
                        "SteamCMD executable",
                        "steamcmd",
                    ),
                    (
                        0usize,
                        1usize,
                        11usize,
                        true,
                        "Server-only mods folder (-serverMod, outside public repos)",
                        "D:\\Arma\\ServerMods",
                    ),
                ] {
                    let x = server_box.left() + 20.0 + col as f32 * (half + 16.0);
                    let y = server_box.top() + 44.0 + row_idx as f32 * 64.0;
                    let trimmed = self.paths[index].trim();
                    let is_found = cached_found.is_some_and(|arr| arr[index]);
                    let (word, color) = if trimmed.is_empty() {
                        ("Not set", kit::MUTED)
                    } else if cached_found.is_none() {
                        ("Checking", kit::MUTED)
                    } else if is_found {
                        ("Found", kit::MUTED)
                    } else {
                        ("Not found", kit::DANGER)
                    };
                    kit::text(
                        ui,
                        rect(x, y, half - 140.0, 18.0),
                        label,
                        Font::Medium.id(11.5),
                        kit::SECONDARY,
                        Align::Min,
                    );
                    kit::text(
                        ui,
                        rect(x + half - 140.0, y, 100.0, 18.0),
                        word,
                        Font::Semi.id(10.5),
                        color,
                        Align::Max,
                    );
                    save |= kit::input(
                        ui,
                        rect(x, y + 20.0, half - 40.0 - 86.0, 32.0),
                        label,
                        &mut self.paths[index],
                        hint,
                        true,
                    )
                    .lost_focus();
                    if kit::button("Browse")
                        .salt(index)
                        .size(11.0)
                        .show(ui, rect(x + half - 118.0, y + 20.0, 78.0, 32.0))
                        .clicked()
                    {
                        self.spawn(move |send| {
                            let dialog = rfd::FileDialog::new().set_title(label);
                            if let Some(path) = if is_dir {
                                dialog.pick_folder()
                            } else {
                                dialog.pick_file()
                            } {
                                send(super::Event::Picked(index, path));
                            }
                        });
                    }
                }
                let sx = server_box.left() + 20.0 + half + 16.0;
                let sy = server_box.top() + 108.0;
                kit::text(
                    ui,
                    rect(sx, sy, half - 40.0, 18.0),
                    "SteamCMD login (anonymous or Steam username)",
                    Font::Medium.id(11.5),
                    kit::SECONDARY,
                    Align::Min,
                );
                save_steam_user |= kit::input(
                    ui,
                    rect(sx, sy + 20.0, half - 40.0, 32.0),
                    "SteamCMD login",
                    &mut self.steamcmd_user,
                    "anonymous",
                    true,
                )
                .lost_focus();
            }
            if tab == 4 {
                let hooks = Rect::from_min_size(page.min, egui::vec2(all.width(), 138.0));
                kit::text(
                    ui,
                    rect(
                        hooks.left() + 20.0,
                        hooks.top() + 44.0,
                        hooks.width() - 160.0,
                        18.0,
                    ),
                    "Webhook URL (optional — posts changelogs on publish and alerts on server crash)",
                    Font::Medium.id(11.5),
                    kit::SECONDARY,
                    Align::Min,
                );
                save_webhook |= kit::secret(
                    ui,
                    rect(
                        hooks.left() + 20.0,
                        hooks.top() + 64.0,
                        hooks.width() - 160.0,
                        32.0,
                    ),
                    "Discord webhook",
                    &mut self.discord_webhook,
                )
                .lost_focus();
                if kit::button("Test Webhook")
                    .size(11.0)
                    .enabled(!self.discord_webhook.trim().is_empty())
                    .show(
                        ui,
                        rect(hooks.right() - 130.0, hooks.top() + 64.0, 110.0, 32.0),
                    )
                    .clicked()
                {
                    save_webhook = true;
                    test_webhook = true;
                }
                for (idx, (lbl, on, off_x)) in [
                    (
                        "Notify on repo publish",
                        self.config.options.webhook_on_publish,
                        20.0,
                    ),
                    (
                        "Notify on server crash",
                        self.config.options.webhook_on_crash,
                        220.0,
                    ),
                ]
                .into_iter()
                .enumerate()
                {
                    if kit::checkbox(
                        ui,
                        rect(hooks.left() + off_x, hooks.top() + 108.0, 15.0, 15.0),
                        ("whopt", idx),
                        lbl,
                        on,
                        true,
                    ) {
                        self.edit_scoped(scope::NONE, |config| {
                            if idx == 0 {
                                config.options.webhook_on_publish =
                                    !config.options.webhook_on_publish;
                            } else {
                                config.options.webhook_on_crash = !config.options.webhook_on_crash;
                            }
                        });
                    }
                    kit::text(
                        ui,
                        rect(
                            hooks.left() + off_x + 22.0,
                            hooks.top() + 105.0,
                            175.0,
                            22.0,
                        ),
                        lbl,
                        Font::Medium.id(11.5),
                        kit::TEXT,
                        Align::Min,
                    );
                }
                let y = hooks.bottom() + 24.0;
                if kit::checkbox(
                    ui,
                    rect(hooks.left() + 20.0, y, 15.0, 15.0),
                    "updates",
                    "Tell me about new versions of Stepon",
                    self.config.options.check_for_updates,
                    true,
                ) {
                    self.edit_scoped(scope::NONE, |config| {
                        config.options.check_for_updates = !config.options.check_for_updates;
                    });
                }
                kit::text(
                    ui,
                    rect(hooks.left() + 42.0, y - 3.0, 500.0, 22.0),
                    "Tell me about new versions of Stepon (asks GitHub when Stepon opens)",
                    Font::Medium.id(11.5),
                    kit::TEXT,
                    Align::Min,
                );
            }
            ui.expand_to_include_y(match tab {
                0 | 1 => page.top() + 412.0,
                _ => page.top() + 200.0,
            });
        });
        if save {
            self.save_paths();
        }
        if save_steam_user {
            let user = self.steamcmd_user.trim().to_owned();
            if user != self.config.options.steamcmd_user {
                self.edit_scoped(scope::NONE, |config| config.options.steamcmd_user = user);
            }
        }
        if save_webhook {
            let url = self.discord_webhook.trim().to_owned();
            if url != self.config.options.discord_webhook {
                self.edit_scoped(scope::NONE, |config| config.options.discord_webhook = url);
            }
        }
        if test_webhook {
            self.send_webhook_test();
        }
    }
}
