//! Design tokens and painted components, taken from Stepoff.
//! Screens place these at explicit rects, matching the design's pixel grid.

use eframe::egui::{
    self, Align, Color32, CornerRadius, FontFamily, FontId, Id, Rect, Response, Sense, Stroke,
    StrokeKind, Ui, Vec2, WidgetInfo, WidgetType, pos2, text::LayoutJob, vec2,
};
use std::{collections::HashMap, sync::Arc, sync::LazyLock};

pub const CANVAS: Color32 = Color32::from_rgb(0x14, 0x17, 0x18);
pub const SURFACE: Color32 = Color32::from_rgb(0x20, 0x24, 0x26);
pub const INPUT: Color32 = Color32::from_rgb(0x2d, 0x33, 0x35);
pub const BORDER: Color32 = Color32::from_rgb(0x41, 0x49, 0x4b);
pub const MUTED: Color32 = Color32::from_rgb(0x88, 0x93, 0x93);
pub const SECONDARY: Color32 = Color32::from_rgb(0xab, 0xb5, 0xb5);
pub const TEXT: Color32 = Color32::from_rgb(0xe6, 0xe9, 0xe8);
pub const ACCENT: Color32 = Color32::from_rgb(0xff, 0xb5, 0x47);
pub const DANGER: Color32 = Color32::from_rgb(0xd6, 0x6b, 0x65);
const HOVER: Color32 = Color32::from_rgb(0x38, 0x3f, 0x42);
const ROW_HOVER: Color32 = Color32::from_rgb(0x26, 0x2b, 0x2d);
const ACCENT_HOVER: Color32 = Color32::from_rgb(0xff, 0xc4, 0x6b);
const RADIUS: CornerRadius = CornerRadius::same(2);

#[derive(Clone, Copy, PartialEq)]
pub enum Font {
    Regular,
    Medium,
    Semi,
    Bold,
    Mono,
}

impl Font {
    pub fn id(self, size: f32) -> FontId {
        let family = match self {
            Self::Regular => FontFamily::Proportional,
            Self::Medium => FontFamily::Name("medium".into()),
            Self::Semi => FontFamily::Name("semi".into()),
            Self::Bold => FontFamily::Name("bold".into()),
            Self::Mono => FontFamily::Monospace,
        };
        FontId::new(size, family)
    }
}

pub fn install(ctx: &egui::Context) {
    egui_extras::install_image_loaders(ctx);

    let mut fonts = egui::FontDefinitions::default();
    let fallback = fonts.families[&FontFamily::Proportional].clone();
    for (name, family, bytes) in [
        (
            "inter",
            FontFamily::Proportional,
            &include_bytes!("../../assets/fonts/Inter-Regular.ttf")[..],
        ),
        (
            "inter-medium",
            FontFamily::Name("medium".into()),
            include_bytes!("../../assets/fonts/Inter-Medium.ttf"),
        ),
        (
            "inter-semi",
            FontFamily::Name("semi".into()),
            include_bytes!("../../assets/fonts/Inter-SemiBold.ttf"),
        ),
        (
            "inter-bold",
            FontFamily::Name("bold".into()),
            include_bytes!("../../assets/fonts/Inter-Bold.ttf"),
        ),
        (
            "mono",
            FontFamily::Monospace,
            include_bytes!("../../assets/fonts/LiberationMono-Regular.ttf"),
        ),
    ] {
        fonts
            .font_data
            .insert(name.into(), Arc::new(egui::FontData::from_static(bytes)));
        let mut stack = vec![name.to_owned()];
        stack.extend(fallback.iter().cloned());
        fonts.families.insert(family, stack);
    }
    ctx.set_fonts(fonts);

    let mut style = egui::Style::default();
    style.interaction.selectable_labels = false;
    style.spacing.button_padding = vec2(10.0, 6.0);
    style.spacing.menu_margin = egui::Margin::same(4);
    for (text, font) in [
        (egui::TextStyle::Body, Font::Regular.id(12.0)),
        (egui::TextStyle::Button, Font::Medium.id(12.0)),
        (egui::TextStyle::Small, Font::Regular.id(10.5)),
        (egui::TextStyle::Monospace, Font::Mono.id(11.0)),
    ] {
        style.text_styles.insert(text, font);
    }
    let visuals = &mut style.visuals;
    *visuals = egui::Visuals::dark();
    visuals.panel_fill = CANVAS;
    visuals.window_fill = SURFACE;
    visuals.window_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.window_corner_radius = RADIUS;
    visuals.menu_corner_radius = RADIUS;
    visuals.extreme_bg_color = INPUT;
    visuals.selection.bg_fill = Color32::from_rgb(0x6b, 0x52, 0x2b);
    visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT);
    visuals.text_cursor.stroke.color = ACCENT;
    for (widget, fill, stroke) in [
        (&mut visuals.widgets.noninteractive, SURFACE, SECONDARY),
        (&mut visuals.widgets.inactive, SURFACE, TEXT),
        (&mut visuals.widgets.hovered, HOVER, TEXT),
        (&mut visuals.widgets.active, HOVER, ACCENT),
        (&mut visuals.widgets.open, INPUT, TEXT),
    ] {
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.bg_stroke = Stroke::NONE;
        widget.fg_stroke = Stroke::new(1.0_f32, stroke);
        widget.corner_radius = RADIUS;
        widget.expansion = 0.0;
    }
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    ctx.set_theme(egui::Theme::Dark);
    ctx.set_style(style);
}

macro_rules! icons {
    ($($name:literal),* $(,)?) => {
        [$(($name, include_str!(concat!("../../assets/icons/", $name, ".svg")))),*]
    };
}

fn recolour_svg(svg: &str, multicolour: bool) -> String {
    let bytes = svg.as_bytes();
    let mut out = String::with_capacity(svg.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'#'
            && i + 7 <= bytes.len()
            && bytes[i + 1..i + 7]
                .iter()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            let hex = &svg[i..i + 7];
            let replacement = if !multicolour {
                "#ffffff"
            } else {
                match hex {
                    "#e89d1e" | "#ffb547" => "#ffb547",
                    "#b57410" | "#c27e12" => "#d9922c",
                    "#f2f2f2" | "#4fe8b6" | "#e6e9e8" => "#e6e9e8",
                    "#38bdf8" => "#abb5b5",
                    "#333333" => "#41494b",
                    _ => "#141718",
                }
            };
            out.push_str(replacement);
            i += 7;
        } else {
            let ch = svg[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

/// Icons recoloured to the design tokens. The files carry an older palette:
/// single-colour icons become white so they can be tinted when painted.
static ICONS: LazyLock<HashMap<&'static str, Arc<[u8]>>> = LazyLock::new(|| {
    icons![
        "arrow-down",
        "arrow-up",
        "check",
        "copy",
        "chevron-down",
        "chevron-right",
        "external-link",
        "folder",
        "folder-open",
        "key",
        "layers",
        "link",
        "lock",
        "more-dots",
        "play",
        "plus",
        "refresh",
        "search",
        "settings",
        "shield",
        "trash",
        "undo",
        "warning",
        "win-close",
        "win-max",
        "win-min",
    ]
    .into_iter()
    .map(|(name, svg)| {
        let svg = recolour_svg(svg, is_multicolour(name));
        (name, Arc::from(svg.as_bytes()))
    })
    .collect()
});

fn is_multicolour(name: &str) -> bool {
    name.starts_with("folder")
}

pub fn icon(ui: &Ui, rect: Rect, name: &'static str, color: Color32) {
    if !ui.clip_rect().contains_rect(rect) {
        return;
    }
    let Some(bytes) = ICONS.get(name) else {
        debug_assert!(false, "unknown icon {name}");
        return;
    };
    let tint = if is_multicolour(name) {
        Color32::WHITE
    } else {
        color
    };
    egui::Image::from_bytes(format!("bytes://icon/{name}.svg"), bytes.clone())
        .tint(tint)
        .fit_to_exact_size(rect.size())
        .paint_at(ui, rect);
}

static APP_LOGO_RGBA: LazyLock<Arc<[u8]>> = LazyLock::new(|| {
    use std::io::Read;
    const ICON_GZ: &[u8] = include_bytes!("../../assets/logo/stepon-64.rgba.gz");
    let mut rgba = Vec::with_capacity(64 * 64 * 4);
    let _ = flate2::read::GzDecoder::new(ICON_GZ).read_to_end(&mut rgba);
    Arc::from(rgba)
});

/// Paints the Stepon app emblem into `rect`, caching the GPU texture per context.
pub fn app_logo(ui: &Ui, rect: Rect) {
    let id = egui::Id::new("stepon_app_logo_tex");
    let tex = ui
        .ctx()
        .data_mut(|d| d.get_temp::<egui::TextureHandle>(id))
        .unwrap_or_else(|| {
            let image = egui::ColorImage::from_rgba_unmultiplied([64, 64], &APP_LOGO_RGBA);
            let handle = ui
                .ctx()
                .load_texture("stepon-logo", image, egui::TextureOptions::LINEAR);
            ui.ctx().data_mut(|d| d.insert_temp(id, handle.clone()));
            handle
        });
    egui::Image::from_texture(&tex)
        .fit_to_exact_size(rect.size())
        .paint_at(ui, rect);
}

pub fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(pos2(x, y), vec2(w, h))
}

/// A rect of `w`×`h` centred on `at`'s vertical middle, `x` from its left edge.
pub fn inset(at: Rect, x: f32, w: f32, h: f32) -> Rect {
    rect(at.left() + x, at.center().y - h / 2.0, w, h)
}

/// Same, with its right edge `x` from the right edge of `at`.
pub fn inset_right(at: Rect, x: f32, w: f32, h: f32) -> Rect {
    rect(at.right() - x - w, at.center().y - h / 2.0, w, h)
}

pub fn fill(ui: &Ui, rect: Rect, color: Color32) {
    ui.painter().rect_filled(rect, RADIUS, color);
}

pub fn dot(ui: &Ui, center: egui::Pos2, diameter: f32, color: Color32) {
    // Keep status dots with their labels at the edge of a scrolling list.
    if ui.clip_rect().shrink(8.0).contains(center) {
        ui.painter().circle_filled(center, diameter / 2.0, color);
    }
}

/// One line of text, vertically centred in `rect` and elided to its width.
/// Returns the painted width.
pub fn text(ui: &Ui, rect: Rect, value: &str, font: FontId, color: Color32, align: Align) -> f32 {
    tracked(ui, rect, value, font, color, align, 0.0)
}

pub fn tracked(
    ui: &Ui,
    rect: Rect,
    value: &str,
    font: FontId,
    color: Color32,
    align: Align,
    spacing: f32,
) -> f32 {
    // A horizontally scrolled tab can be partly outside the viewport. Fit its
    // label to the visible portion instead of leaving a stray word fragment.
    let mut rect = rect;
    if rect.left() < ui.clip_rect().left() || rect.right() > ui.clip_rect().right() {
        rect.min.x = rect.left().max(ui.clip_rect().left());
        rect.max.x = rect.right().min(ui.clip_rect().right());
        if rect.width() < 42.0 {
            return 0.0;
        }
    }
    if rect.width() <= 0.0 || value.is_empty() || !ui.is_rect_visible(rect) {
        return 0.0;
    }
    let mut job = LayoutJob::single_section(
        value.to_owned(),
        egui::TextFormat {
            font_id: font,
            color,
            extra_letter_spacing: spacing,
            ..Default::default()
        },
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() + 0.5);
    let galley = ui.fonts(|fonts| fonts.layout_job(job));
    let size = galley.size();
    // A scroll boundary may cut through a line. Keep whole glyphs visible.
    let top = rect.center().y - size.y / 2.0;
    if top < ui.clip_rect().top() - 1.0 || top + size.y > ui.clip_rect().bottom() + 1.0 {
        return size.x;
    }
    if galley.elided && ui.rect_contains_pointer(rect) {
        let id = ui
            .id()
            .with(("full-text", rect.left().to_bits(), rect.top().to_bits()));
        ui.interact(rect, id, Sense::hover()).on_hover_text(value);
    }
    let x = match align {
        Align::Min => rect.left(),
        Align::Center => rect.center().x - size.x / 2.0,
        Align::Max => rect.right() - size.x,
    };
    ui.painter().galley(pos2(x, top), galley, color);
    size.x
}

/// Wrap explanatory text in the available space, including long file names.
pub fn paragraph(ui: &Ui, area: Rect, value: &str, font: FontId, color: Color32, align: Align) {
    let mut job = LayoutJob::simple(value.to_owned(), font, color, area.width());
    job.halign = align;
    job.wrap.max_rows = (area.height() / 15.0).floor().max(1.0) as usize;
    let galley = ui.fonts(|fonts| fonts.layout_job(job));
    let origin = match align {
        Align::Center => area.center() - galley.rect.center().to_vec2(),
        _ => area.min,
    };
    ui.painter()
        .with_clip_rect(area)
        .galley(origin, galley, color);
}

/// Small tracked capitals: toolbar summaries and the status footer.
pub fn caption(ui: &Ui, rect: Rect, value: &str, align: Align) -> f32 {
    tracked(
        ui,
        rect,
        &value.to_uppercase(),
        Font::Medium.id(10.0),
        MUTED,
        align,
        0.6,
    )
}

pub fn heading(ui: &Ui, rect: Rect, value: &str) {
    tracked(ui, rect, value, Font::Semi.id(11.0), TEXT, Align::Min, 0.8);
}

fn focus_ring(ui: &Ui, rect: Rect, response: &Response) {
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            RADIUS,
            Stroke::new(1.5_f32, ACCENT),
            StrokeKind::Outside,
        );
    }
}

fn clickable(ui: &Ui, rect: Rect, id: Id, label: &str, enabled: bool) -> Response {
    let response = ui.interact(
        rect,
        id,
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, label));
    if enabled {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    }
}

#[derive(Clone, Copy)]
pub struct Button<'a> {
    label: &'a str,
    icon: Option<&'static str>,
    primary: bool,
    danger: bool,
    enabled: bool,
    icon_only: bool,
    size: f32,
    salt: u64,
}

pub fn button(label: &str) -> Button<'_> {
    Button {
        label,
        icon: None,
        primary: false,
        danger: false,
        enabled: true,
        icon_only: false,
        size: 12.0,
        salt: 0,
    }
}

/// `label` is what screen readers announce and the tooltip shows.
pub fn icon_button<'a>(icon: &'static str, label: &'a str) -> Button<'a> {
    Button {
        icon: Some(icon),
        icon_only: true,
        ..button(label)
    }
}

impl Button<'_> {
    pub fn icon(mut self, icon: &'static str) -> Self {
        self.icon = Some(icon);
        self
    }
    pub fn primary(mut self) -> Self {
        self.primary = true;
        self
    }
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
    pub fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }
    /// Distinguishes equally labelled buttons in repeated rows.
    pub fn salt(mut self, salt: impl std::hash::Hash) -> Self {
        self.salt = Id::new(salt).value();
        self
    }

    pub fn show(self, ui: &Ui, rect: Rect) -> Response {
        let id = ui.id().with((self.label, self.salt));
        let response = clickable(ui, rect, id, self.label, self.enabled);
        let hot = self.enabled && response.hovered();
        let primary = self.primary && self.enabled;
        fill(
            ui,
            rect,
            match (primary, hot) {
                (true, true) => ACCENT_HOVER,
                (true, false) => ACCENT,
                (false, true) => HOVER,
                (false, false) => INPUT,
            },
        );
        if !primary {
            ui.painter().rect_stroke(
                rect,
                RADIUS,
                Stroke::new(1.0_f32, BORDER),
                StrokeKind::Inside,
            );
        }
        let color = match (primary, self.enabled) {
            (true, _) => CANVAS,
            (false, true) if self.danger => DANGER,
            (false, true) => TEXT,
            (false, false) => MUTED,
        };
        if self.icon_only {
            if let Some(name) = self.icon {
                let color = if self.enabled { SECONDARY } else { BORDER };
                icon(
                    ui,
                    Rect::from_center_size(rect.center(), Vec2::splat(14.0)),
                    name,
                    color,
                );
            }
            focus_ring(ui, rect, &response);
            return response.on_hover_text(self.label);
        }
        let font = if self.primary {
            Font::Semi.id(self.size + 0.5)
        } else {
            Font::Medium.id(self.size)
        };
        if let Some(name) = self.icon {
            let width = ui.fonts(|fonts| {
                fonts
                    .layout_no_wrap(self.label.into(), font.clone(), color)
                    .size()
                    .x
            });
            let left = (rect.center().x - (width + 20.0) / 2.0).max(rect.left() + 6.0);
            icon(
                ui,
                self::rect(left, rect.center().y - 6.5, 13.0, 13.0),
                name,
                if primary || self.danger {
                    color
                } else {
                    SECONDARY
                },
            );
            let label = Rect::from_min_max(
                pos2(left + 20.0, rect.top()),
                rect.right_bottom() - vec2(6.0, 0.0),
            );
            text(ui, label, self.label, font, color, Align::Min);
        } else {
            text(
                ui,
                rect.shrink2(vec2(5.0, 0.0)),
                self.label,
                font,
                color,
                Align::Center,
            );
        }
        focus_ring(ui, rect, &response);
        response
    }
}

/// One segment of a tab strip; the active one gets the amber underline.
pub fn tab(ui: &Ui, rect: Rect, label: &str, glyph: Option<&'static str>, active: bool) -> bool {
    let response = clickable(ui, rect, ui.id().with(("tab", label)), label, true);
    fill(
        ui,
        rect,
        if active {
            INPUT
        } else if response.hovered() {
            ROW_HOVER
        } else {
            SURFACE
        },
    );
    let color = if active { TEXT } else { SECONDARY };
    let font = if active { Font::Semi } else { Font::Medium };
    let size = if rect.height() < 30.0 { 11.5 } else { 12.0 };
    if let Some(name) = glyph {
        icon(ui, inset(rect, 10.0, 14.0, 14.0), name, color);
        let label_rect = Rect::from_min_max(pos2(rect.left() + 29.0, rect.top()), rect.max);
        text(ui, label_rect, label, font.id(size), color, Align::Min);
    } else {
        text(ui, rect, label, font.id(size), color, Align::Center);
    }
    if active {
        fill(
            ui,
            self::rect(rect.left(), rect.bottom() - 2.0, rect.width(), 2.0),
            ACCENT,
        );
    }
    focus_ring(ui, rect, &response);
    response.clicked()
}

pub fn checkbox(
    ui: &Ui,
    rect: Rect,
    salt: impl std::hash::Hash,
    label: &str,
    on: bool,
    enabled: bool,
) -> bool {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let response = ui.interact(rect.expand(4.0), ui.id().with(("check", salt)), sense);
    response.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, enabled, on, label));
    if !ui.clip_rect().contains_rect(rect) {
        return false;
    }
    if on {
        fill(ui, rect, if enabled { ACCENT } else { MUTED });
        icon(ui, rect.shrink(2.0), "check", CANVAS);
    } else {
        fill(ui, rect, INPUT);
        let border = if !enabled {
            BORDER
        } else if response.hovered() {
            ACCENT
        } else {
            MUTED
        };
        ui.painter().rect_stroke(
            rect,
            RADIUS,
            Stroke::new(1.0_f32, border),
            StrokeKind::Inside,
        );
    }
    focus_ring(ui, rect, &response);
    response.clicked()
}

/// Background of a list row: selected rows get the lighter fill and amber bar.
pub fn row_background(ui: &Ui, rect: Rect, selected: bool, bar: bool, hovered: bool) {
    if selected || hovered {
        ui.painter()
            .rect_filled(rect, 0.0, if selected { INPUT } else { ROW_HOVER });
    }
    if bar {
        let bar = self::rect(rect.left(), rect.top(), 2.0, rect.height());
        ui.painter().rect_filled(bar, 0.0, ACCENT);
    }
}

/// Allocates the next full-width row of a [`scroll`] area.
pub fn row(ui: &mut Ui, height: f32, sense: Sense) -> (Rect, Response) {
    ui.allocate_exact_size(vec2(ui.available_width(), height), sense)
}

pub fn scroll(ui: &mut Ui, rect: Rect, salt: &str, content: impl FnOnce(&mut Ui)) {
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).id_salt(salt));
    child.set_clip_rect(rect.intersect(ui.clip_rect()));
    child.spacing_mut().item_spacing = Vec2::ZERO;
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(&mut child, content);
}

pub fn input(
    ui: &mut Ui,
    rect: Rect,
    label: &str,
    value: &mut String,
    hint: &str,
    mono: bool,
) -> Response {
    fill(ui, rect, INPUT);
    let font = if mono { Font::Mono } else { Font::Regular }.id(12.0);
    let field = Rect::from_center_size(rect.center(), vec2(rect.width() - 20.0, 18.0));
    // Keep the full text for editing and cursor navigation. At rest an ellipsis
    // distinguishes a long path from a complete value that just fits.
    let id = ui.make_persistent_id(("field", label));
    let mut layout = |ui: &Ui, buffer: &dyn egui::TextBuffer, width: f32| {
        let mut job = LayoutJob::simple_singleline(buffer.as_str().into(), font.clone(), TEXT);
        if !ui.memory(|m| m.has_focus(id)) {
            job.wrap = egui::text::TextWrapping::truncate_at_width(width);
        }
        ui.fonts(|f| f.layout_job(job))
    };
    // The enclosing row already reserves the full control height.
    let response = ui.place(
        field,
        egui::TextEdit::singleline(value)
            .id(id)
            .layouter(&mut layout)
            .frame(false)
            .margin(Vec2::ZERO)
            .vertical_align(Align::Center)
            .desired_width(field.width())
            .font(font.clone())
            .text_color(TEXT),
    );
    if value.is_empty() && !response.has_focus() {
        text(ui, field, hint, font, MUTED, Align::Min);
    }
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_label(label));
    focus_ring(ui, rect, &response);
    response
}

pub fn progress(ui: &Ui, rect: Rect, fraction: Option<f32>) {
    fill(ui, rect, INPUT);
    let (start, width) = match fraction {
        Some(fraction) => (0.0, fraction.clamp(0.0, 1.0)),
        None => {
            // Unknown duration: a travelling segment, not an invented percentage.
            ui.ctx().request_repaint();
            let time = ui.input(|input| input.time) as f32;
            ((time * 0.6).fract() * 1.3 - 0.3, 0.3)
        }
    };
    let left = (rect.left() + rect.width() * start).max(rect.left());
    let right = (rect.left() + rect.width() * (start + width)).min(rect.right());
    if right > left {
        let bar = Rect::from_min_max(pos2(left, rect.top()), pos2(right, rect.bottom()));
        fill(ui, bar, ACCENT);
    }
}

/// Centred dialog surface with the amber top edge. `content` gets its rect.
pub fn modal(
    ctx: &egui::Context,
    id: &str,
    size: Vec2,
    content: impl FnOnce(&mut Ui, Rect),
) -> bool {
    egui::Modal::new(Id::new(id))
        .frame(egui::Frame::NONE)
        .backdrop_color(Color32::from_rgba_unmultiplied(0x0c, 0x0f, 0x10, 190))
        .show(ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            fill(ui, rect, SURFACE);
            fill(
                ui,
                self::rect(rect.left(), rect.top(), rect.width(), 2.0),
                ACCENT,
            );
            content(ui, rect);
        })
        .should_close()
}

pub fn count(value: usize, noun: &str) -> String {
    let plural = match value {
        1 => "",
        _ if noun.ends_with("DLC") => "",
        _ => "s",
    };
    match noun.strip_suffix('y') {
        // "repositories", but "keys".
        Some(stem) if value != 1 && !stem.ends_with(['a', 'e', 'o', 'u']) => {
            format!("{value} {stem}ies")
        }
        _ => format!("{value} {noun}{plural}"),
    }
}

pub fn secret(ui: &mut Ui, area: Rect, label: &str, value: &mut String) -> Response {
    fill(ui, area, INPUT);
    // The enclosing row already reserves the full control height.
    let response = ui.place(
        area.shrink2(vec2(10.0, 6.0)),
        egui::TextEdit::singleline(value)
            .password(true)
            .frame(false)
            .desired_width(f32::INFINITY)
            .font(Font::Regular.id(12.0)),
    );
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_label(label));
    focus_ring(ui, area, &response);
    response
}

pub fn picker<'a>(
    ui: &Ui,
    area: Rect,
    label: &str,
    options: impl Iterator<Item = &'a str>,
) -> Option<String> {
    let response = icon_button("chevron-down", label).show(ui, area);
    let mut choice = None;
    egui::Popup::menu(&response)
        .width(260.0)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            let id = response.id.with("filter");
            let mut query = ui.data_mut(|d| d.get_temp::<String>(id).unwrap_or_default());
            ui.add(
                egui::TextEdit::singleline(&mut query)
                    .hint_text("Filter choices")
                    .desired_width(248.0),
            );
            let filter = query.to_lowercase();
            egui::ScrollArea::vertical()
                .max_height(200.0)
                .show(ui, |ui| {
                    for item in options.filter(|s| s.to_lowercase().contains(&filter)) {
                        if ui.selectable_label(false, item).clicked() {
                            choice = Some(item.to_owned());
                            query.clear();
                            ui.close();
                        }
                    }
                });
            ui.data_mut(|d| d.insert_temp(id, query));
        });
    choice
}

/// A button that opens a list of actions, given as label, explanation and whether it's available.
pub fn menu(ui: &Ui, area: Rect, button: Button, items: &[(&str, &str, bool)]) -> Option<usize> {
    const WIDTH: f32 = 270.0;
    let response = button.show(ui, area);
    let mut choice = None;
    egui::Popup::menu(&response).width(WIDTH).show(|ui| {
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        for (index, (label, hint, enabled)) in items.iter().enumerate() {
            let height = if hint.is_empty() { 34.0 } else { 48.0 };
            let (row, _) = ui.allocate_exact_size(vec2(WIDTH, height), Sense::hover());
            let item = clickable(ui, row, ui.id().with(("menu", index)), label, *enabled);
            if *enabled && item.hovered() {
                fill(ui, row, HOVER);
            }
            let top = if hint.is_empty() { 0.0 } else { 5.0 };
            text(
                ui,
                self::rect(
                    row.left() + 10.0,
                    row.top() + top,
                    WIDTH - 20.0,
                    if hint.is_empty() { height } else { 20.0 },
                ),
                label,
                Font::Medium.id(12.0),
                if *enabled { TEXT } else { MUTED },
                Align::Min,
            );
            if !hint.is_empty() {
                text(
                    ui,
                    self::rect(row.left() + 10.0, row.top() + 25.0, WIDTH - 20.0, 16.0),
                    hint,
                    Font::Regular.id(11.0),
                    if *enabled { SECONDARY } else { MUTED },
                    Align::Min,
                );
            }
            focus_ring(ui, row, &item);
            if item.clicked() {
                choice = Some(index);
                ui.close();
            }
        }
    });
    choice
}

/// Heading of a part that opens and closes. `detail` says what is inside. True when clicked.
pub fn fold(ui: &Ui, area: Rect, label: &str, detail: &str, open: bool) -> bool {
    let response = clickable(ui, area, ui.id().with(("fold", label)), label, true);
    fill(ui, area, if response.hovered() { HOVER } else { INPUT });
    icon(
        ui,
        inset(area, 10.0, 12.0, 12.0),
        if open {
            "chevron-down"
        } else {
            "chevron-right"
        },
        SECONDARY,
    );
    text(
        ui,
        inset(area, 32.0, area.width() * 0.5 - 32.0, area.height()),
        label,
        Font::Semi.id(12.0),
        TEXT,
        Align::Min,
    );
    text(
        ui,
        inset_right(area, 12.0, area.width() * 0.5 - 12.0, area.height()),
        detail,
        Font::Regular.id(11.0),
        SECONDARY,
        Align::Max,
    );
    focus_ring(ui, area, &response);
    response.clicked()
}
