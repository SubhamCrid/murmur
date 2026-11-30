use egui::{Color32, FontData, FontDefinitions, FontFamily, Margin, Rounding, Stroke, Style, Visuals};
use flow_core::UiTheme;
use os_bridge::windows_prefers_dark_theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavIcon {
    Home,
    Dictionary,
    Snippets,
    Style,
    Notes,
    Settings,
    Help,
}

pub struct Palette {
    pub is_dark: bool,
    pub bg_canvas: Color32,
    pub bg_sidebar: Color32,
    pub bg_card: Color32,
    pub bg_subtle: Color32,
    pub bg_hover: Color32,
    pub border: Color32,
    pub text_primary: Color32,
    pub text_secondary: Color32,
    pub text_muted: Color32,
    pub btn_primary_bg: Color32,
    pub btn_primary_fg: Color32,
    pub accent: Color32,
    pub accent_soft: Color32,
    pub mint: Color32,
    pub mint_soft: Color32,
    pub danger: Color32,
    pub danger_soft: Color32,
    pub banner_bg: Color32,
    pub banner_border: Color32,
}

pub fn resolve_is_dark(theme: UiTheme) -> bool {
    match theme {
        UiTheme::System => windows_prefers_dark_theme(),
        UiTheme::Light => false,
        UiTheme::Dark => true,
    }
}

pub fn palette(theme: UiTheme) -> Palette {
    if resolve_is_dark(theme) {
        Palette {
            is_dark: true,
            bg_canvas: Color32::from_rgb(14, 14, 16),
            bg_sidebar: Color32::from_rgb(20, 20, 23),
            bg_card: Color32::from_rgb(26, 26, 30),
            bg_subtle: Color32::from_rgb(36, 36, 41),
            bg_hover: Color32::from_rgb(44, 44, 51),
            border: Color32::from_rgb(41, 41, 48),
            text_primary: Color32::from_rgb(244, 244, 245),
            text_secondary: Color32::from_rgb(212, 212, 216),
            text_muted: Color32::from_rgb(142, 142, 152),
            btn_primary_bg: Color32::from_rgb(244, 244, 245),
            btn_primary_fg: Color32::from_rgb(24, 24, 27),
            accent: Color32::from_rgb(167, 139, 250),
            accent_soft: Color32::from_rgba_unmultiplied(167, 139, 250, 28),
            mint: Color32::from_rgb(52, 211, 153),
            mint_soft: Color32::from_rgba_unmultiplied(52, 211, 153, 24),
            danger: Color32::from_rgb(248, 113, 113),
            danger_soft: Color32::from_rgba_unmultiplied(248, 113, 113, 24),
            banner_bg: Color32::from_rgb(23, 23, 28),
            banner_border: Color32::from_rgb(42, 42, 52),
        }
    } else {
        Palette {
            is_dark: false,
            bg_canvas: Color32::from_rgb(250, 249, 246),
            bg_sidebar: Color32::from_rgb(243, 241, 236),
            bg_card: Color32::from_rgb(255, 255, 255),
            bg_subtle: Color32::from_rgb(239, 236, 230),
            bg_hover: Color32::from_rgb(231, 228, 220),
            border: Color32::from_rgb(230, 227, 220),
            text_primary: Color32::from_rgb(24, 24, 27),
            text_secondary: Color32::from_rgb(82, 82, 91),
            text_muted: Color32::from_rgb(113, 113, 122),
            btn_primary_bg: Color32::from_rgb(24, 24, 27),
            btn_primary_fg: Color32::from_rgb(255, 255, 255),
            accent: Color32::from_rgb(109, 40, 217),
            accent_soft: Color32::from_rgba_unmultiplied(109, 40, 217, 20),
            mint: Color32::from_rgb(5, 150, 105),
            mint_soft: Color32::from_rgba_unmultiplied(5, 150, 105, 22),
            danger: Color32::from_rgb(220, 38, 38),
            danger_soft: Color32::from_rgba_unmultiplied(220, 38, 38, 20),
            banner_bg: Color32::from_rgb(245, 243, 238),
            banner_border: Color32::from_rgb(229, 225, 216),
        }
    }
}

pub fn apply_theme(ctx: &egui::Context, theme: UiTheme) {
    let p = palette(theme);
    let mut style = Style::default();
    let mut visuals = if p.is_dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };

    visuals.panel_fill = p.bg_canvas;
    visuals.window_fill = p.bg_card;
    visuals.faint_bg_color = p.bg_subtle;
    visuals.extreme_bg_color = p.bg_card;
    visuals.selection.bg_fill = p.accent_soft;
    visuals.selection.stroke = Stroke::new(1.0_f32, p.accent);

    visuals.widgets.noninteractive.bg_fill = p.bg_card;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, p.border);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, p.text_primary);
    visuals.widgets.noninteractive.rounding = Rounding::same(8.0);

    visuals.widgets.inactive.bg_fill = p.bg_subtle;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, p.border);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, p.text_primary);
    visuals.widgets.inactive.rounding = Rounding::same(8.0);

    visuals.widgets.hovered.bg_fill = p.bg_hover;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, p.border);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, p.text_primary);
    visuals.widgets.hovered.rounding = Rounding::same(8.0);

    visuals.widgets.active.bg_fill = p.btn_primary_bg;
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, p.btn_primary_fg);
    visuals.widgets.active.rounding = Rounding::same(8.0);

    style.visuals = visuals;
    style.spacing.item_spacing = egui::vec2(10.0, 10.0);
    style.spacing.button_padding = egui::vec2(12.0, 6.0);
    style.spacing.window_margin = Margin::same(18.0);
    ctx.set_style(style);
}

pub fn editorial_font(size: f32) -> egui::FontId {
    egui::FontId::new(size, FontFamily::Name("editorial".into()))
}

pub fn card(ui: &mut egui::Ui, p: &Palette, add_contents: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::none()
        .fill(p.bg_card)
        .stroke(Stroke::new(1.0_f32, p.border))
        .rounding(Rounding::same(12.0))
        .inner_margin(Margin::same(18.0))
        .show(ui, add_contents);
}

pub fn banner_card(ui: &mut egui::Ui, p: &Palette, add_contents: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::none()
        .fill(p.banner_bg)
        .stroke(Stroke::new(1.0_f32, p.banner_border))
        .rounding(Rounding::same(12.0))
        .inner_margin(Margin::symmetric(18.0, 14.0))
        .show(ui, add_contents);
}

pub fn pill_badge(ui: &mut egui::Ui, text: &str, fill: Color32, text_color: Color32) {
    egui::Frame::none()
        .fill(fill)
        .rounding(Rounding::same(99.0))
        .inner_margin(Margin::symmetric(9.0, 3.0))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(text).size(11.5).strong().color(text_color));
        });
}

pub fn keycap_badge(ui: &mut egui::Ui, text: &str, p: &Palette) {
    egui::Frame::none()
        .fill(p.bg_subtle)
        .stroke(Stroke::new(1.0_f32, p.border))
        .rounding(Rounding::same(6.0))
        .inner_margin(Margin::symmetric(8.0, 3.0))
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(text)
                    .size(11.5)
                    .strong()
                    .color(p.text_primary),
            );
        });
}

pub fn primary_button(ui: &mut egui::Ui, label: &str, p: &Palette) -> egui::Response {
    let btn = egui::Button::new(
        egui::RichText::new(label)
            .size(12.5)
            .strong()
            .color(p.btn_primary_fg),
    )
    .fill(p.btn_primary_bg)
    .stroke(Stroke::NONE)
    .rounding(Rounding::same(8.0))
    .min_size(egui::vec2(0.0, 30.0));
    ui.add(btn)
}

pub fn secondary_button(ui: &mut egui::Ui, label: &str, p: &Palette) -> egui::Response {
    let btn = egui::Button::new(egui::RichText::new(label).size(12.5).color(p.text_primary))
        .fill(p.bg_subtle)
        .stroke(Stroke::new(1.0_f32, p.border))
        .rounding(Rounding::same(8.0))
        .min_size(egui::vec2(0.0, 28.0));
    ui.add(btn)
}

pub fn subtle_button(ui: &mut egui::Ui, label: &str, p: &Palette, danger: bool) -> egui::Response {
    let fg = if danger { p.danger } else { p.text_secondary };
    let btn = egui::Button::new(egui::RichText::new(label).size(12.0).color(fg))
        .fill(Color32::TRANSPARENT)
        .stroke(Stroke::NONE)
        .rounding(Rounding::same(6.0));
    ui.add(btn)
}

pub fn toggle_switch(ui: &mut egui::Ui, value: &mut bool, p: &Palette) -> egui::Response {
    let desired = egui::vec2(34.0, 19.0);
    let (rect, mut resp) = ui.allocate_exact_size(desired, egui::Sense::click());
    if resp.clicked() {
        *value = !*value;
        resp.mark_changed();
    }
    let track_col = if *value {
        if p.is_dark { p.accent } else { p.btn_primary_bg }
    } else {
        p.bg_hover
    };
    let painter = ui.painter();
    painter.rect(
        rect,
        Rounding::same(99.0),
        track_col,
        Stroke::new(1.0_f32, if *value { track_col } else { p.border }),
    );
    let r = 6.8;
    let cx = if *value {
        rect.right() - 9.5
    } else {
        rect.left() + 9.5
    };
    let thumb_col = if *value && p.is_dark {
        Color32::from_rgb(16, 16, 20)
    } else {
        Color32::WHITE
    };
    painter.circle_filled(egui::pos2(cx, rect.center().y), r, thumb_col);
    resp
}

pub fn segmented_tabs<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    current: &mut T,
    options: &[(T, &str)],
    p: &Palette,
) -> bool {
    let mut changed = false;
    egui::Frame::none()
        .fill(p.bg_subtle)
        .stroke(Stroke::new(1.0_f32, p.border))
        .rounding(Rounding::same(9.0))
        .inner_margin(Margin::same(3.0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for &(val, label) in options {
                    let active = *current == val;
                    let fill = if active { p.bg_card } else { Color32::TRANSPARENT };
                    let text_col = if active { p.text_primary } else { p.text_muted };
                    let stroke = if active {
                        Stroke::new(1.0_f32, p.border)
                    } else {
                        Stroke::NONE
                    };
                    let btn = egui::Button::new(egui::RichText::new(label).size(12.0).color(text_col))
                        .fill(fill)
                        .stroke(stroke)
                        .rounding(Rounding::same(7.0));
                    if ui.add(btn).clicked() && !active {
                        *current = val;
                        changed = true;
                    }
                }
            });
        });
    changed
}

pub fn setting_row(
    ui: &mut egui::Ui,
    title: &str,
    subtitle: &str,
    p: &Palette,
    right: impl FnOnce(&mut egui::Ui),
) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.label(egui::RichText::new(title).size(13.5).strong().color(p.text_primary));
            if !subtitle.is_empty() {
                ui.label(egui::RichText::new(subtitle).size(12.0).color(p.text_muted));
            }
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), right);
    });
}

pub fn divider(ui: &mut egui::Ui, p: &Palette) {
    ui.add_space(4.0);
    let rect = ui.allocate_space(egui::vec2(ui.available_width(), 1.0)).1;
    ui.painter()
        .line_segment([rect.left_center(), rect.right_center()], Stroke::new(1.0_f32, p.border));
    ui.add_space(4.0);
}

pub fn paint_brand_mark(ui: &mut egui::Ui, accent: Color32, fg: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(24.0, 24.0), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, Rounding::same(6.0), accent.gamma_multiply(0.16));
    let heights = [6.0_f32, 13.0, 9.0, 5.0];
    for (i, h) in heights.iter().enumerate() {
        let x = rect.left() + 4.5 + (i as f32) * 4.2;
        let cy = rect.center().y;
        let bar = egui::Rect::from_min_max(
            egui::pos2(x, cy - h * 0.5),
            egui::pos2(x + 2.3, cy + h * 0.5),
        );
        painter.rect_filled(bar, Rounding::same(1.15), fg);
    }
}

pub fn configure_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    for (name, path) in [
        ("segoe_ui", r"C:\Windows\Fonts\segoeui.ttf"),
        ("segoe_sym", r"C:\Windows\Fonts\seguisym.ttf"),
    ] {
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert(name.to_string(), FontData::from_owned(bytes).into());
            fonts
                .families
                .entry(FontFamily::Proportional)
                .or_default()
                .push(name.to_string());
        }
    }
    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\georgia.ttf") {
        fonts
            .font_data
            .insert("georgia".to_string(), FontData::from_owned(bytes).into());
        fonts
            .families
            .insert(FontFamily::Name("editorial".into()), vec!["georgia".into()]);
    } else {
        fonts.families.insert(
            FontFamily::Name("editorial".into()),
            fonts
                .families
                .get(&FontFamily::Proportional)
                .cloned()
                .unwrap_or_default(),
        );
    }
    ctx.set_fonts(fonts);
}

pub fn paint_nav_icon(p: &egui::Painter, rect: egui::Rect, icon: NavIcon, color: Color32) {
    let c = rect.center();
    let stroke = Stroke::new(1.4_f32, color);

    match icon {
        NavIcon::Home => {
            let roof = [
                egui::pos2(c.x - 5.5, c.y - 0.5),
                egui::pos2(c.x, c.y - 5.5),
                egui::pos2(c.x + 5.5, c.y - 0.5),
            ];
            p.line_segment([roof[0], roof[1]], stroke);
            p.line_segment([roof[1], roof[2]], stroke);
            let body = egui::Rect::from_min_max(
                egui::pos2(c.x - 4.0, c.y - 1.0),
                egui::pos2(c.x + 4.0, c.y + 5.2),
            );
            p.line_segment([body.left_top(), body.left_bottom()], stroke);
            p.line_segment([body.right_top(), body.right_bottom()], stroke);
            p.line_segment([body.left_bottom(), body.right_bottom()], stroke);
        }
        NavIcon::Dictionary => {
            p.text(
                c,
                egui::Align2::CENTER_CENTER,
                "Aa",
                egui::FontId::proportional(11.5),
                color,
            );
        }
        NavIcon::Snippets => {
            let inner = egui::Rect::from_center_size(c, egui::vec2(5.2, 5.2));
            p.rect_stroke(inner, Rounding::ZERO, stroke);
            for (dx, dy) in [(-4.2, -4.2), (4.2, -4.2), (-4.2, 4.2), (4.2, 4.2)] {
                p.circle_stroke(egui::pos2(c.x + dx, c.y + dy), 1.6, stroke);
            }
        }
        NavIcon::Style => {
            let pts = [
                egui::pos2(c.x, c.y - 6.0),
                egui::pos2(c.x + 1.8, c.y - 1.8),
                egui::pos2(c.x + 6.0, c.y),
                egui::pos2(c.x + 1.8, c.y + 1.8),
                egui::pos2(c.x, c.y + 6.0),
                egui::pos2(c.x - 1.8, c.y + 1.8),
                egui::pos2(c.x - 6.0, c.y),
                egui::pos2(c.x - 1.8, c.y - 1.8),
            ];
            p.add(egui::Shape::closed_line(pts.to_vec(), stroke));
        }
        NavIcon::Notes => {
            let box_r = egui::Rect::from_center_size(c, egui::vec2(10.5, 11.0));
            p.rect_stroke(box_r, Rounding::same(2.0), stroke);
            p.line_segment(
                [egui::pos2(c.x - 3.0, c.y - 2.0), egui::pos2(c.x + 3.0, c.y - 2.0)],
                stroke,
            );
            p.line_segment(
                [egui::pos2(c.x - 3.0, c.y + 1.5), egui::pos2(c.x + 1.5, c.y + 1.5)],
                stroke,
            );
        }
        NavIcon::Settings => {
            p.circle_stroke(c, 2.6, stroke);
            for k in 0..6 {
                let ang = (k as f32) * std::f32::consts::TAU / 6.0;
                let (s, cs) = ang.sin_cos();
                p.line_segment(
                    [
                        egui::pos2(c.x + cs * 3.6, c.y + s * 3.6),
                        egui::pos2(c.x + cs * 5.6, c.y + s * 5.6),
                    ],
                    stroke,
                );
            }
        }
        NavIcon::Help => {
            p.circle_stroke(c, 5.8, stroke);
            p.text(
                c,
                egui::Align2::CENTER_CENTER,
                "?",
                egui::FontId::proportional(10.5),
                color,
            );
        }
    }
}

pub fn paint_status_dot(ui: &mut egui::Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(10.0, 12.0), egui::Sense::hover());
    ui.painter_at(rect).circle_filled(rect.center(), 3.4, color);
}

/// Compact circular `(i)` indicator that reveals a clean tooltip on hover.
pub fn info_icon(ui: &mut egui::Ui, tooltip: &str, p: &Palette) {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::hover());
    let hovered = resp.hovered();
    let ring = if hovered { p.accent } else { p.border };
    let text = if hovered { p.accent } else { p.text_muted };
    let fill = if hovered { p.accent_soft } else { Color32::TRANSPARENT };
    let painter = ui.painter_at(rect);
    painter.circle_filled(rect.center(), 7.0, fill);
    painter.circle_stroke(rect.center(), 7.0, Stroke::new(1.0_f32, ring));
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        "i",
        egui::FontId::proportional(10.5),
        text,
    );
    resp.on_hover_ui(|ui| {
        ui.set_max_width(280.0);
        ui.label(egui::RichText::new(tooltip).size(12.0).color(p.text_primary));
    });
}
