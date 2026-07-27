use eframe::egui::{self, Color32, CornerRadius, FontId, Stroke, Vec2, Visuals};

// Design tokens from the Polestar Diagnostics prototype
pub const BG: Color32 = Color32::from_rgb(0x0A, 0x0A, 0x0B);
pub const SURFACE: Color32 = Color32::from_rgb(0x13, 0x13, 0x16);
pub const SURFACE_2: Color32 = Color32::from_rgb(0x1A, 0x1A, 0x1E);
pub const SURFACE_3: Color32 = Color32::from_rgb(0x23, 0x23, 0x28);
pub const LINE: Color32 = Color32::from_rgb(0x2A, 0x2A, 0x30);
pub const LINE_SOFT: Color32 = Color32::from_rgb(0x1F, 0x1F, 0x24);
pub const TEXT: Color32 = Color32::from_rgb(0xF2, 0xF2, 0xF3);
pub const TEXT_2: Color32 = Color32::from_rgb(0xA4, 0xA4, 0xAC);
pub const TEXT_3: Color32 = Color32::from_rgb(0x6A, 0x6A, 0x73);
pub const ORANGE: Color32 = Color32::from_rgb(0xFF, 0x7A, 0x1A);
pub const GREEN: Color32 = Color32::from_rgb(0x6A, 0xD1, 0x7A);
pub const WARN: Color32 = Color32::from_rgb(0xF1, 0xC1, 0x4B);
pub const RED: Color32 = Color32::from_rgb(0xEF, 0x6B, 0x62);
pub const ACCENT_DARK: Color32 = Color32::from_rgb(0xFF, 0xFF, 0xFF);

// Legacy aliases used by existing tab code
pub const CARD_BG: Color32 = SURFACE;
pub const TEXT_DIM: Color32 = TEXT_2;
pub const TAB_INACTIVE: Color32 = SURFACE;
pub const CARD_CORNER: CornerRadius = CornerRadius::ZERO;
pub const BUTTON_CORNER: CornerRadius = CornerRadius::ZERO;

pub fn apply(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();

    fonts.font_data.insert(
        "Inter".to_owned(),
        std::sync::Arc::new(egui::FontData::from_static(
            include_bytes!("../fonts/InterVariable.ttf"),
        )),
    );
    fonts.font_data.insert(
        "JetBrainsMono".to_owned(),
        std::sync::Arc::new(egui::FontData::from_static(
            include_bytes!("../fonts/JetBrainsMono-Regular.ttf"),
        )),
    );

    fonts.families.get_mut(&egui::FontFamily::Proportional).unwrap()
        .insert(0, "Inter".to_owned());
    fonts.families.get_mut(&egui::FontFamily::Monospace).unwrap()
        .insert(0, "JetBrainsMono".to_owned());

    ctx.set_fonts(fonts);

    let mut visuals = Visuals::dark();
    visuals.panel_fill = BG;
    visuals.window_fill = SURFACE;
    visuals.faint_bg_color = SURFACE;
    visuals.extreme_bg_color = SURFACE_2;
    visuals.widgets.noninteractive.bg_fill = SURFACE;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT_2);
    visuals.widgets.inactive.bg_fill = SURFACE;
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, LINE_SOFT);
    visuals.widgets.hovered.bg_fill = SURFACE_2;
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, ORANGE);
    visuals.widgets.active.bg_fill = SURFACE_3;
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, ORANGE);
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, ORANGE);
    visuals.selection.bg_fill = Color32::from_rgba_premultiplied(0xFF, 0x7A, 0x1A, 36);
    visuals.selection.stroke = Stroke::new(1.0, ORANGE);
    visuals.window_fill = SURFACE;
    visuals.window_stroke = Stroke::new(1.0, LINE);
    visuals.window_shadow = egui::Shadow {
        offset: [0, 4],
        blur: 16,
        spread: 0,
        color: Color32::from_black_alpha(120),
    };
    visuals.popup_shadow = egui::Shadow {
        offset: [0, 4],
        blur: 16,
        spread: 0,
        color: Color32::from_black_alpha(120),
    };
    visuals.window_corner_radius = egui::CornerRadius::same(2);
    ctx.set_visuals(visuals);

    let mut style = (*ctx.global_style()).clone();
    style.spacing.item_spacing = Vec2::new(8.0, 6.0);
    style.spacing.button_padding = Vec2::new(22.0, 8.0);
    ctx.set_global_style(style);
}

// --- Typography helpers ---

pub fn section_label(text: &str) -> egui::RichText {
    egui::RichText::new(text.to_uppercase())
        .font(FontId::proportional(12.0))
        .color(TEXT_2)
}

pub fn page_title(text: &str) -> egui::RichText {
    egui::RichText::new(text)
        .font(FontId::proportional(30.0))
        .color(TEXT)
        .weak()
}

pub fn heading(text: &str) -> egui::RichText {
    egui::RichText::new(text)
        .font(FontId::proportional(18.0))
        .color(TEXT)
}

pub fn hero_value(text: &str) -> egui::RichText {
    egui::RichText::new(text)
        .font(FontId::proportional(68.0))
        .color(ORANGE)
}

pub fn stat_value(text: &str) -> egui::RichText {
    egui::RichText::new(text)
        .font(FontId::proportional(32.0))
        .color(TEXT)
}

pub fn stat_unit(text: &str) -> egui::RichText {
    egui::RichText::new(text)
        .font(FontId::proportional(14.0))
        .color(TEXT_2)
}

pub fn value(text: &str) -> egui::RichText {
    egui::RichText::new(text)
        .font(FontId::proportional(15.0))
        .color(TEXT)
}

pub fn label(text: &str) -> egui::RichText {
    egui::RichText::new(text)
        .font(FontId::proportional(13.0))
        .color(TEXT_2)
}

pub fn mono(text: &str) -> egui::RichText {
    egui::RichText::new(text)
        .font(FontId::monospace(13.0))
        .color(TEXT)
}

pub fn mono_dim(text: &str) -> egui::RichText {
    egui::RichText::new(text)
        .font(FontId::monospace(12.0))
        .color(TEXT_3)
}

// --- Icons (Unicode characters from Inter font) ---

pub const ICON_REFRESH: &str = "↻";
pub const ICON_DOWNLOAD: &str = "↓";
pub const ICON_ARROW_R: &str = "→";
pub const ICON_DIAMOND: &str = "◆";
pub const ICON_BULLET: &str = "•";

fn icon_char(ui: &mut egui::Ui, ch: &str, color: Color32) {
    ui.label(
        egui::RichText::new(ch)
            .font(FontId::proportional(16.0))
            .color(color),
    );
}

pub fn icon_search(ui: &mut egui::Ui, _size: f32, color: Color32) {
    let size = 16.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
    let p = ui.painter();
    let c = rect.center() + Vec2::new(-1.5, -1.5);
    let r = size * 0.26;
    p.circle_stroke(c, r, Stroke::new(1.6, color));
    let tip = c + Vec2::new(r * 0.71, r * 0.71);
    let end = c + Vec2::new(size * 0.36, size * 0.36);
    p.line_segment([tip, end], Stroke::new(1.8, color));
}

pub fn icon_refresh(ui: &mut egui::Ui, _size: f32, color: Color32) {
    icon_char(ui, "↻", color);
}

pub fn icon_plug(ui: &mut egui::Ui, _size: f32, color: Color32) {
    let size = 16.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
    let p = ui.painter();
    let c = rect.center();
    let s = Stroke::new(1.5, color);
    p.line_segment([c + Vec2::new(-3.0, -6.0), c + Vec2::new(-3.0, -1.0)], s);
    p.line_segment([c + Vec2::new(3.0, -6.0), c + Vec2::new(3.0, -1.0)], s);
    p.line_segment([c + Vec2::new(-5.5, -1.0), c + Vec2::new(5.5, -1.0)], s);
    p.line_segment([c + Vec2::new(-5.5, -1.0), c + Vec2::new(-5.5, 3.0)], s);
    p.line_segment([c + Vec2::new(5.5, -1.0), c + Vec2::new(5.5, 3.0)], s);
    p.line_segment([c + Vec2::new(-5.5, 3.0), c + Vec2::new(0.0, 5.5)], s);
    p.line_segment([c + Vec2::new(5.5, 3.0), c + Vec2::new(0.0, 5.5)], s);
    p.line_segment([c + Vec2::new(0.0, 5.5), c + Vec2::new(0.0, 7.5)], s);
}

pub fn icon_download(ui: &mut egui::Ui, _size: f32, color: Color32) {
    icon_char(ui, "↓", color);
}

pub fn icon_arrow_right(ui: &mut egui::Ui, _size: f32, color: Color32) {
    icon_char(ui, "→", color);
}

// --- Styled input field (underline style) ---

pub fn underline_input(ui: &mut egui::Ui, text: &mut String, hint: &str, width: f32) -> egui::Response {
    let id = ui.next_auto_id();
    let has_focus = ui.memory(|m| m.has_focus(id));
    let line_color = if has_focus { ORANGE } else { LINE };

    let response = ui.add(
        egui::TextEdit::singleline(text)
            .id(id)
            .hint_text(
                egui::RichText::new(hint)
                    .font(FontId::monospace(20.0))
                    .color(TEXT_3),
            )
            .font(FontId::monospace(20.0))
            .text_color(TEXT)
            .desired_width(width)
            .frame(egui::Frame::NONE)
            .margin(egui::Vec2::new(0.0, 8.0)),
    );

    let rect = response.rect;
    ui.painter().line_segment(
        [
            egui::Pos2::new(rect.min.x, rect.max.y),
            egui::Pos2::new(rect.max.x, rect.max.y),
        ],
        Stroke::new(1.0, line_color),
    );

    response
}

// --- Buttons ---

pub fn accent_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    accent_button_with_icon(ui, text, None)
}

pub fn accent_button_with_icon(
    ui: &mut egui::Ui,
    text: &str,
    icon: Option<fn(&mut egui::Ui, f32, Color32)>,
) -> egui::Response {
    let font = FontId::proportional(14.0);
    let text_width = ui.painter().layout_no_wrap(text.to_string(), font.clone(), TEXT).size().x;
    let icon_space = if icon.is_some() { 26.0 } else { 0.0 };
    let padding = 44.0;
    let width = (text_width + icon_space + padding).max(120.0);
    let desired = Vec2::new(width, 44.0);
    let (rect, response) = ui.allocate_at_least(desired, egui::Sense::click());
    let hovered = response.hovered();
    let bg = if hovered { Color32::from_rgb(0xFF, 0x8C, 0x3D) } else { ORANGE };
    ui.painter().rect_filled(rect, 2.0, bg);

    let mut cursor = rect.min + Vec2::new(22.0, (rect.height() - 16.0) / 2.0);
    if let Some(draw_icon) = icon {
        let icon_rect = egui::Rect::from_min_size(cursor, Vec2::splat(16.0));
        let mut icon_ui = ui.new_child(egui::UiBuilder::new().max_rect(icon_rect));
        draw_icon(&mut icon_ui, 16.0, TEXT);
        cursor.x += 26.0;
    }
    let text_pos = egui::Pos2::new(cursor.x, rect.center().y);
    ui.painter().text(
        text_pos,
        egui::Align2::LEFT_CENTER,
        text,
        font,
        TEXT,
    );
    response
}

pub fn ghost_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ghost_button_with_icon(ui, text, None)
}

pub fn ghost_button_with_icon(
    ui: &mut egui::Ui,
    text: &str,
    icon: Option<fn(&mut egui::Ui, f32, Color32)>,
) -> egui::Response {
    let font = FontId::proportional(14.0);
    let text_width = ui.painter().layout_no_wrap(text.to_string(), font.clone(), TEXT).size().x;
    let icon_space = if icon.is_some() { 26.0 } else { 0.0 };
    let padding = 44.0;
    let width = (text_width + icon_space + padding).max(120.0);
    let desired = Vec2::new(width, 44.0);
    let (rect, response) = ui.allocate_at_least(desired, egui::Sense::click());
    let hovered = response.hovered();
    let border = if hovered { ORANGE } else { LINE };
    ui.painter().rect_stroke(rect, 2.0, Stroke::new(1.0, border), egui::StrokeKind::Outside);

    let mut cursor = rect.min + Vec2::new(22.0, (rect.height() - 16.0) / 2.0);
    if let Some(draw_icon) = icon {
        let icon_rect = egui::Rect::from_min_size(cursor, Vec2::splat(16.0));
        let mut icon_ui = ui.new_child(egui::UiBuilder::new().max_rect(icon_rect));
        draw_icon(&mut icon_ui, 16.0, TEXT);
        cursor.x += 26.0;
    }
    let text_pos = egui::Pos2::new(cursor.x, rect.center().y);
    ui.painter().text(
        text_pos,
        egui::Align2::LEFT_CENTER,
        text,
        font,
        TEXT,
    );
    response
}

// --- Layout helpers ---

pub fn card(ui: &mut egui::Ui, add_contents: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(SURFACE)
        .corner_radius(CornerRadius::ZERO)
        .stroke(Stroke::new(1.0, LINE_SOFT))
        .inner_margin(24.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add_contents(ui);
        });
}

pub fn section_header(ui: &mut egui::Ui, text: &str) {
    ui.label(section_label(text));
    ui.add_space(6.0);
    // Orange accent underline
    let rect = ui.cursor();
    let painter = ui.painter();
    let y = rect.min.y;
    painter.line_segment(
        [egui::Pos2::new(rect.min.x, y), egui::Pos2::new(rect.min.x + 48.0, y)],
        Stroke::new(1.0, ORANGE),
    );
    let full_width = ui.available_width();
    painter.line_segment(
        [egui::Pos2::new(rect.min.x + 48.0, y), egui::Pos2::new(rect.min.x + full_width, y)],
        Stroke::new(1.0, LINE_SOFT),
    );
    ui.add_space(14.0);
}

pub fn stat_row(ui: &mut egui::Ui, lbl: &str, val: &str) {
    ui.horizontal(|ui| {
        ui.label(label(lbl));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(value(val));
        });
    });
    // Subtle separator line
    let rect = ui.cursor();
    let w = ui.available_width();
    ui.painter().line_segment(
        [egui::Pos2::new(rect.min.x, rect.min.y), egui::Pos2::new(rect.min.x + w, rect.min.y)],
        Stroke::new(1.0, LINE_SOFT),
    );
    ui.add_space(2.0);
}

pub fn kv_row(ui: &mut egui::Ui, lbl: &str, val: &str) {
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(lbl)
                .font(FontId::proportional(13.0))
                .color(TEXT_2),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                egui::RichText::new(val)
                    .font(FontId::proportional(15.0))
                    .color(TEXT),
            );
        });
    });
    ui.add_space(6.0);
    // Bottom border
    let rect = ui.cursor();
    let w = ui.available_width();
    ui.painter().line_segment(
        [egui::Pos2::new(rect.min.x, rect.min.y), egui::Pos2::new(rect.min.x + w, rect.min.y)],
        Stroke::new(1.0, LINE_SOFT),
    );
}
