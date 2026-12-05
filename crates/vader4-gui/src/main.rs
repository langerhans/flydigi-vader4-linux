use std::fs;
use std::path::PathBuf;

use eframe::egui;
use vader4_core::model::{
    ButtonAction, ButtonMapping, CurvePoint, GyroActivation, GyroOutputMode, LedMode,
    MacroDefinition, MacroStep, MacroTriggerMode, MouseButton, PhysicalButton, Profile, Slot,
    ForceFeedback, TriggerConfig, TurboConfig, TurboMode,
};
use vader4_core::profile::{load_from_path, save_to_path};
use vader4_core::protocol::codec::{ProfileCodec, Vader4Codec};
use vader4_core::protocol::{APEX4_SLEEP_OPTIONS_MIN, Apex4Settings, GlobalSettings, RawFlashBlob};
use vader4_core::transport::usb::WiredUsbTransport;
use vader4_core::transport::{ControllerTransport, MockTransport};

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
    PhysicalButton::DpadUp,
    PhysicalButton::DpadDown,
    PhysicalButton::DpadLeft,
    PhysicalButton::DpadRight,
    PhysicalButton::C,
    PhysicalButton::Z,
    PhysicalButton::M1,
    PhysicalButton::M2,
    PhysicalButton::M3,
    PhysicalButton::M4,
    PhysicalButton::Menu,
];

const ALL_MOUSE_BUTTONS: [MouseButton; 5] = [
    MouseButton::Left,
    MouseButton::Right,
    MouseButton::Middle,
    MouseButton::Back,
    MouseButton::Forward,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Overview,
    Buttons,
    Sticks,
    Triggers,
    Macros,
    Gyro,
    Lighting,
}

impl Tab {
    const ALL: [Self; 7] = [
        Self::Overview,
        Self::Buttons,
        Self::Sticks,
        Self::Triggers,
        Self::Macros,
        Self::Gyro,
        Self::Lighting,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Overview => "Overview & Slots",
            Self::Buttons => "Buttons",
            Self::Sticks => "Sticks",
            Self::Triggers => "Triggers",
            Self::Macros => "Macros",
            Self::Gyro => "Gyro",
            Self::Lighting => "Lighting & Rumble",
        }
    }
}

struct Vader4App {
    tab: Tab,
    profile: Profile,
    profile_path: String,
    backup_dir: String,
    target_slot: Slot,
    status: String,
    connection_label: String,
    transport: Option<Box<dyn ControllerTransport>>,
    is_mock: bool,
    global_settings: Option<GlobalSettings>,
    apex_settings: Option<Apex4Settings>,
    cached_base: Option<RawFlashBlob>,
    /// Opt-in for profile writes through the 2.4 GHz dongle.
    allow_wireless_writes: bool,
}

impl Default for Vader4App {
    fn default() -> Self {
        let mut app = Self {
            tab: Tab::Overview,
            profile: Profile::default(),
            profile_path: "examples/default-profile.toml".to_string(),
            backup_dir: "backups".to_string(),
            target_slot: Slot::Slot1,
            status: "Ready (V3.1 codec active)".to_string(),
            connection_label: "Disconnected".to_string(),
            transport: None,
            is_mock: false,
            global_settings: None,
            apex_settings: None,
            allow_wireless_writes: false,
            cached_base: None,
        };
        app.connect_usb_or_mock();
        app
    }
}

impl Vader4App {
    fn attach_usb_device(&mut self, mut dev: WiredUsbTransport) {
        let info = dev.device_info();
        self.global_settings = dev.read_global_settings().ok().flatten();
        self.apex_settings = dev.read_apex4_settings().ok().flatten();
        self.connection_label = match &info {
            Ok(i) => {
                self.target_slot = i.active_slot;
                format!("Connected: {} ({}, FW {})", i.model, i.mode, i.firmware_version)
            }
            Err(_) => "Connected: Vader 4 Pro".to_string(),
        };
        self.transport = Some(Box::new(dev));
        self.is_mock = false;
        self.cached_base = None;
        self.status = "Connected to controller over wired USB".to_string();
        eprintln!("[vader4-gui] {}", self.connection_label);
        self.read_slot_from_controller();
        eprintln!("[vader4-gui] {}", self.status);
    }

    fn connect_usb(&mut self) {
        self.transport = None;
        self.cached_base = None;
        match WiredUsbTransport::open() {
            Ok(dev) => self.attach_usb_device(dev),
            Err(err) => {
                self.connection_label = "Disconnected".to_string();
                self.status = format!("USB connect failed: {err}");
                eprintln!("[vader4-gui] {}", self.status);
            }
        }
    }

    fn use_mock(&mut self) {
        let mut mock = MockTransport::default();
        if let Ok(default_blob) = Vader4Codec.encode_profile(&Profile::default()) {
            for n in 1..=4u8 {
                if let Ok(slot) = Slot::try_from(n) {
                    let _ = mock.write_raw_slot(slot, &default_blob);
                }
            }
        }
        self.global_settings = mock.read_global_settings().ok().flatten();
        self.apex_settings = None;
        self.connection_label = "Mock Controller (In-Memory Simulation)".to_string();
        self.transport = Some(Box::new(mock));
        self.is_mock = true;
        self.cached_base = None;
        self.status = "Switched to in-memory Mock Controller".to_string();
    }

    fn connect_usb_or_mock(&mut self) {
        match WiredUsbTransport::open() {
            Ok(dev) => self.attach_usb_device(dev),
            Err(err) => {
                self.use_mock();
                self.status = format!("No wired Vader 4 Pro detected ({err}); using Mock mode");
                eprintln!("[vader4-gui] {}", self.status);
            }
        }
    }

    fn read_slot_from_controller(&mut self) {
        let Some(transport) = self.transport.as_mut() else {
            self.status = "No controller connected".into();
            return;
        };
        match transport.read_raw_slot(self.target_slot) {
            Ok(blob) => match Vader4Codec.decode_profile(&blob) {
                Ok(decoded) => {
                    self.cached_base = Some(blob);
                    self.profile = decoded;
                    if let Ok(Some(gs)) = transport.read_global_settings() {
                        self.global_settings = Some(gs);
                    }
                    self.status = format!("Read {} from controller", self.target_slot);
                }
                Err(e) => self.status = format!("Decode error on {}: {e}", self.target_slot),
            },
            Err(e) => self.status = format!("Read failed on {}: {e}", self.target_slot),
        }
    }

    fn apply_profile_to_controller(&mut self) {
        if let Err(e) = self.profile.validate() {
            self.status = format!("Validation failed: {e}");
            eprintln!("[vader4-gui] {}", self.status);
            return;
        }
        let Some(transport) = self.transport.as_mut() else {
            self.status = "No controller connected".into();
            eprintln!("[vader4-gui] {}", self.status);
            return;
        };

        let existing = match transport.read_raw_slot(self.target_slot) {
            Ok(blob) => {
                let dir = PathBuf::from(&self.backup_dir);
                if let Err(e) = fs::create_dir_all(&dir) {
                    self.status = format!("Backup dir error: {e}");
                    eprintln!("[vader4-gui] {}", self.status);
                    return;
                }
                let backup_file = dir.join(format!("slot-{}.bin", self.target_slot.as_u8()));
                if let Err(e) = fs::write(&backup_file, blob.to_archive_bytes()) {
                    self.status = format!("Backup write error: {e}");
                    eprintln!("[vader4-gui] {}", self.status);
                    return;
                }
                Some(blob)
            }
            Err(_) => self.cached_base.clone(),
        };

        let encoded = match Vader4Codec.encode_profile_onto(&self.profile, existing.as_ref()) {
            Ok(b) => b,
            Err(e) => {
                self.status = format!("Encode failed: {e}");
                eprintln!("[vader4-gui] {}", self.status);
                return;
            }
        };

        transport.allow_wireless_writes(self.allow_wireless_writes);
        if let Err(e) = transport.write_raw_slot(self.target_slot, &encoded) {
            self.status = format!("Write failed: {e}");
            eprintln!("[vader4-gui] {}", self.status);
            return;
        }
        if let Err(e) = transport.save_flash() {
            self.status = format!("Flash save commit failed: {e}");
            eprintln!("[vader4-gui] {}", self.status);
            return;
        }
        self.cached_base = Some(encoded);
        self.status = format!(
            "Applied '{}' and committed flash for {} (backup saved)",
            self.profile.name, self.target_slot
        );
        eprintln!("[vader4-gui] {}", self.status);
    }

    fn backup_all_slots(&mut self) {
        let Some(transport) = self.transport.as_mut() else {
            self.status = "No controller connected".into();
            return;
        };
        let dir = PathBuf::from(&self.backup_dir);
        if let Err(e) = fs::create_dir_all(&dir) {
            self.status = format!("Backup dir error: {e}");
            return;
        }
        for n in 1..=4u8 {
            if let Ok(slot) = Slot::try_from(n) {
                match transport.read_raw_slot(slot) {
                    Ok(blob) => {
                        let out = dir.join(format!("slot-{n}.bin"));
                        if let Err(e) = fs::write(&out, blob.to_archive_bytes()) {
                            self.status = format!("Failed writing {}: {e}", out.display());
                            return;
                        }
                    }
                    Err(e) => {
                        self.status = format!("Backup failed on {slot}: {e}");
                        return;
                    }
                }
            }
        }
        self.status = format!("Backed up all 4 slots to {}/", self.backup_dir);
    }

    fn switch_active_slot(&mut self, slot: Slot) {
        let Some(transport) = self.transport.as_mut() else {
            self.status = "No controller connected".into();
            return;
        };
        match transport.set_active_slot(slot) {
            Ok(()) => {
                self.target_slot = slot;
                self.profile.basic.active_slot = slot;
                self.status = format!("Controller switched to {slot}");
            }
            Err(e) => self.status = format!("Switch slot failed: {e}"),
        }
    }
}

impl eframe::App for Vader4App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        egui::TopBottomPanel::top("controller_bar").show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui.button("Reconnect USB").clicked() {
                    self.connect_usb();
                }
                if ui.button("Use Mock").clicked() {
                    self.use_mock();
                }
                ui.separator();
                ui.label("Slot:");
                for n in 1..=4u8 {
                    if let Ok(slot) = Slot::try_from(n) {
                        ui.selectable_value(&mut self.target_slot, slot, format!("{n}"));
                    }
                }
                if ui.button("Read Slot").clicked() {
                    self.read_slot_from_controller();
                }
                if ui.button("Apply to Slot").clicked() {
                    self.apply_profile_to_controller();
                }
                if self.connection_label.contains("dongle") {
                    ui.checkbox(
                        &mut self.allow_wireless_writes,
                        "Allow profile writes over the dongle",
                    )
                    .on_hover_text(
                        "Experimental: the receiver occasionally resets after a save. \
                         Each write is read back and verified; the USB cable is safer.",
                    );
                }
                if ui.button("Switch Active").clicked() {
                    self.switch_active_slot(self.target_slot);
                }
                if ui.button("Backup All 4").clicked() {
                    self.backup_all_slots();
                }
            });

            let warnings = Vader4Codec::host_emulation_warnings(&self.profile);
            if !warnings.is_empty() {
                ui.separator();
                egui::Frame::none()
                    .fill(egui::Color32::from_rgb(72, 50, 12))
                    .inner_margin(6.0)
                    .show(ui, |ui| {
                        for warn in &warnings {
                            ui.colored_label(
                                egui::Color32::from_rgb(255, 210, 110),
                                format!("Host-only notice: {warn}"),
                            );
                        }
                    });
            }
        });

        egui::TopBottomPanel::bottom("status_bar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(&self.connection_label);
                ui.separator();
                ui.label(&self.status);
            });
        });

        egui::SidePanel::left("nav_panel")
            .resizable(false)
            .default_width(205.0)
            .show(ctx, |ui| {
                ui.heading("vader4ctl");
                ui.separator();
                for tab in Tab::ALL {
                    ui.selectable_value(&mut self.tab, tab, tab.label());
                }
                ui.separator();
                ui.label("Profile file:");
                ui.text_edit_singleline(&mut self.profile_path);
                ui.horizontal(|ui| {
                    if ui.button("Load").clicked() {
                        match load_from_path(&PathBuf::from(&self.profile_path)) {
                            Ok(p) => {
                                self.profile = p;
                                self.status = format!("Loaded {}", self.profile_path);
                            }
                            Err(e) => self.status = format!("Load error: {e}"),
                        }
                    }
                    if ui.button("Save").clicked() {
                        match save_to_path(&self.profile, &PathBuf::from(&self.profile_path)) {
                            Ok(()) => self.status = format!("Saved {}", self.profile_path),
                            Err(e) => self.status = format!("Save error: {e}"),
                        }
                    }
                });
                ui.separator();
                ui.label("Pre-write backup dir:");
                ui.text_edit_singleline(&mut self.backup_dir);
            });

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading(self.tab.label());
            ui.separator();
            egui::ScrollArea::vertical().show(ui, |ui| match self.tab {
                Tab::Overview => self.render_overview(ui),
                Tab::Buttons => self.render_buttons(ui),
                Tab::Sticks => self.render_sticks(ui),
                Tab::Triggers => self.render_triggers(ui),
                Tab::Macros => self.render_macros(ui),
                Tab::Gyro => self.render_gyro(ui),
                Tab::Lighting => self.render_lighting(ui),
            });
        });
    }
}

impl Vader4App {
    fn render_overview(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Profile Name:");
            ui.text_edit_singleline(&mut self.profile.name);
            let char_count = self.profile.name.encode_utf16().count();
            if char_count > 8 {
                ui.colored_label(
                    egui::Color32::from_rgb(255, 200, 100),
                    format!("({char_count}/8 flash chars; truncated on controller)"),
                );
            }
        });
        ui.horizontal(|ui| {
            ui.label("Profile Active Slot Hint:");
            for n in 1..=4u8 {
                if let Ok(slot) = Slot::try_from(n) {
                    ui.selectable_value(
                        &mut self.profile.basic.active_slot,
                        slot,
                        format!("Slot {n}"),
                    );
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label("Polling Rate:");
            for hz in [125u16, 250, 500, 1000] {
                ui.selectable_value(
                    &mut self.profile.basic.polling_rate_hz,
                    hz,
                    format!("{hz} Hz"),
                );
            }
        });
        ui.add(
            egui::Slider::new(&mut self.profile.basic.sleep_timeout_min, 0..=120)
                .text("Sleep timeout (min)"),
        );

        ui.separator();
        if self.apex_settings.is_some() {
            self.render_apex4_settings(ui);
            return;
        }
        ui.heading("Controller Global Settings (`FuncSetConfig`)");
        if let Some(gs) = &mut self.global_settings {
            ui.horizontal(|ui| {
                ui.label("Hardware Polling Rate:");
                for hz in [125u16, 250, 500, 1000] {
                    ui.selectable_value(&mut gs.polling_rate_hz, hz, format!("{hz} Hz"));
                }
            });
            ui.horizontal(|ui| {
                ui.label("Stick Resolution:");
                for bits in 8..=12u8 {
                    ui.selectable_value(&mut gs.stick_resolution_bits, bits, format!("{bits}-bit"));
                }
            });
            ui.add(
                egui::Slider::new(&mut gs.sleep_timeout_min, 0..=120)
                    .text("Hardware Sleep Timeout (min)"),
            );
            ui.checkbox(&mut gs.trigger_anti_jitter, "Trigger Anti-Jitter");
            ui.checkbox(&mut gs.stick_auto_correct, "Stick Auto-Correct");
            ui.checkbox(&mut gs.stick_rebounce_algorithm, "Stick Rebounce Filter");

            let mut read_clicked = false;
            let mut write_clicked = false;
            ui.horizontal(|ui| {
                read_clicked = ui.button("Refresh Global Settings").clicked();
                write_clicked = ui.button("Write Global Settings").clicked();
            });
            if read_clicked {
                if let Some(t) = self.transport.as_mut() {
                    match t.read_global_settings() {
                        Ok(Some(fresh)) => {
                            self.global_settings = Some(fresh);
                            self.status = "Refreshed controller global settings".into();
                        }
                        Ok(None) => self.status = "Controller returned no global settings".into(),
                        Err(e) => self.status = format!("Global read failed: {e}"),
                    }
                }
            }
            if write_clicked {
                let copy = self.global_settings.clone();
                if let (Some(t), Some(cfg)) = (self.transport.as_mut(), copy) {
                    match t.write_global_settings(&cfg) {
                        Ok(()) => self.status = "Wrote global controller settings".into(),
                        Err(e) => self.status = format!("Global write failed: {e}"),
                    }
                }
            }
        } else {
            ui.label("Global settings unavailable (reconnect controller to query `0x50`).");
        }
    }

    /// Apex 4 controller-wide settings (sleep, quick-switch, screen status bar).
    fn render_apex4_settings(&mut self, ui: &mut egui::Ui) {
        ui.heading("Apex 4 Controller Settings");
        let Some(settings) = self.apex_settings.as_mut() else {
            return;
        };
        ui.horizontal_wrapped(|ui| {
            ui.label("Sleep after:");
            for min in APEX4_SLEEP_OPTIONS_MIN {
                let label = match min {
                    0 => "Never".to_string(),
                    60 => "1 h".to_string(),
                    180 => "3 h".to_string(),
                    m => format!("{m} min"),
                };
                ui.selectable_value(&mut settings.sleep_timeout_min, min, label);
            }
        });
        ui.checkbox(
            &mut settings.quick_switch_config,
            "Quick-switch profiles with a button combo",
        );
        match settings.status_bar_always_on.as_mut() {
            Some(on) => {
                ui.checkbox(on, "Screen status bar always on");
            }
            None => {
                ui.label("Screen status bar: only available over the USB cable");
            }
        }

        let mut read_clicked = false;
        let mut write_clicked = false;
        ui.horizontal(|ui| {
            read_clicked = ui.button("Refresh Settings").clicked();
            write_clicked = ui.button("Write Settings").clicked();
        });
        if read_clicked {
            if let Some(t) = self.transport.as_mut() {
                match t.read_apex4_settings() {
                    Ok(Some(fresh)) => {
                        self.apex_settings = Some(fresh);
                        self.status = "Refreshed Apex 4 settings".into();
                    }
                    Ok(None) => self.status = "Controller returned no Apex 4 settings".into(),
                    Err(e) => self.status = format!("Settings read failed: {e}"),
                }
            }
        }
        if write_clicked {
            let wanted = self.apex_settings;
            if let (Some(t), Some(cfg)) = (self.transport.as_mut(), wanted) {
                match t.write_apex4_settings(&cfg) {
                    Ok(()) => self.status = "Wrote Apex 4 settings (verified by read-back)".into(),
                    Err(e) => self.status = format!("Settings write failed: {e}"),
                }
            }
        }
    }

    fn render_buttons(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(format!(
                "Configured mappings: {}",
                self.profile.buttons.mappings.len()
            ));
            if ui.button("+ Add Mapping").clicked() {
                let next_btn = ALL_BUTTONS
                    .iter()
                    .copied()
                    .find(|b| !self.profile.buttons.mappings.iter().any(|m| m.physical == *b));
                if let Some(physical) = next_btn {
                    self.profile.buttons.mappings.push(ButtonMapping {
                        physical,
                        action: ButtonAction::GamepadButton {
                            button: PhysicalButton::A,
                        },
                        turbo: None,
                    });
                } else {
                    self.status = "All physical buttons already mapped".into();
                }
            }
        });
        ui.separator();

        let macro_ids: Vec<u8> = self
            .profile
            .macros
            .definitions
            .iter()
            .map(|m| m.id)
            .collect();
        let mut remove_idx: Option<usize> = None;

        for (idx, mapping) in self.profile.buttons.mappings.iter_mut().enumerate() {
            ui.group(|ui| {
                ui.horizontal_wrapped(|ui| {
                    button_combo(ui, format!("phys_{idx}"), "Physical", &mut mapping.physical);

                    let mut kind_idx = match &mapping.action {
                        ButtonAction::Default => 0,
                        ButtonAction::Disabled => 1,
                        ButtonAction::GamepadButton { .. } => 2,
                        ButtonAction::Macro { .. } => 3,
                        ButtonAction::KeyboardKey { .. } => 4,
                        ButtonAction::MouseButton { .. } => 5,
                        ButtonAction::Combo { .. } => 6,
                    };
                    let labels = [
                        "Default",
                        "Disabled",
                        "Gamepad Button",
                        "Onboard Macro",
                        "Keyboard (Host)",
                        "Mouse (Host)",
                        "Combo",
                    ];
                    let prev_kind = kind_idx;
                    egui::ComboBox::from_id_salt(format!("act_kind_{idx}"))
                        .selected_text(labels[kind_idx])
                        .show_ui(ui, |ui| {
                            for (k, lbl) in labels[..6].iter().enumerate() {
                                ui.selectable_value(&mut kind_idx, k, *lbl);
                            }
                        });

                    if kind_idx != prev_kind {
                        mapping.action = match kind_idx {
                            0 => ButtonAction::Default,
                            1 => ButtonAction::Disabled,
                            2 => ButtonAction::GamepadButton {
                                button: PhysicalButton::A,
                            },
                            3 => ButtonAction::Macro {
                                id: macro_ids.first().copied().unwrap_or(1),
                            },
                            4 => ButtonAction::KeyboardKey {
                                key: "F12".into(),
                            },
                            _ => ButtonAction::MouseButton {
                                button: MouseButton::Left,
                            },
                        };
                    }

                    match &mut mapping.action {
                        ButtonAction::GamepadButton { button } => {
                            button_combo(ui, format!("target_{idx}"), "Target", button);
                        }
                        ButtonAction::Macro { id } => {
                            if macro_ids.is_empty() {
                                ui.colored_label(
                                    egui::Color32::LIGHT_RED,
                                    "Define a macro in Macros tab",
                                );
                            } else {
                                egui::ComboBox::from_id_salt(format!("macro_id_{idx}"))
                                    .selected_text(format!("Macro #{id}"))
                                    .show_ui(ui, |ui| {
                                        for &mid in &macro_ids {
                                            ui.selectable_value(id, mid, format!("Macro #{mid}"));
                                        }
                                    });
                            }
                        }
                        ButtonAction::KeyboardKey { key } => {
                            ui.label("Key:");
                            ui.text_edit_singleline(key);
                        }
                        ButtonAction::MouseButton { button } => {
                            egui::ComboBox::from_id_salt(format!("mouse_btn_{idx}"))
                                .selected_text(format!("{button:?}"))
                                .show_ui(ui, |ui| {
                                    for mb in ALL_MOUSE_BUTTONS {
                                        ui.selectable_value(button, mb, format!("{mb:?}"));
                                    }
                                });
                        }
                        _ => {}
                    }

                    let mut turbo_on = mapping.turbo.as_ref().is_some_and(|t| t.enabled);
                    let prev_turbo = turbo_on;
                    ui.checkbox(&mut turbo_on, "Turbo");
                    if turbo_on != prev_turbo {
                        mapping.turbo = if turbo_on {
                            Some(TurboConfig {
                                enabled: true,
                                rate_hz: 10,
                                mode: TurboMode::Hold,
                            })
                        } else {
                            None
                        };
                    }
                    if let Some(turbo) = &mut mapping.turbo {
                        if turbo.enabled {
                            ui.add(egui::Slider::new(&mut turbo.rate_hz, 1..=254).text("Rate"));
                            ui.selectable_value(&mut turbo.mode, TurboMode::Hold, "Hold");
                            ui.selectable_value(&mut turbo.mode, TurboMode::Toggle, "Toggle");
                        }
                    }

                    if ui.button("Remove").clicked() {
                        remove_idx = Some(idx);
                    }
                });
            });
        }

        if let Some(idx) = remove_idx {
            self.profile.buttons.mappings.remove(idx);
        }
    }

    fn render_sticks(&mut self, ui: &mut egui::Ui) {
        ui.columns(2, |cols| {
            let (left_col, right_col) = cols.split_at_mut(1);
            for (col, title, stick) in [
                (&mut left_col[0], "Left Stick", &mut self.profile.sticks.left),
                (&mut right_col[0], "Right Stick", &mut self.profile.sticks.right),
            ] {
                col.heading(title);
                let max_inner = stick.outer_deadzone.saturating_sub(1);
                col.add(
                    egui::Slider::new(&mut stick.inner_deadzone, 0..=max_inner.min(50))
                        .text("Inner Deadzone %"),
                );
                let min_outer = (stick.inner_deadzone + 1).max(50);
                col.add(
                    egui::Slider::new(&mut stick.outer_deadzone, min_outer..=100)
                        .text("Outer Deadzone %"),
                );
                col.add(
                    egui::Slider::new(&mut stick.anti_deadzone, 0..=50).text("Anti-Deadzone %"),
                );
                col.horizontal(|ui| {
                    ui.label("Circularity:");
                    ui.selectable_value(
                        &mut stick.circularity,
                        vader4_core::model::CircularityMode::Radial,
                        "Radial",
                    );
                    ui.selectable_value(
                        &mut stick.circularity,
                        vader4_core::model::CircularityMode::Square,
                        "Square",
                    );
                });
                edit_curve_controls(col, &mut stick.curve);
                draw_curve_preview(col, &stick.curve);
            }
        });
    }

    fn render_triggers(&mut self, ui: &mut egui::Ui) {
        ui.columns(2, |cols| {
            let (left_col, right_col) = cols.split_at_mut(1);
            for (col, title, trig) in [
                (&mut left_col[0], "Left Trigger (LT)", &mut self.profile.triggers.left),
                (&mut right_col[0], "Right Trigger (RT)", &mut self.profile.triggers.right),
            ] {
                col.heading(title);
                render_single_trigger(col, trig);
            }
        });
    }

    fn render_macros(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(format!(
                "Defined onboard macros: {} / 5",
                self.profile.macros.definitions.len()
            ));
            if self.profile.macros.definitions.len() < 5 && ui.button("+ Add Macro").clicked() {
                let next_id = (1..=5u8)
                    .find(|id| !self.profile.macros.definitions.iter().any(|m| m.id == *id))
                    .unwrap_or(1);
                self.profile.macros.definitions.push(MacroDefinition {
                    id: next_id,
                    name: format!("Macro {next_id}"),
                    trigger_mode: MacroTriggerMode::Once,
                    steps: vec![
                        MacroStep::Press {
                            button: PhysicalButton::A,
                        },
                        MacroStep::WaitMs { ms: 50 },
                        MacroStep::Release {
                            button: PhysicalButton::A,
                        },
                    ],
                });
            }
        });
        ui.separator();

        let mut remove_macro: Option<usize> = None;
        for (m_idx, def) in self.profile.macros.definitions.iter_mut().enumerate() {
            ui.group(|ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.strong(format!("Macro #{}", def.id));
                    ui.label("Name:");
                    ui.text_edit_singleline(&mut def.name);
                    egui::ComboBox::from_id_salt(format!("macro_mode_{m_idx}"))
                        .selected_text(format!("{:?}", def.trigger_mode))
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut def.trigger_mode, MacroTriggerMode::Once, "Once");
                            ui.selectable_value(
                                &mut def.trigger_mode,
                                MacroTriggerMode::HoldLoop,
                                "HoldLoop",
                            );
                            ui.selectable_value(
                                &mut def.trigger_mode,
                                MacroTriggerMode::ToggleLoop,
                                "ToggleLoop",
                            );
                        });
                    if ui.button("Delete Macro").clicked() {
                        remove_macro = Some(m_idx);
                    }
                });

                let mut remove_step: Option<usize> = None;
                let can_remove_step = def.steps.len() > 1;
                for (s_idx, step) in def.steps.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(format!("  {}.", s_idx + 1));
                        let mut kind = match step {
                            MacroStep::Press { .. } => 0,
                            MacroStep::Release { .. } => 1,
                            MacroStep::WaitMs { .. } => 2,
                        };
                        let prev = kind;
                        egui::ComboBox::from_id_salt(format!("m_{m_idx}_step_{s_idx}"))
                            .selected_text(["Press", "Release", "Wait (ms)"][kind])
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut kind, 0, "Press");
                                ui.selectable_value(&mut kind, 1, "Release");
                                ui.selectable_value(&mut kind, 2, "Wait (ms)");
                            });
                        if kind != prev {
                            *step = match kind {
                                0 => MacroStep::Press {
                                    button: PhysicalButton::A,
                                },
                                1 => MacroStep::Release {
                                    button: PhysicalButton::A,
                                },
                                _ => MacroStep::WaitMs { ms: 50 },
                            };
                        }

                        match step {
                            MacroStep::Press { button } | MacroStep::Release { button } => {
                                button_combo(ui, format!("m_{m_idx}_btn_{s_idx}"), "", button);
                            }
                            MacroStep::WaitMs { ms } => {
                                ui.add(egui::DragValue::new(ms).range(1..=60_000).suffix(" ms"));
                            }
                        }
                        if can_remove_step && ui.button("x").clicked() {
                            remove_step = Some(s_idx);
                        }
                    });
                }
                if let Some(si) = remove_step {
                    def.steps.remove(si);
                }

                ui.horizontal(|ui| {
                    if ui.button("+ Press").clicked() {
                        def.steps.push(MacroStep::Press {
                            button: PhysicalButton::A,
                        });
                    }
                    if ui.button("+ Release").clicked() {
                        def.steps.push(MacroStep::Release {
                            button: PhysicalButton::A,
                        });
                    }
                    if ui.button("+ Wait 50ms").clicked() {
                        def.steps.push(MacroStep::WaitMs { ms: 50 });
                    }
                });
            });
        }

        if let Some(mi) = remove_macro {
            self.profile.macros.definitions.remove(mi);
        }
    }

    fn render_gyro(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Output Mode:");
            ui.selectable_value(
                &mut self.profile.gyro.output_mode,
                GyroOutputMode::Off,
                "Off",
            );
            ui.selectable_value(
                &mut self.profile.gyro.output_mode,
                GyroOutputMode::RightStick,
                "Right Stick",
            );
            ui.selectable_value(
                &mut self.profile.gyro.output_mode,
                GyroOutputMode::LeftStick,
                "Left Stick",
            );
            ui.selectable_value(
                &mut self.profile.gyro.output_mode,
                GyroOutputMode::Mouse,
                "Mouse (Host)",
            );
        });

        let mut act_kind = match self.profile.gyro.activation {
            GyroActivation::AlwaysOn => 0,
            GyroActivation::HoldButton { .. } => 1,
            GyroActivation::ToggleButton { .. } => 2,
        };
        let prev_act = act_kind;
        ui.horizontal(|ui| {
            ui.label("Activation:");
            ui.selectable_value(&mut act_kind, 0, "Always On");
            ui.selectable_value(&mut act_kind, 1, "Hold Button");
            ui.selectable_value(&mut act_kind, 2, "Toggle Button");
            if act_kind != prev_act {
                self.profile.gyro.activation = match act_kind {
                    0 => GyroActivation::AlwaysOn,
                    1 => GyroActivation::HoldButton {
                        button: PhysicalButton::Lt,
                    },
                    _ => GyroActivation::ToggleButton {
                        button: PhysicalButton::Lt,
                    },
                };
            }
            match &mut self.profile.gyro.activation {
                GyroActivation::HoldButton { button }
                | GyroActivation::ToggleButton { button } => {
                    button_combo(ui, "gyro_btn", "Button", button);
                }
                GyroActivation::AlwaysOn => {}
            }
        });

        ui.checkbox(&mut self.profile.gyro.racing_mode, "Racing mode (instead of FPS)");
        ui.add(
            egui::Slider::new(&mut self.profile.gyro.sensitivity_x, 1..=200)
                .text("Sensitivity X"),
        );
        ui.add(
            egui::Slider::new(&mut self.profile.gyro.sensitivity_y, 1..=200)
                .text("Sensitivity Y"),
        );
        ui.add(egui::Slider::new(&mut self.profile.gyro.deadzone, 0..=50).text("Deadzone"));
        edit_curve_controls(ui, &mut self.profile.gyro.curve);
        draw_curve_preview(ui, &self.profile.gyro.curve);
    }

    fn render_lighting(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("LED Mode:");
            ui.selectable_value(&mut self.profile.lighting.mode, LedMode::Off, "Off");
            ui.selectable_value(&mut self.profile.lighting.mode, LedMode::Static, "Static");
            ui.selectable_value(
                &mut self.profile.lighting.mode,
                LedMode::Breathing,
                "Breathing",
            );
            ui.selectable_value(&mut self.profile.lighting.mode, LedMode::Rainbow, "Rainbow");
            ui.selectable_value(
                &mut self.profile.lighting.mode,
                LedMode::Reactive,
                "Reactive",
            );
        });
        ui.horizontal(|ui| {
            ui.label("RGB Color:");
            let mut rgb = [
                self.profile.lighting.color.r,
                self.profile.lighting.color.g,
                self.profile.lighting.color.b,
            ];
            if ui.color_edit_button_srgb(&mut rgb).changed() {
                self.profile.lighting.color.r = rgb[0];
                self.profile.lighting.color.g = rgb[1];
                self.profile.lighting.color.b = rgb[2];
            }
            ui.label(format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]));
        });
        ui.add(
            egui::Slider::new(&mut self.profile.lighting.brightness, 0..=100).text("Brightness %"),
        );
        ui.add(egui::Slider::new(&mut self.profile.lighting.speed, 0..=100).text("Speed %"));
        ui.separator();
        ui.heading("Rumble Strength");
        ui.add(
            egui::Slider::new(&mut self.profile.rumble.grip_left, 0..=100)
                .text("Grip Rumble Left %"),
        );
        ui.add(
            egui::Slider::new(&mut self.profile.rumble.grip_right, 0..=100)
                .text("Grip Rumble Right %"),
        );
        ui.add(
            egui::Slider::new(&mut self.profile.rumble.trigger_left, 0..=100)
                .text("Trigger Rumble Left %"),
        );
        ui.add(
            egui::Slider::new(&mut self.profile.rumble.trigger_right, 0..=100)
                .text("Trigger Rumble Right %"),
        );
    }
}

fn button_combo(
    ui: &mut egui::Ui,
    id: impl std::hash::Hash,
    label: &str,
    selected: &mut PhysicalButton,
) {
    if !label.is_empty() {
        ui.label(label);
    }
    egui::ComboBox::from_id_salt(id)
        .selected_text(format!("{selected:?}"))
        .show_ui(ui, |ui| {
            for btn in ALL_BUTTONS {
                ui.selectable_value(selected, btn, format!("{btn:?}"));
            }
        });
}

fn render_single_trigger(ui: &mut egui::Ui, trig: &mut TriggerConfig) {
    let max_inner = trig.outer_deadzone.saturating_sub(1);
    ui.add(
        egui::Slider::new(&mut trig.inner_deadzone, 0..=max_inner.min(50))
            .text("Inner Deadzone %"),
    );
    let min_outer = (trig.inner_deadzone + 1).max(20);
    ui.add(
        egui::Slider::new(&mut trig.outer_deadzone, min_outer..=100).text("Outer Deadzone %"),
    );
    render_force_feedback(ui, &mut trig.force_feedback);
    edit_curve_controls(ui, &mut trig.curve);
    draw_curve_preview(ui, &trig.curve);
}

/// Force-feedback trigger effect editor (Apex 4). Values are raw `0..=255` bytes.
fn render_force_feedback(ui: &mut egui::Ui, ff: &mut ForceFeedback) {
    let mut kind = ff.wire_mode();
    let prev = kind;
    ui.horizontal_wrapped(|ui| {
        ui.label("Force feedback:");
        for (value, label) in [
            (0, "Normal"),
            (1, "Race"),
            (2, "Sniper"),
            (3, "Recoil"),
            (4, "Lock"),
            (5, "Vibration"),
        ] {
            ui.selectable_value(&mut kind, value, label);
        }
    });
    if kind != prev {
        // Defaults taken from the Apex 4 factory profiles.
        *ff = match kind {
            1 => ForceFeedback::Race { start: 0, resistance: 30 },
            2 => ForceFeedback::Sniper {
                start: 0,
                press_level: 1,
                vibration_level: 50,
                vibration_frequency: 15,
                match_start: 1,
            },
            3 => ForceFeedback::Recoil { start: 50, end: 30, resistance: 1, match_start: 1 },
            4 => ForceFeedback::Lock { start: 50 },
            5 => ForceFeedback::Vibration { stroke: 0, frequency: 15 },
            _ => ForceFeedback::Normal,
        };
    }
    let slider = |ui: &mut egui::Ui, v: &mut u8, label: &str| {
        ui.add(egui::Slider::new(v, 0..=255).text(label));
    };
    match ff {
        ForceFeedback::Normal => {}
        ForceFeedback::Race { start, resistance } => {
            slider(ui, start, "Start");
            slider(ui, resistance, "Resistance");
        }
        ForceFeedback::Sniper {
            start,
            press_level,
            vibration_level,
            vibration_frequency,
            match_start,
        } => {
            slider(ui, start, "Start");
            slider(ui, press_level, "Press level");
            slider(ui, vibration_level, "Vibration level");
            slider(ui, vibration_frequency, "Vibration frequency");
            slider(ui, match_start, "Match start");
        }
        ForceFeedback::Recoil {
            start,
            end,
            resistance,
            match_start,
        } => {
            slider(ui, start, "Start");
            slider(ui, end, "End");
            slider(ui, resistance, "Resistance");
            slider(ui, match_start, "Match start");
        }
        ForceFeedback::Lock { start } => slider(ui, start, "Start"),
        ForceFeedback::Vibration { stroke, frequency } => {
            slider(ui, stroke, "Stroke");
            slider(ui, frequency, "Frequency");
        }
    }
}

fn edit_curve_controls(ui: &mut egui::Ui, curve: &mut Vec<CurvePoint>) {
    if curve.len() < 2 {
        return;
    }
    ui.label("Response Curve Points (0..100%):");
    let len = curve.len();
    for idx in 1..len.saturating_sub(1) {
        let min_x = curve[idx - 1].x;
        let max_x = curve[idx + 1].x;
        ui.horizontal(|ui| {
            ui.label(format!("P{idx}:"));
            ui.add(egui::Slider::new(&mut curve[idx].x, min_x..=max_x).text("X%"));
            ui.add(egui::Slider::new(&mut curve[idx].y, 0..=100).text("Y%"));
        });
    }
}

fn draw_curve_preview(ui: &mut egui::Ui, points: &[CurvePoint]) {
    let size = egui::vec2(170.0, 120.0);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let painter = ui.painter_at(rect);

    painter.rect_filled(rect, 4.0, egui::Color32::from_gray(24));
    painter.rect_stroke(
        rect,
        4.0,
        egui::Stroke::new(1.0_f32, egui::Color32::from_gray(70)),
    );

    let to_screen = |x: u8, y: u8| -> egui::Pos2 {
        let nx = (x as f32 / 100.0).clamp(0.0, 1.0);
        let ny = (y as f32 / 100.0).clamp(0.0, 1.0);
        egui::pos2(
            rect.left() + 8.0 + nx * (rect.width() - 16.0),
            rect.bottom() - 8.0 - ny * (rect.height() - 16.0),
        )
    };

    painter.line_segment(
        [to_screen(0, 0), to_screen(100, 100)],
        egui::Stroke::new(1.0_f32, egui::Color32::from_gray(60)),
    );

    if points.len() >= 2 {
        let screen_pts: Vec<egui::Pos2> = points.iter().map(|p| to_screen(p.x, p.y)).collect();
        painter.add(egui::Shape::line(
            screen_pts.clone(),
            egui::Stroke::new(2.0_f32, egui::Color32::from_rgb(80, 190, 255)),
        ));
        for pt in screen_pts {
            painter.circle_filled(pt, 3.5, egui::Color32::from_rgb(255, 220, 120));
        }
    }
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions::default();
    eframe::run_native(
        "vader4ctl - Vader 4 Pro Configurator",
        options,
        Box::new(|_cc| Ok(Box::new(Vader4App::default()))),
    )
}
