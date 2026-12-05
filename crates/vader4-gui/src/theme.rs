//! Look & feel: dark theme, CJK-capable fonts and small layout helpers.

use eframe::egui::{
    self, Color32, FontData, FontDefinitions, FontFamily, FontId, Margin, RichText, Rounding,
    Stroke, TextStyle, Ui, Vec2,
};

pub const ACCENT: Color32 = Color32::from_rgb(79, 156, 255);
pub const ACCENT_DIM: Color32 = Color32::from_rgb(38, 72, 120);
pub const BG: Color32 = Color32::from_rgb(19, 21, 26);
pub const PANEL: Color32 = Color32::from_rgb(24, 27, 33);
pub const CARD: Color32 = Color32::from_rgb(31, 35, 43);
pub const CARD_STROKE: Color32 = Color32::from_rgb(45, 50, 61);
pub const WIDGET: Color32 = Color32::from_rgb(40, 45, 55);
pub const TEXT: Color32 = Color32::from_rgb(222, 226, 233);
pub const MUTED: Color32 = Color32::from_rgb(140, 148, 162);
pub const OK: Color32 = Color32::from_rgb(90, 200, 130);
pub const WARN: Color32 = Color32::from_rgb(240, 190, 90);
pub const ERR: Color32 = Color32::from_rgb(240, 110, 110);

/// Installs fonts and visuals.
pub fn install(ctx: &egui::Context) {
    install_fonts(ctx);

    let mut style = (*ctx.style()).clone();
    style.text_styles = [
        (TextStyle::Heading, FontId::new(20.0, FontFamily::Proportional)),
        (TextStyle::Body, FontId::new(14.0, FontFamily::Proportional)),
        (TextStyle::Button, FontId::new(14.0, FontFamily::Proportional)),
        (TextStyle::Small, FontId::new(12.0, FontFamily::Proportional)),
        (TextStyle::Monospace, FontId::new(13.0, FontFamily::Monospace)),
    ]
    .into();
    style.spacing.item_spacing = Vec2::new(8.0, 8.0);
    style.spacing.button_padding = Vec2::new(10.0, 5.0);
    style.spacing.slider_width = 200.0;
    style.spacing.interact_size.y = 26.0;

    let v = &mut style.visuals;
    *v = egui::Visuals::dark();
    v.panel_fill = PANEL;
    v.window_fill = CARD;
    v.extreme_bg_color = BG;
    v.faint_bg_color = Color32::from_rgb(28, 31, 38);
    v.override_text_color = Some(TEXT);
    v.selection.bg_fill = ACCENT_DIM;
    v.selection.stroke = Stroke::new(1.0_f32, ACCENT);
    v.hyperlink_color = ACCENT;
    v.window_rounding = Rounding::same(10.0);
    v.window_stroke = Stroke::new(1.0_f32, CARD_STROKE);
    let r = Rounding::same(5.0);
    for w in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.rounding = r;
    }
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, CARD_STROKE);
    v.widgets.inactive.bg_fill = WIDGET;
    v.widgets.inactive.weak_bg_fill = WIDGET;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(62, 68, 82));
    v.widgets.hovered.bg_fill = Color32::from_rgb(52, 58, 70);
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(52, 58, 70);
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(70, 78, 94));
    v.widgets.active.bg_fill = ACCENT_DIM;
    v.widgets.active.weak_bg_fill = ACCENT_DIM;
    v.slider_trailing_fill = true;
    ctx.set_style(style);
}

/// Adds a CJK font as fallback so profile names like "常规游戏配置" render.
fn install_fonts(ctx: &egui::Context) {
    // (path, face index inside a .ttc collection: Noto Sans CJK index 2 = Simplified Chinese)
    const CANDIDATES: &[(&str, u32)] = &[
        ("/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc", 2),
        ("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", 2),
        ("/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc", 2),
        ("/usr/share/fonts/noto-cjk/NotoSansCJK-Medium.ttc", 2),
        ("/usr/share/fonts/wenquanyi/wqy-zenhei/wqy-zenhei.ttc", 0),
        ("/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc", 0),
        ("/usr/share/fonts/wenquanyi/wqy-microhei/wqy-microhei.ttc", 0),
    ];
    let mut fonts = FontDefinitions::default();
    if let Some((bytes, index)) = CANDIDATES
        .iter()
        .find_map(|(path, idx)| std::fs::read(path).ok().map(|b| (b, *idx)))
    {
        let mut data = FontData::from_owned(bytes);
        data.index = index;
        fonts.font_data.insert("cjk".into(), data);
        for family in [FontFamily::Proportional, FontFamily::Monospace] {
            fonts.families.entry(family).or_default().push("cjk".into());
        }
    }
    ctx.set_fonts(fonts);
}

/// A titled card with an optional subtitle.
pub fn card<R>(
    ui: &mut Ui,
    title: &str,
    subtitle: Option<&str>,
    add: impl FnOnce(&mut Ui) -> R,
) -> R {
    // Frame width = content + 2 * 16 px margin + 2 * 1 px stroke.
    let content_width = (ui.available_width() - 34.0).max(100.0);
    egui::Frame::none()
        .fill(CARD)
        .stroke(Stroke::new(1.0_f32, CARD_STROKE))
        .rounding(Rounding::same(10.0))
        .inner_margin(Margin::symmetric(16.0, 14.0))
        .show(ui, |ui| {
            ui.set_width(content_width);
            ui.label(RichText::new(title).size(16.0).strong());
            if let Some(sub) = subtitle {
                ui.label(RichText::new(sub).size(12.5).color(MUTED));
            }
            ui.add_space(6.0);
            add(ui)
        })
        .inner
}

/// Single-choice segmented control.
pub fn segmented<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, &str)]) -> bool {
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for (opt, label) in options {
            let selected = *value == *opt;
            let text = if selected {
                RichText::new(*label).color(Color32::WHITE)
            } else {
                RichText::new(*label)
            };
            let button = egui::Button::new(text)
                .fill(if selected { ACCENT_DIM } else { WIDGET })
                .stroke(if selected {
                    Stroke::new(1.0_f32, ACCENT)
                } else {
                    Stroke::NONE
                });
            if ui.add(button).clicked() && !selected {
                *value = *opt;
                changed = true;
            }
        }
    });
    changed
}

/// Small muted helper text.
pub fn hint(ui: &mut Ui, text: impl Into<String>) {
    ui.label(RichText::new(text.into()).size(12.5).color(MUTED));
}

/// Coloured pill label.
pub fn pill(ui: &mut Ui, text: &str, color: Color32) {
    egui::Frame::none()
        .fill(color.gamma_multiply(0.18))
        .stroke(Stroke::new(1.0_f32, color.gamma_multiply(0.6)))
        .rounding(Rounding::same(10.0))
        .inner_margin(Margin::symmetric(8.0, 2.0))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(12.5).color(color));
        });
}

/// Primary (accent-filled) button.
pub fn primary_button(ui: &mut Ui, text: &str, enabled: bool) -> egui::Response {
    let (fill, color) = if enabled {
        (ACCENT, Color32::WHITE)
    } else {
        (Color32::from_rgb(44, 54, 72), Color32::from_rgb(120, 132, 150))
    };
    ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(text).color(color).strong())
            .fill(fill)
            .stroke(Stroke::new(1.0_f32, fill)),
    )
}

/// Label column used in two-column grids.
pub fn field_label(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).color(MUTED));
}
