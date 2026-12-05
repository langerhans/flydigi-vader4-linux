//! Tab contents.

use eframe::egui::{self, RichText, Ui};
use vader4_core::model::{
    ButtonAction, ButtonMapping, CircularityMode, ForceFeedback, GyroActivation, GyroOutputMode,
    LedMode, LiveTriggerEffect, MacroDefinition, MacroStep, MacroTriggerMode, MouseButton,
    PhysicalButton, StickConfig, TriggerConfig, TriggerSide, TurboConfig, TurboMode,
};
use vader4_core::protocol::codec::MAX_MACRO_ACTIONS;
use vader4_core::protocol::screen::MAX_FRAMES;
use vader4_core::protocol::screen_image::Fit;
use vader4_core::protocol::APEX4_SLEEP_OPTIONS_MIN;

use crate::jobs::Job;
use crate::theme::{self, card, field_label, hint, segmented};
use crate::{curve, picker, App, Level, Tab};

const ALL_BUTTONS: [PhysicalButton; 24] = [
    PhysicalButton::A,
    PhysicalButton::B,
    PhysicalButton::X,
    PhysicalButton::Y,
    PhysicalButton::Lb,
    PhysicalButton::Rb,
    PhysicalButton::Lt,
    PhysicalButton::Rt,
    PhysicalButton::Ls,
    PhysicalButton::Rs,
    PhysicalButton::Start,
    PhysicalButton::Select,
    PhysicalButton::Home,
    PhysicalButton::Menu,
    PhysicalButton::DpadUp,
    PhysicalButton::DpadDown,
    PhysicalButton::DpadLeft,
    PhysicalButton::DpadRight,
    PhysicalButton::M1,
    PhysicalButton::M2,
    PhysicalButton::M3,
    PhysicalButton::M4,
    PhysicalButton::C,
    PhysicalButton::Z,
];

fn button_name(b: PhysicalButton) -> &'static str {
    match b {
        PhysicalButton::A => "A",
        PhysicalButton::B => "B",
        PhysicalButton::X => "X",
        PhysicalButton::Y => "Y",
        PhysicalButton::Lb => "LB",
        PhysicalButton::Rb => "RB",
        PhysicalButton::Lt => "LT",
        PhysicalButton::Rt => "RT",
        PhysicalButton::Ls => "L3 (left stick click)",
        PhysicalButton::Rs => "R3 (right stick click)",
        PhysicalButton::Start => "Start",
        PhysicalButton::Select => "Select",
        PhysicalButton::Home => "Home",
        PhysicalButton::Menu => "Menu",
        PhysicalButton::DpadUp => "D-pad up",
        PhysicalButton::DpadDown => "D-pad down",
        PhysicalButton::DpadLeft => "D-pad left",
        PhysicalButton::DpadRight => "D-pad right",
        PhysicalButton::C => "C",
        PhysicalButton::Z => "Z",
        PhysicalButton::M1 => "M1 (back)",
        PhysicalButton::M2 => "M2 (back)",
        PhysicalButton::M3 => "M3 (back)",
        PhysicalButton::M4 => "M4 (back)",
    }
}

fn button_combo(ui: &mut Ui, id: impl std::hash::Hash, selected: &mut PhysicalButton) {
    egui::ComboBox::from_id_salt(id)
        .width(170.0)
        .selected_text(button_name(*selected))
        .show_ui(ui, |ui| {
            for b in ALL_BUTTONS {
                ui.selectable_value(selected, b, button_name(b));
            }
        });
}

fn pct_slider(ui: &mut Ui, value: &mut u8, range: std::ops::RangeInclusive<u8>) -> egui::Response {
    ui.add(egui::Slider::new(value, range).suffix(" %"))
}

pub fn show(app: &mut App, ui: &mut Ui, ctx: &egui::Context) {
    ui.label(RichText::new(app.tab.label()).size(24.0).strong());
    ui.add_space(8.0);
    match app.tab {
        Tab::Controller => controller(app, ui, ctx),
        Tab::Buttons => buttons(app, ui),
        Tab::Sticks => sticks(app, ui),
        Tab::Triggers => triggers(app, ui, ctx),
        Tab::Macros => macros(app, ui),
        Tab::Gyro => gyro(app, ui),
        Tab::Lighting => lighting(app, ui),
        Tab::Screen => screen(app, ui, ctx),
    }
}

// ---- Controller -----------------------------------------------------------------------------

fn controller(app: &mut App, ui: &mut Ui, ctx: &egui::Context) {
    if !app.connected() && !app.busy() {
        card(ui, "No controller found", None, |ui| {
            if let Some(err) = &app.connect_error {
                ui.label(RichText::new(err).color(theme::ERR));
            }
            hint(
                ui,
                "Connect the Apex 4 / Vader 4 Pro with the USB cable or switch it on with the \
                 2.4 GHz dongle plugged in. If it is connected but not found, install the udev \
                 rules from the README and replug it. You can still edit and save profile files.",
            );
            ui.horizontal(|ui| {
                if theme::primary_button(ui, "⟳ Try again", true).clicked() {
                    app.start(Job::Connect, "Connecting", ctx);
                }
            });
        });
        ui.add_space(12.0);
    }

    card(ui, "Profile", Some("Stored in the selected slot on the controller"), |ui| {
        egui::Grid::new("profile_grid")
            .num_columns(2)
            .spacing([18.0, 10.0])
            .show(ui, |ui| {
                field_label(ui, "Name");
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut app.profile.name).desired_width(240.0));
                    let n = app.profile.name.encode_utf16().count();
                    let color = if n > 10 { theme::WARN } else { theme::MUTED };
                    ui.label(RichText::new(format!("{n}/10")).color(color).size(12.5));
                    if n > 10 {
                        hint(ui, "longer names are cut to 10 characters");
                    }
                });
                ui.end_row();
                field_label(ui, "Slot");
                ui.label(format!("{}", app.target_slot));
                ui.end_row();
            });
    });
    ui.add_space(12.0);

    if let Some(mut settings) = app.apex_settings {
        let mut save = false;
        let mut reload = false;
        card(
            ui,
            "Controller settings",
            Some("Apply to the whole controller and are saved right away (not part of a profile)"),
            |ui| {
                egui::Grid::new("apex_settings")
                    .num_columns(2)
                    .spacing([18.0, 12.0])
                    .show(ui, |ui| {
                        field_label(ui, "Sleep after");
                        let options: Vec<(u8, String)> = APEX4_SLEEP_OPTIONS_MIN
                            .iter()
                            .map(|&m| {
                                let label = match m {
                                    0 => "Never".to_string(),
                                    60 => "1 hour".to_string(),
                                    180 => "3 hours".to_string(),
                                    m => format!("{m} min"),
                                };
                                (m, label)
                            })
                            .collect();
                        let refs: Vec<(u8, &str)> =
                            options.iter().map(|(m, l)| (*m, l.as_str())).collect();
                        segmented(ui, &mut settings.sleep_timeout_min, &refs);
                        ui.end_row();
                        field_label(ui, "Profile switching");
                        ui.checkbox(
                            &mut settings.quick_switch_config,
                            "Switch profiles with a button combo on the controller",
                        );
                        ui.end_row();
                        field_label(ui, "Screen status bar");
                        match settings.status_bar_always_on.as_mut() {
                            Some(on) => {
                                ui.checkbox(on, "Always show the status bar");
                            }
                            None => hint(ui, "Only available over the USB cable"),
                        }
                        ui.end_row();
                    });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let changed = app.apex_settings != Some(settings);
                    save = theme::primary_button(ui, "Save settings", changed && !app.busy())
                        .clicked();
                    reload = ui
                        .add_enabled(!app.busy(), egui::Button::new("Reload"))
                        .clicked();
                });
            },
        );
        if save {
            app.start(Job::WriteApexSettings(settings), "Saving settings", ctx);
        } else if reload {
            app.start(Job::ReadApexSettings, "Reading settings", ctx);
        } else {
            // keep edits in the UI until saved
            app.apex_settings = Some(settings);
        }
        ui.add_space(12.0);
    } else if let Some(mut gs) = app.global_settings.clone() {
        let mut save = false;
        card(ui, "Controller settings", Some("Vader 4 Pro global settings"), |ui| {
            egui::Grid::new("global_settings")
                .num_columns(2)
                .spacing([18.0, 12.0])
                .show(ui, |ui| {
                    field_label(ui, "Polling rate");
                    segmented(
                        ui,
                        &mut gs.polling_rate_hz,
                        &[(125, "125 Hz"), (250, "250 Hz"), (500, "500 Hz"), (1000, "1000 Hz")],
                    );
                    ui.end_row();
                    field_label(ui, "Stick resolution");
                    segmented(
                        ui,
                        &mut gs.stick_resolution_bits,
                        &[(8, "8-bit"), (9, "9-bit"), (10, "10-bit"), (11, "11-bit"), (12, "12-bit")],
                    );
                    ui.end_row();
                    field_label(ui, "Sleep after");
                    ui.add(egui::Slider::new(&mut gs.sleep_timeout_min, 0..=120).suffix(" min"));
                    ui.end_row();
                    field_label(ui, "Filters");
                    ui.vertical(|ui| {
                        ui.checkbox(&mut gs.trigger_anti_jitter, "Trigger anti-jitter");
                        ui.checkbox(&mut gs.stick_auto_correct, "Stick auto-correct");
                        ui.checkbox(&mut gs.stick_rebounce_algorithm, "Stick rebound filter");
                    });
                    ui.end_row();
                });
            save = theme::primary_button(ui, "Save settings", !app.busy()).clicked();
        });
        if save {
            app.start(Job::WriteGlobal(gs), "Saving settings", ctx);
        } else {
            app.global_settings = Some(gs);
        }
        ui.add_space(12.0);
    }

    if let Some(d) = &app.device {
        card(ui, "Device", None, |ui| {
            egui::Grid::new("device_grid")
                .num_columns(2)
                .spacing([18.0, 6.0])
                .show(ui, |ui| {
                    for (k, v) in [
                        ("Model", d.model.clone()),
                        ("Connection", d.mode.to_string()),
                        ("Firmware", d.firmware_version.clone()),
                        ("Active slot", d.active_slot.to_string()),
                        ("USB ID", format!("{:04x}:{:04x}", d.vid, d.pid)),
                    ] {
                        field_label(ui, k);
                        ui.label(v);
                        ui.end_row();
                    }
                });
        });
    }
}

// ---- Buttons --------------------------------------------------------------------------------

fn buttons(app: &mut App, ui: &mut Ui) {
    let macro_ids: Vec<u8> = app.profile.macros.definitions.iter().map(|m| m.id).collect();
    let mut add = false;
    let mut remove: Option<usize> = None;
    card(
        ui,
        "Button mapping",
        Some("Buttons without a row keep their normal function"),
        |ui| {
            if app.profile.buttons.mappings.is_empty() {
                hint(ui, "No remapped buttons yet.");
            }
            egui::Grid::new("buttons_grid")
                .num_columns(5)
                .striped(true)
                .spacing([14.0, 8.0])
                .min_col_width(60.0)
                .show(ui, |ui| {
                    if !app.profile.buttons.mappings.is_empty() {
                        for h in ["Button", "Does", "Target", "Turbo", ""] {
                            ui.label(RichText::new(h).color(theme::MUTED).size(12.5));
                        }
                        ui.end_row();
                    }
                    for (idx, mapping) in app.profile.buttons.mappings.iter_mut().enumerate() {
                        button_combo(ui, ("phys", idx), &mut mapping.physical);
                        mapping_row(ui, idx, mapping, &macro_ids);
                        if ui.button("🗑").on_hover_text("Remove this row").clicked() {
                            remove = Some(idx);
                        }
                        ui.end_row();
                    }
                });
            ui.add_space(6.0);
            add = ui.button("＋ Remap a button").clicked();
        },
    );
    if let Some(idx) = remove {
        app.profile.buttons.mappings.remove(idx);
    }
    if add {
        let next = ALL_BUTTONS
            .iter()
            .copied()
            .find(|b| !app.profile.buttons.mappings.iter().any(|m| m.physical == *b));
        match next {
            Some(physical) => app.profile.buttons.mappings.push(ButtonMapping {
                physical,
                action: ButtonAction::GamepadButton {
                    button: PhysicalButton::A,
                },
                turbo: None,
            }),
            None => app.set_status("Every button already has a row", Level::Warn),
        }
    }
}

fn mapping_row(ui: &mut Ui, idx: usize, mapping: &mut ButtonMapping, macro_ids: &[u8]) {
    let mut kind = match &mapping.action {
        ButtonAction::Default => 0,
        ButtonAction::Disabled => 1,
        ButtonAction::GamepadButton { .. } => 2,
        ButtonAction::Macro { .. } => 3,
        ButtonAction::KeyboardKey { .. } => 4,
        ButtonAction::MouseButton { .. } | ButtonAction::Combo { .. } => 5,
    };
    let labels = [
        "Its normal function",
        "Nothing (disabled)",
        "Another button",
        "An onboard macro",
        "Keyboard key (PC only)",
        "Mouse button (PC only)",
    ];
    let prev = kind;
    egui::ComboBox::from_id_salt(("kind", idx))
        .width(170.0)
        .selected_text(labels[kind])
        .show_ui(ui, |ui| {
            for (k, l) in labels.iter().enumerate() {
                ui.selectable_value(&mut kind, k, *l);
            }
        });
    if kind != prev {
        mapping.action = match kind {
            0 => ButtonAction::Default,
            1 => ButtonAction::Disabled,
            2 => ButtonAction::GamepadButton {
                button: PhysicalButton::A,
            },
            3 => ButtonAction::Macro {
                id: macro_ids.first().copied().unwrap_or(1),
            },
            4 => ButtonAction::KeyboardKey { key: "F12".into() },
            _ => ButtonAction::MouseButton {
                button: MouseButton::Left,
            },
        };
    }

    match &mut mapping.action {
        ButtonAction::GamepadButton { button } => button_combo(ui, ("target", idx), button),
        ButtonAction::Macro { id } => {
            if macro_ids.is_empty() {
                ui.label(RichText::new("create a macro first").color(theme::WARN));
            } else {
                egui::ComboBox::from_id_salt(("macro", idx))
                    .selected_text(format!("Macro {id}"))
                    .show_ui(ui, |ui| {
                        for &m in macro_ids {
                            ui.selectable_value(id, m, format!("Macro {m}"));
                        }
                    });
            }
        }
        ButtonAction::KeyboardKey { key } => {
            ui.add(egui::TextEdit::singleline(key).desired_width(120.0));
        }
        ButtonAction::MouseButton { button } => {
            egui::ComboBox::from_id_salt(("mouse", idx))
                .selected_text(format!("{button:?}"))
                .show_ui(ui, |ui| {
                    for mb in [
                        MouseButton::Left,
                        MouseButton::Right,
                        MouseButton::Middle,
                        MouseButton::Back,
                        MouseButton::Forward,
                    ] {
                        ui.selectable_value(button, mb, format!("{mb:?}"));
                    }
                });
        }
        _ => {
            ui.label("");
        }
    }

    let turbo_allowed = matches!(
        mapping.action,
        ButtonAction::Default | ButtonAction::GamepadButton { .. }
    );
    ui.horizontal(|ui| {
        if !turbo_allowed {
            mapping.turbo = None;
            ui.label(RichText::new("—").color(theme::MUTED));
            return;
        }
        let mut on = mapping.turbo.as_ref().is_some_and(|t| t.enabled);
        if ui.checkbox(&mut on, "").changed() {
            mapping.turbo = on.then_some(TurboConfig {
                enabled: true,
                rate_hz: 10,
                mode: TurboMode::Hold,
            });
        }
        if let Some(t) = &mut mapping.turbo {
            ui.add(egui::DragValue::new(&mut t.rate_hz).range(1..=254).prefix("rate "));
            segmented(
                ui,
                &mut t.mode,
                &[(TurboMode::Hold, "while held"), (TurboMode::Toggle, "toggle")],
            );
        }
    });
}

// ---- Sticks ---------------------------------------------------------------------------------

/// Makes sliders in a label/slider/value grid fit the current column.
fn fit_sliders(ui: &mut Ui) {
    ui.spacing_mut().slider_width = (ui.available_width() - 250.0).clamp(90.0, 220.0);
}

fn stick_card(ui: &mut Ui, title: &str, id: &str, stick: &mut StickConfig, apex: bool) {
    card(ui, title, None, |ui| {
        fit_sliders(ui);
        egui::Grid::new(format!("{id}_grid"))
            .num_columns(2)
            .spacing([14.0, 10.0])
            .show(ui, |ui| {
                field_label(ui, "Inner deadzone");
                let max_inner = stick.outer_deadzone.saturating_sub(1).min(50);
                pct_slider(ui, &mut stick.inner_deadzone, 0..=max_inner);
                ui.end_row();
                field_label(ui, "Outer deadzone");
                let min_outer = (stick.inner_deadzone + 1).max(50);
                pct_slider(ui, &mut stick.outer_deadzone, min_outer..=100);
                ui.end_row();
                if !apex {
                    field_label(ui, "Shape");
                    segmented(
                        ui,
                        &mut stick.circularity,
                        &[(CircularityMode::Radial, "Round"), (CircularityMode::Square, "Square")],
                    );
                    ui.end_row();
                }
            });
        ui.add_space(6.0);
        field_label(ui, "Response curve");
        curve::editor(ui, &format!("{id}_curve"), &mut stick.curve);
    });
}

fn sticks(app: &mut App, ui: &mut Ui) {
    let apex = app.is_apex();
    let sticks = &mut app.profile.sticks;
    ui.columns(2, |cols| {
        let (a, b) = cols.split_at_mut(1);
        stick_card(&mut a[0], "Left stick", "ls", &mut sticks.left, apex);
        stick_card(&mut b[0], "Right stick", "rs", &mut sticks.right, apex);
    });
    if apex {
        ui.add_space(8.0);
        hint(ui, "The Apex 4 does not store stick shape (round/square) per profile.");
    }
}

// ---- Triggers -------------------------------------------------------------------------------

fn ff_kind(ff: &ForceFeedback) -> u8 {
    ff.wire_mode()
}

fn ff_default(kind: u8) -> ForceFeedback {
    // Defaults from the Apex 4 factory profiles.
    match kind {
        1 => ForceFeedback::Race {
            start: 0,
            resistance: 30,
        },
        2 => ForceFeedback::Sniper {
            start: 0,
            press_level: 1,
            vibration_level: 50,
            vibration_frequency: 15,
            match_start: 1,
        },
        3 => ForceFeedback::Recoil {
            start: 50,
            end: 30,
            resistance: 1,
            match_start: 1,
        },
        4 => ForceFeedback::Lock { start: 50 },
        5 => ForceFeedback::Vibration {
            stroke: 0,
            frequency: 15,
        },
        _ => ForceFeedback::Normal,
    }
}

fn ff_description(kind: u8) -> &'static str {
    match kind {
        1 => "Constant resistance from the start point",
        2 => "Resistance with a vibrating click point",
        3 => "Resistance section that kicks back",
        4 => "The trigger stops at the start point",
        5 => "The trigger vibrates continuously",
        _ => "No resistance",
    }
}

/// Approximates a stored effect as a live preview command.
fn ff_preview(ff: &ForceFeedback) -> LiveTriggerEffect {
    match *ff {
        ForceFeedback::Normal => LiveTriggerEffect::Off,
        ForceFeedback::Race { start, resistance } => LiveTriggerEffect::Race {
            stroke: start,
            resistance,
            match_stroke: false,
        },
        ForceFeedback::Sniper {
            start,
            press_level,
            vibration_level,
            vibration_frequency,
            match_start,
        } => LiveTriggerEffect::Sniper {
            stroke: start,
            pressure: press_level,
            strength: vibration_level,
            frequency: vibration_frequency,
            match_stroke: match_start != 0,
        },
        ForceFeedback::Recoil {
            start,
            end,
            resistance,
            match_start,
        } => LiveTriggerEffect::Recoil {
            stroke: start,
            recoil_stroke: end,
            strength: resistance,
            match_stroke: match_start != 0,
        },
        ForceFeedback::Lock { start } => LiveTriggerEffect::Lock {
            stroke: start,
            strength: 1,
            match_stroke: false,
        },
        ForceFeedback::Vibration { stroke, frequency } => LiveTriggerEffect::Vibration {
            stroke,
            pressure: 1,
            strength: 50,
            frequency,
            match_stroke: false,
        },
    }
}

fn byte_slider(ui: &mut Ui, label: &str, v: &mut u8) {
    field_label(ui, label);
    ui.add(egui::Slider::new(v, 0..=255));
    ui.end_row();
}

/// Returns `true` when "Preview" was clicked.
fn trigger_card(ui: &mut Ui, title: &str, id: &str, trig: &mut TriggerConfig, apex: bool, can_preview: bool) -> bool {
    let mut preview = false;
    card(ui, title, None, |ui| {
        fit_sliders(ui);
        egui::Grid::new(format!("{id}_grid"))
            .num_columns(2)
            .spacing([14.0, 10.0])
            .show(ui, |ui| {
                field_label(ui, "Inner deadzone");
                let max_inner = trig.outer_deadzone.saturating_sub(1).min(50);
                pct_slider(ui, &mut trig.inner_deadzone, 0..=max_inner);
                ui.end_row();
                field_label(ui, "Outer deadzone");
                let min_outer = (trig.inner_deadzone + 1).max(20);
                pct_slider(ui, &mut trig.outer_deadzone, min_outer..=100);
                ui.end_row();
            });
        if apex {
            ui.add_space(8.0);
            field_label(ui, "Force feedback");
            let mut kind = ff_kind(&trig.force_feedback);
            if segmented(
                ui,
                &mut kind,
                &[
                    (0, "Normal"),
                    (1, "Race"),
                    (2, "Sniper"),
                    (3, "Recoil"),
                    (4, "Lock"),
                    (5, "Vibration"),
                ],
            ) {
                trig.force_feedback = ff_default(kind);
            }
            hint(ui, ff_description(kind));
            egui::Grid::new(format!("{id}_ff"))
                .num_columns(2)
                .spacing([14.0, 8.0])
                .show(ui, |ui| match &mut trig.force_feedback {
                    ForceFeedback::Normal => {}
                    ForceFeedback::Race { start, resistance } => {
                        byte_slider(ui, "Start", start);
                        byte_slider(ui, "Resistance", resistance);
                    }
                    ForceFeedback::Sniper {
                        start,
                        press_level,
                        vibration_level,
                        vibration_frequency,
                        match_start,
                    } => {
                        byte_slider(ui, "Start", start);
                        byte_slider(ui, "Press force", press_level);
                        byte_slider(ui, "Vibration", vibration_level);
                        byte_slider(ui, "Frequency", vibration_frequency);
                        byte_slider(ui, "Match start", match_start);
                    }
                    ForceFeedback::Recoil {
                        start,
                        end,
                        resistance,
                        match_start,
                    } => {
                        byte_slider(ui, "Start", start);
                        byte_slider(ui, "End", end);
                        byte_slider(ui, "Resistance", resistance);
                        byte_slider(ui, "Match start", match_start);
                    }
                    ForceFeedback::Lock { start } => byte_slider(ui, "Start", start),
                    ForceFeedback::Vibration { stroke, frequency } => {
                        byte_slider(ui, "Stroke", stroke);
                        byte_slider(ui, "Frequency", frequency);
                    }
                });
            ui.horizontal(|ui| {
                preview = ui
                    .add_enabled(can_preview, egui::Button::new("▶ Feel it now"))
                    .on_hover_text("Apply this effect live on the controller (not saved)")
                    .clicked();
            });
        }
        ui.add_space(6.0);
        field_label(ui, "Response curve");
        curve::editor(ui, &format!("{id}_curve"), &mut trig.curve);
    });
    preview
}

fn triggers(app: &mut App, ui: &mut Ui, ctx: &egui::Context) {
    let apex = app.is_apex();
    let can_preview = apex && app.connected() && !app.busy() && !app.is_mock;
    let (mut left_preview, mut right_preview) = (false, false);
    {
        let triggers = &mut app.profile.triggers;
        ui.columns(2, |cols| {
            let (a, b) = cols.split_at_mut(1);
            left_preview = trigger_card(&mut a[0], "Left trigger (LT)", "lt", &mut triggers.left, apex, can_preview);
            right_preview = trigger_card(&mut b[0], "Right trigger (RT)", "rt", &mut triggers.right, apex, can_preview);
        });
    }
    if apex {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui
                .add_enabled(can_preview, egui::Button::new("■ Stop preview"))
                .on_hover_text("Restore the trigger settings stored in the active slot")
                .clicked()
            {
                app.start(Job::TriggerReset, "Restoring triggers", ctx);
            }
            hint(ui, "Previews are approximate and never saved. Values are the raw 0-255 levels the controller uses.");
        });
    }
    if left_preview {
        let effect = ff_preview(&app.profile.triggers.left.force_feedback);
        app.start(Job::TriggerEffect { sides: vec![TriggerSide::Left], effect }, "Previewing left trigger", ctx);
    } else if right_preview {
        let effect = ff_preview(&app.profile.triggers.right.force_feedback);
        app.start(Job::TriggerEffect { sides: vec![TriggerSide::Right], effect }, "Previewing right trigger", ctx);
    }
}

// ---- Macros ---------------------------------------------------------------------------------

fn macros(app: &mut App, ui: &mut Ui) {
    let defs = &mut app.profile.macros.definitions;
    let actions: usize = defs
        .iter()
        .map(|d| d.steps.iter().filter(|s| !matches!(s, MacroStep::WaitMs { .. })).count())
        .sum();
    ui.horizontal(|ui| {
        hint(ui, format!("{} of 5 macros · {actions} of {MAX_MACRO_ACTIONS} presses/releases used", defs.len()));
        if defs.len() < 5 && ui.button("＋ New macro").clicked() {
            let id = (1..=5u8).find(|id| !defs.iter().any(|m| m.id == *id)).unwrap_or(1);
            defs.push(MacroDefinition {
                id,
                name: format!("Macro {id}"),
                trigger_mode: MacroTriggerMode::Once,
                steps: vec![
                    MacroStep::Press { button: PhysicalButton::A },
                    MacroStep::WaitMs { ms: 50 },
                    MacroStep::Release { button: PhysicalButton::A },
                ],
            });
        }
    });
    hint(ui, "Assign a macro to a button on the Buttons tab.");
    ui.add_space(6.0);

    let mut remove_macro = None;
    for (m, def) in defs.iter_mut().enumerate() {
        card(ui, &format!("Macro {}", def.id), None, |ui| {
            egui::Grid::new(("macro_head", m)).num_columns(2).spacing([14.0, 10.0]).show(ui, |ui| {
                field_label(ui, "Name");
                ui.add(egui::TextEdit::singleline(&mut def.name).desired_width(220.0));
                ui.end_row();
                field_label(ui, "Runs");
                segmented(
                    ui,
                    &mut def.trigger_mode,
                    &[
                        (MacroTriggerMode::Once, "once per press"),
                        (MacroTriggerMode::HoldLoop, "repeatedly while held"),
                        (MacroTriggerMode::ToggleLoop, "on/off toggle"),
                    ],
                );
                ui.end_row();
            });
            ui.add_space(6.0);
            let mut remove_step = None;
            let mut swap = None;
            let n = def.steps.len();
            for (s, step) in def.steps.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{:>2}", s + 1)).color(theme::MUTED).monospace());
                    let mut kind = match step {
                        MacroStep::Press { .. } => 0,
                        MacroStep::Release { .. } => 1,
                        MacroStep::WaitMs { .. } => 2,
                    };
                    let prev = kind;
                    egui::ComboBox::from_id_salt(("step", m, s))
                        .width(90.0)
                        .selected_text(["Press", "Release", "Wait"][kind])
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut kind, 0, "Press");
                            ui.selectable_value(&mut kind, 1, "Release");
                            ui.selectable_value(&mut kind, 2, "Wait");
                        });
                    if kind != prev {
                        *step = match kind {
                            0 => MacroStep::Press { button: PhysicalButton::A },
                            1 => MacroStep::Release { button: PhysicalButton::A },
                            _ => MacroStep::WaitMs { ms: 50 },
                        };
                    }
                    match step {
                        MacroStep::Press { button } | MacroStep::Release { button } => {
                            button_combo(ui, ("step_btn", m, s), button);
                        }
                        MacroStep::WaitMs { ms } => {
                            ui.add(egui::DragValue::new(ms).range(10..=60_000).speed(10).suffix(" ms"));
                        }
                    }
                    if ui.add_enabled(s > 0, egui::Button::new("⬆")).clicked() {
                        swap = Some((s, s - 1));
                    }
                    if ui.add_enabled(s + 1 < n, egui::Button::new("⬇")).clicked() {
                        swap = Some((s, s + 1));
                    }
                    if ui.add_enabled(n > 1, egui::Button::new("🗑")).on_hover_text("Remove step").clicked() {
                        remove_step = Some(s);
                    }
                });
            }
            if let Some((a, b)) = swap {
                def.steps.swap(a, b);
            }
            if let Some(s) = remove_step {
                def.steps.remove(s);
            }
            ui.horizontal(|ui| {
                if ui.button("＋ Press").clicked() {
                    def.steps.push(MacroStep::Press { button: PhysicalButton::A });
                }
                if ui.button("＋ Release").clicked() {
                    def.steps.push(MacroStep::Release { button: PhysicalButton::A });
                }
                if ui.button("＋ Wait").clicked() {
                    def.steps.push(MacroStep::WaitMs { ms: 50 });
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(RichText::new("Delete macro").color(theme::ERR)).clicked() {
                        remove_macro = Some(m);
                    }
                });
            });
        });
        ui.add_space(10.0);
    }
    if let Some(m) = remove_macro {
        defs.remove(m);
    }
}

// ---- Gyro -----------------------------------------------------------------------------------

fn gyro(app: &mut App, ui: &mut Ui) {
    let apex = app.is_apex();
    let g = &mut app.profile.gyro;
    card(ui, "Motion controls", Some("Tilt the controller to move a stick"), |ui| {
        egui::Grid::new("gyro_grid").num_columns(2).spacing([14.0, 12.0]).show(ui, |ui| {
            field_label(ui, "Moves");
            segmented(
                ui,
                &mut g.output_mode,
                &[
                    (GyroOutputMode::Off, "Off"),
                    (GyroOutputMode::RightStick, "Right stick"),
                    (GyroOutputMode::LeftStick, "Left stick"),
                    (GyroOutputMode::Mouse, "Mouse (PC only)"),
                ],
            );
            ui.end_row();

            field_label(ui, "Active");
            let mut kind = match g.activation {
                GyroActivation::AlwaysOn => 0,
                GyroActivation::HoldButton { .. } => 1,
                GyroActivation::ToggleButton { .. } => 2,
            };
            ui.horizontal(|ui| {
                if segmented(ui, &mut kind, &[(0, "Always"), (1, "While holding"), (2, "Toggle with")]) {
                    let button = match g.activation {
                        GyroActivation::HoldButton { button } | GyroActivation::ToggleButton { button } => button,
                        GyroActivation::AlwaysOn => PhysicalButton::Lt,
                    };
                    g.activation = match kind {
                        0 => GyroActivation::AlwaysOn,
                        1 => GyroActivation::HoldButton { button },
                        _ => GyroActivation::ToggleButton { button },
                    };
                }
                if let GyroActivation::HoldButton { button } | GyroActivation::ToggleButton { button } =
                    &mut g.activation
                {
                    button_combo(ui, "gyro_button", button);
                }
            });
            ui.end_row();

            field_label(ui, "Style");
            segmented(ui, &mut g.racing_mode, &[(false, "Aiming (FPS)"), (true, "Steering (racing)")]);
            ui.end_row();
            field_label(ui, "Sensitivity X");
            ui.add(egui::Slider::new(&mut g.sensitivity_x, 1..=200));
            ui.end_row();
            field_label(ui, "Sensitivity Y");
            ui.add(egui::Slider::new(&mut g.sensitivity_y, 1..=200));
            ui.end_row();
            field_label(ui, "Deadzone");
            ui.add(egui::Slider::new(&mut g.deadzone, 0..=50));
            ui.end_row();
        });
        if !apex {
            ui.add_space(6.0);
            field_label(ui, "Response curve");
            curve::editor(ui, "gyro_curve", &mut g.curve);
        }
    });
}

// ---- Lighting & rumble ------------------------------------------------------------------------

fn lighting(app: &mut App, ui: &mut Ui) {
    let apex = app.is_apex();
    let l = &mut app.profile.lighting;
    card(ui, "Lighting", None, |ui| {
        egui::Grid::new("light_grid").num_columns(2).spacing([14.0, 12.0]).show(ui, |ui| {
            field_label(ui, "Effect");
            segmented(
                ui,
                &mut l.mode,
                &[
                    (LedMode::Off, "Off"),
                    (LedMode::Static, "Static"),
                    (LedMode::Breathing, "Breathing"),
                    (LedMode::Rainbow, "Rainbow"),
                    (LedMode::Reactive, "Reactive"),
                ],
            );
            ui.end_row();
            if matches!(l.mode, LedMode::Static | LedMode::Breathing | LedMode::Reactive) {
                field_label(ui, "Colour");
                let mut rgb = [l.color.r, l.color.g, l.color.b];
                ui.horizontal(|ui| {
                    if ui.color_edit_button_srgb(&mut rgb).changed() {
                        l.color.r = rgb[0];
                        l.color.g = rgb[1];
                        l.color.b = rgb[2];
                    }
                    ui.label(RichText::new(format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2])).monospace());
                });
                ui.end_row();
            }
            if l.mode != LedMode::Off {
                field_label(ui, "Brightness");
                pct_slider(ui, &mut l.brightness, 0..=100);
                ui.end_row();
            }
            if matches!(l.mode, LedMode::Breathing | LedMode::Rainbow) {
                field_label(ui, "Speed");
                pct_slider(ui, &mut l.speed, 0..=100);
                ui.end_row();
            }
        });
    });
    ui.add_space(12.0);
    let r = &mut app.profile.rumble;
    card(ui, "Rumble", Some("Vibration strength of the grip motors"), |ui| {
        egui::Grid::new("rumble_grid").num_columns(2).spacing([14.0, 12.0]).show(ui, |ui| {
            field_label(ui, "Left grip");
            pct_slider(ui, &mut r.grip_left, 0..=100);
            ui.end_row();
            field_label(ui, "Right grip");
            pct_slider(ui, &mut r.grip_right, 0..=100);
            ui.end_row();
            if !apex {
                field_label(ui, "Left trigger");
                pct_slider(ui, &mut r.trigger_left, 0..=100);
                ui.end_row();
                field_label(ui, "Right trigger");
                pct_slider(ui, &mut r.trigger_right, 0..=100);
                ui.end_row();
            }
        });
        if apex {
            hint(ui, "Trigger effects on the Apex 4 are set on the Triggers tab (force feedback).");
        }
    });
}

// ---- Screen ---------------------------------------------------------------------------------

fn screen(app: &mut App, ui: &mut Ui, ctx: &egui::Context) {
    if app.connected() && !app.is_apex() && !app.is_mock {
        card(ui, "No screen", None, |ui| hint(ui, "Only the Apex 4 has a screen."));
        return;
    }
    let mut reload = false;
    let mut browse = false;
    card(
        ui,
        "Picture",
        Some("PNG, JPEG or animated GIF (up to 35 frames), or a raw .bin like Flydigi's factory animation"),
        |ui| {
            ui.horizontal(|ui| {
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut app.screen.path)
                        .hint_text("Drop an image here or browse…")
                        .desired_width(ui.available_width() - 190.0),
                );
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    reload = true;
                }
                browse = ui
                    .add_enabled(picker::available() && app.picker.is_none(), egui::Button::new("Browse…"))
                    .clicked();
                reload |= ui.button("Load").clicked();
            });
            ui.add_space(6.0);
            let raw_bin = app.screen.path.to_ascii_lowercase().ends_with(".bin");
            egui::Grid::new("screen_opts").num_columns(2).spacing([14.0, 10.0]).show(ui, |ui| {
                if !raw_bin {
                    field_label(ui, "Fit");
                    reload |= segmented(
                        ui,
                        &mut app.screen.fit,
                        &[(Fit::Cover, "Fill (crop)"), (Fit::Contain, "Fit (bars)"), (Fit::Stretch, "Stretch")],
                    );
                    ui.end_row();
                }
                let animated = app.screen.prepared.as_ref().is_some_and(|p| p.frames.len() > 1);
                if animated {
                    field_label(ui, "Frame time");
                    ui.horizontal(|ui| {
                        let mut ms = app.screen.interval_override
                            .or(app.screen.prepared.as_ref().map(|p| p.interval_ms))
                            .unwrap_or(100);
                        if ui.add(egui::DragValue::new(&mut ms).range(100..=2500).speed(10).suffix(" ms")).changed() {
                            app.screen.interval_override = Some(ms - ms % 100);
                            reload = true;
                        }
                        hint(ui, "100 ms steps");
                    });
                    ui.end_row();
                }
            });
        },
    );
    if browse {
        let start = app.screen.path.clone();
        app.pick(picker::Purpose::OpenImage, &start, ctx);
    }
    if reload {
        app.load_screen_image(ctx);
    }
    ui.add_space(12.0);

    if let Some(err) = &app.screen.error {
        ui.label(RichText::new(err).color(theme::ERR));
    }
    let Some(prepared) = &app.screen.prepared else {
        return;
    };
    let frames = prepared.frames.clone();
    // What gets sent (raw .bin files keep their own 0 = default speed); preview uses >= 100 ms.
    let upload_interval = prepared.interval_ms;
    let interval = prepared.interval_ms.max(100);
    let notes = prepared.notes.clone();

    let mut upload = false;
    card(ui, "Preview", Some("Exactly what the controller will show (160 × 80)"), |ui| {
        if !app.screen.textures.is_empty() {
            let n = app.screen.textures.len();
            let idx = if n > 1 {
                (app.screen.started.elapsed().as_millis() as u64 / u64::from(interval)) as usize % n
            } else {
                0
            };
            if n > 1 {
                ctx.request_repaint_after(std::time::Duration::from_millis(u64::from(interval) / 2));
            }
            egui::Frame::none()
                .fill(egui::Color32::BLACK)
                .rounding(12.0)
                .inner_margin(10.0)
                .stroke(egui::Stroke::new(2.0_f32, theme::CARD_STROKE))
                .show(ui, |ui| {
                    ui.add(
                        egui::Image::new(&app.screen.textures[idx])
                            .fit_to_exact_size(egui::vec2(480.0, 240.0))
                            .rounding(4.0),
                    );
                });
            hint(ui, if n > 1 {
                format!("Frame {} of {n} · {interval} ms per frame", idx + 1)
            } else {
                "Still image".to_string()
            });
        }
        for note in &notes {
            ui.label(RichText::new(format!("ℹ {note}")).color(theme::WARN).size(12.5));
        }
        ui.add_space(8.0);
        let wired = app.connected() && !app.is_wireless();
        let ready = wired && !app.busy();
        ui.horizontal(|ui| {
            upload = theme::primary_button(ui, "⬆ Upload to controller", ready).clicked();
            let eta = (frames.len() as f32 * 4.5).ceil();
            if !app.connected() {
                hint(ui, "Connect the controller with the USB cable to upload.");
            } else if app.is_wireless() {
                hint(ui, "Screen uploads need the USB cable (like in Flydigi's app).");
            } else {
                hint(ui, format!("Writes to the controller's memory, about {eta:.0} s. Keep the cable connected."));
            }
        });
        hint(ui, "The picture shows on the controller's screen when it's used wirelessly.");
    });
    if upload {
        app.start(Job::UploadScreen { frames, interval_ms: upload_interval }, "Uploading picture", ctx);
    }
    if frames_len_note(&app.screen.prepared) {
        hint(ui, format!("Animations are limited to {MAX_FRAMES} frames."));
    }
}

fn frames_len_note(p: &Option<vader4_core::protocol::screen_image::Prepared>) -> bool {
    p.as_ref().is_some_and(|p| p.frames.len() == MAX_FRAMES)
}
