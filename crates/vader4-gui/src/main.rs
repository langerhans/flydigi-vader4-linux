mod curve;
mod jobs;
mod picker;
mod theme;
mod views;

use std::path::{Path, PathBuf};
use std::time::Instant;

use eframe::egui::{self, Align, Layout, RichText};
use vader4_core::model::{ConnectionMode, DeviceInfo, Profile, Slot};
use vader4_core::profile::{load_from_path, save_to_path};
use vader4_core::protocol::codec::{ProfileCodec, Vader4Codec};
use vader4_core::protocol::screen_image::{self, Fit, Prepared};
use vader4_core::protocol::{Apex4Settings, GlobalSettings, RawFlashBlob};
use vader4_core::transport::{ControllerTransport, MockTransport};

use jobs::{Job, Outcome, Running, Transport};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Controller,
    Buttons,
    Sticks,
    Triggers,
    Macros,
    Gyro,
    Lighting,
    Screen,
}

impl Tab {
    const ALL: [Self; 8] = [
        Self::Controller,
        Self::Buttons,
        Self::Sticks,
        Self::Triggers,
        Self::Macros,
        Self::Gyro,
        Self::Lighting,
        Self::Screen,
    ];

    /// `--tab <name>` on the command line opens the app on that tab.
    fn from_arg(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|t| t.label().to_ascii_lowercase().starts_with(&name.to_ascii_lowercase()))
    }

    fn label(self) -> &'static str {
        match self {
            Self::Controller => "Controller",
            Self::Buttons => "Buttons",
            Self::Sticks => "Sticks",
            Self::Triggers => "Triggers",
            Self::Macros => "Macros",
            Self::Gyro => "Gyro",
            Self::Lighting => "Lighting & Rumble",
            Self::Screen => "Screen",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Controller => "🎮",
            Self::Buttons => "🔘",
            Self::Sticks => "🕹",
            Self::Triggers => "🔫",
            Self::Macros => "⏺",
            Self::Gyro => "🔄",
            Self::Lighting => "💡",
            Self::Screen => "🖼",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Info,
    Ok,
    Warn,
    Error,
}

pub struct ScreenState {
    pub path: String,
    pub fit: Fit,
    pub interval_override: Option<u32>,
    pub prepared: Option<Prepared>,
    pub textures: Vec<egui::TextureHandle>,
    pub error: Option<String>,
    pub started: Instant,
}

pub struct App {
    pub tab: Tab,
    pub profile: Profile,
    /// Profile as last read from / saved to the controller (for "unsaved changes").
    pub baseline: Option<Profile>,
    pub profile_path: String,
    pub backup_dir: String,
    pub target_slot: Slot,
    pub device: Option<DeviceInfo>,
    pub is_mock: bool,
    pub transport: Option<Transport>,
    pub job: Option<Running>,
    pub global_settings: Option<GlobalSettings>,
    pub apex_settings: Option<Apex4Settings>,
    pub allow_wireless_writes: bool,
    pub status: (String, Level),
    pub connect_error: Option<String>,
    pub picker: Option<picker::Pending>,
    pub screen: ScreenState,
    pub trigger_test_both: bool,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::install(&cc.egui_ctx);
        let args: Vec<String> = std::env::args().collect();
        let tab = args
            .iter()
            .position(|a| a == "--tab")
            .and_then(|i| args.get(i + 1))
            .and_then(|name| Tab::from_arg(name))
            .unwrap_or(Tab::Controller);
        let mut app = Self {
            tab,
            profile: Profile::default(),
            baseline: None,
            profile_path: "profile.toml".into(),
            backup_dir: "backups".into(),
            target_slot: Slot::Slot1,
            device: None,
            is_mock: false,
            transport: None,
            job: None,
            global_settings: None,
            apex_settings: None,
            allow_wireless_writes: false,
            status: ("Looking for a controller…".into(), Level::Info),
            connect_error: None,
            picker: None,
            screen: ScreenState {
                path: String::new(),
                fit: Fit::Cover,
                interval_override: None,
                prepared: None,
                textures: Vec::new(),
                error: None,
                started: Instant::now(),
            },
            trigger_test_both: false,
        };
        // `vader4-gui <file>` opens a profile (.toml/.json) or a screen image.
        let mut skip_next = false;
        for arg in args.iter().skip(1) {
            if skip_next {
                skip_next = false;
                continue;
            }
            if arg == "--tab" {
                skip_next = true;
                continue;
            }
            app.open_path(&PathBuf::from(arg), &cc.egui_ctx);
        }
        app.start(Job::Connect, "Connecting", &cc.egui_ctx);
        app
    }

    /// Opens a profile file or a screen image, depending on the extension.
    fn open_path(&mut self, path: &Path, ctx: &egui::Context) {
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if ["png", "jpg", "jpeg", "gif", "bin"].contains(&ext.as_str()) {
            self.screen.path = path.display().to_string();
            self.tab = Tab::Screen;
            self.load_screen_image(ctx);
        } else if ["toml", "json"].contains(&ext.as_str()) {
            self.load_profile_file(path);
        }
    }

    // ---- state helpers -------------------------------------------------------------------

    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    pub fn connected(&self) -> bool {
        self.device.is_some()
    }

    pub fn is_apex(&self) -> bool {
        self.device
            .as_ref()
            .is_some_and(|d| d.model.contains("Apex 4"))
    }

    pub fn is_wireless(&self) -> bool {
        self.device
            .as_ref()
            .is_some_and(|d| d.mode == ConnectionMode::WirelessDongle)
    }

    pub fn dirty(&self) -> bool {
        self.baseline.as_ref().is_some_and(|b| *b != self.profile)
    }

    pub fn set_status(&mut self, text: impl Into<String>, level: Level) {
        self.status = (text.into(), level);
    }

    /// Runs `job` on the worker thread with the transport.
    pub fn start(&mut self, job: Job, label: &str, ctx: &egui::Context) {
        if self.busy() {
            return;
        }
        let transport = if matches!(job, Job::Connect) {
            self.transport.take()
        } else {
            match self.transport.take() {
                Some(t) => Some(t),
                None => {
                    self.set_status("No controller connected", Level::Warn);
                    return;
                }
            }
        };
        self.job = Some(jobs::spawn(job, transport, label.to_string(), ctx.clone()));
    }

    fn use_demo(&mut self) {
        let mock = MockTransport::default();
        if let Ok(blob) = Vader4Codec.encode_profile(&Profile::default()) {
            let mut m = mock.clone();
            for n in 1..=4u8 {
                if let Ok(slot) = Slot::try_from(n) {
                    let _ = m.write_raw_slot(slot, &blob);
                }
            }
        }
        self.device = mock.device_info().ok();
        self.global_settings = None;
        self.apex_settings = None;
        self.transport = Some(Box::new(mock));
        self.is_mock = true;
        self.connect_error = None;
        self.baseline = Some(self.profile.clone());
        self.set_status("Demo mode: changes go to an in-memory controller", Level::Info);
    }

    fn load_decoded(&mut self, slot: Slot, blob: &RawFlashBlob) -> bool {
        match Vader4Codec.decode_profile(blob) {
            Ok(profile) => {
                self.profile = profile.clone();
                self.baseline = Some(profile);
                self.target_slot = slot;
                true
            }
            Err(e) => {
                self.set_status(format!("Could not decode {slot}: {e}"), Level::Error);
                false
            }
        }
    }

    fn poll_job(&mut self) {
        let Some(running) = &self.job else { return };
        let Some((transport, result)) = running.poll() else {
            return;
        };
        self.job = None;
        self.transport = transport;
        match result {
            Ok(outcome) => self.apply_outcome(outcome),
            Err(e) => {
                if self.transport.is_none() {
                    // Connect failed or the device vanished.
                    self.device = None;
                    self.connect_error = Some(e.to_string());
                }
                self.set_status(e.to_string(), Level::Error);
            }
        }
    }

    fn apply_outcome(&mut self, outcome: Outcome) {
        match outcome {
            Outcome::Connected {
                info,
                apex,
                global,
                slot,
            } => {
                self.is_mock = false;
                self.connect_error = None;
                self.apex_settings = apex;
                self.global_settings = global;
                self.allow_wireless_writes = false;
                let model = info.model.clone();
                self.device = Some(info);
                match slot {
                    Ok((slot, blob)) => {
                        if self.load_decoded(slot, &blob) {
                            self.set_status(format!("Connected to {model} · loaded {slot}"), Level::Ok);
                        }
                    }
                    Err(e) => self.set_status(
                        format!("Connected to {model}, but reading the profile failed: {e}"),
                        Level::Warn,
                    ),
                }
            }
            Outcome::SlotRead(slot, blob) => {
                if self.load_decoded(slot, &blob) {
                    self.set_status(format!("Loaded {slot} from the controller"), Level::Ok);
                }
            }
            Outcome::Applied { slot, backup, .. } => {
                self.baseline = Some(self.profile.clone());
                self.set_status(
                    format!(
                        "Saved '{}' to {slot} · previous version backed up to {}",
                        self.profile.name,
                        backup.display()
                    ),
                    Level::Ok,
                );
            }
            Outcome::BackedUp(dir) => {
                self.set_status(format!("Backed up all 4 slots to {}", dir.display()), Level::Ok);
            }
            Outcome::Switched(slot) => {
                if let Some(d) = &mut self.device {
                    d.active_slot = slot;
                }
                self.set_status(format!("{slot} is now the active profile"), Level::Ok);
            }
            Outcome::ApexSettings(s, msg) => {
                self.apex_settings = s;
                self.set_status(msg, Level::Ok);
            }
            Outcome::GlobalSettings(g, msg) => {
                self.global_settings = g;
                self.set_status(msg, Level::Ok);
            }
            Outcome::Message(msg) => self.set_status(msg, Level::Ok),
        }
    }

    // ---- files -----------------------------------------------------------------------------

    fn load_profile_file(&mut self, path: &Path) {
        match load_from_path(path) {
            Ok(p) => {
                self.profile = p;
                self.profile_path = path.display().to_string();
                self.set_status(format!("Opened {}", path.display()), Level::Ok);
            }
            Err(e) => self.set_status(format!("Could not open {}: {e}", path.display()), Level::Error),
        }
    }

    fn save_profile_file(&mut self, path: &Path) {
        match save_to_path(&self.profile, path) {
            Ok(()) => {
                self.profile_path = path.display().to_string();
                self.set_status(format!("Saved {}", path.display()), Level::Ok);
            }
            Err(e) => self.set_status(format!("Could not save {}: {e}", path.display()), Level::Error),
        }
    }

    pub fn load_screen_image(&mut self, ctx: &egui::Context) {
        let path = PathBuf::from(&self.screen.path);
        self.screen.textures.clear();
        self.screen.prepared = None;
        self.screen.error = None;
        if self.screen.path.trim().is_empty() {
            return;
        }
        match screen_image::prepare(&path, self.screen.fit, self.screen.interval_override) {
            Ok(prepared) => {
                for (i, frame) in prepared.frames.iter().enumerate() {
                    if let Ok(rgb) = vader4_core::protocol::screen::decode_frame_rgb888(frame) {
                        let image = egui::ColorImage::from_rgb([160, 80], &rgb);
                        self.screen.textures.push(ctx.load_texture(
                            format!("screen-frame-{i}"),
                            image,
                            egui::TextureOptions::NEAREST,
                        ));
                    }
                }
                self.screen.prepared = Some(prepared);
                self.screen.started = Instant::now();
            }
            Err(e) => self.screen.error = Some(e.to_string()),
        }
    }

    pub fn pick(&mut self, purpose: picker::Purpose, start: &str, ctx: &egui::Context) {
        if self.picker.is_none() && picker::available() {
            self.picker = Some(picker::open(purpose, start, ctx.clone()));
        }
    }

    fn poll_picker(&mut self, ctx: &egui::Context) {
        let Some(pending) = &self.picker else { return };
        let Some(result) = pending.poll() else { return };
        let purpose = pending.purpose;
        self.picker = None;
        let Some(path) = result else { return };
        match purpose {
            picker::Purpose::OpenProfile => self.load_profile_file(&path),
            picker::Purpose::SaveProfile => self.save_profile_file(&path),
            picker::Purpose::OpenImage => {
                self.screen.path = path.display().to_string();
                self.load_screen_image(ctx);
            }
        }
    }

    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        for path in dropped {
            self.open_path(&path, ctx);
        }
    }

    // ---- chrome ----------------------------------------------------------------------------

    fn header(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Flydigi Configurator").size(20.0).strong());
            ui.add_space(12.0);
            match &self.device {
                Some(d) => {
                    let short = d
                        .model
                        .split(" (")
                        .next()
                        .unwrap_or(&d.model)
                        .to_string();
                    ui.label(RichText::new(short).size(15.0));
                    let (conn, color) = match d.mode {
                        ConnectionMode::WirelessDongle => ("📶 Wireless", theme::ACCENT),
                        ConnectionMode::WiredDInput => ("🔌 USB (DInput)", theme::OK),
                        ConnectionMode::WiredXInput => ("🔌 USB", theme::OK),
                    };
                    if self.is_mock {
                        theme::pill(ui, "Demo", theme::WARN);
                    } else {
                        theme::pill(ui, conn, color);
                        theme::pill(ui, &format!("FW {}", d.firmware_version), theme::MUTED);
                    }
                }
                None if self.busy() => {
                    ui.add(egui::Spinner::new());
                    ui.label(RichText::new("Looking for a controller…").color(theme::MUTED));
                }
                None => theme::pill(ui, "No controller", theme::ERR),
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(!self.busy(), egui::Button::new("⟳ Reconnect"))
                    .on_hover_text("Search for a controller on USB or the wireless dongle")
                    .clicked()
                {
                    self.start(Job::Connect, "Connecting", ctx);
                }
                if !self.connected() && ui.add_enabled(!self.busy(), egui::Button::new("Demo mode")).clicked() {
                    self.use_demo();
                }
            });
        });
        ui.add_space(6.0);
        ui.separator();
        self.slot_bar(ui, ctx);
        ui.add_space(6.0);
    }

    fn slot_bar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let enabled = self.connected() && !self.busy();
        let active = self.device.as_ref().map(|d| d.active_slot);
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Profile slot").color(theme::MUTED));
            for n in 1..=4u8 {
                let Ok(slot) = Slot::try_from(n) else { continue };
                let label = if active == Some(slot) {
                    format!("{n} ●")
                } else {
                    format!("{n}")
                };
                let selected = self.target_slot == slot;
                let button = egui::Button::new(if selected {
                    RichText::new(label).color(egui::Color32::WHITE).strong()
                } else {
                    RichText::new(label)
                })
                .fill(if selected { theme::ACCENT_DIM } else { theme::WIDGET })
                .min_size(egui::vec2(38.0, 0.0));
                let resp = ui
                    .add_enabled(enabled || !self.connected(), button)
                    .on_hover_text(if active == Some(slot) {
                        "Active on the controller (●). Click to load this slot."
                    } else {
                        "Click to load this slot from the controller"
                    });
                if resp.clicked() && self.target_slot != slot {
                    self.target_slot = slot;
                    if self.connected() {
                        self.start(Job::ReadSlot(slot), &format!("Reading {slot}"), ctx);
                    }
                }
            }
            ui.separator();
            if ui
                .add_enabled(enabled, egui::Button::new("⬇ Reload"))
                .on_hover_text("Read the selected slot from the controller (discards edits)")
                .clicked()
            {
                self.start(
                    Job::ReadSlot(self.target_slot),
                    &format!("Reading {}", self.target_slot),
                    ctx,
                );
            }
            let can_write = enabled && (!self.is_wireless() || self.allow_wireless_writes);
            let save = theme::primary_button(ui, "⬆ Save to controller", can_write).on_hover_text(
                if self.is_wireless() && !self.allow_wireless_writes {
                    "Over the wireless dongle, saving profiles is opt-in (tick the box)"
                } else {
                    "Write this profile to the selected slot (a backup is saved first)"
                },
            );
            if save.clicked() {
                if let Err(e) = self.profile.validate() {
                    self.set_status(format!("Profile is invalid: {e}"), Level::Error);
                } else {
                    self.start(
                        Job::Apply {
                            slot: self.target_slot,
                            profile: Box::new(self.profile.clone()),
                            backup_dir: PathBuf::from(&self.backup_dir),
                            wireless: self.allow_wireless_writes,
                        },
                        &format!("Saving to {}", self.target_slot),
                        ctx,
                    );
                }
            }
            if self.dirty() {
                theme::pill(ui, "● unsaved changes", theme::WARN);
            }
            if self.is_wireless() {
                ui.checkbox(&mut self.allow_wireless_writes, "Allow saving over wireless")
                    .on_hover_text(
                        "Experimental: the dongle occasionally resets after a save. Each wireless \
                         save is read back and verified; the USB cable is safer.",
                    );
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(enabled, egui::Button::new("Back up all"))
                    .on_hover_text(format!("Save all 4 slots to {}/", self.backup_dir))
                    .clicked()
                {
                    self.start(
                        Job::BackupAll(PathBuf::from(&self.backup_dir)),
                        "Backing up all slots",
                        ctx,
                    );
                }
                if ui
                    .add_enabled(
                        enabled && active != Some(self.target_slot),
                        egui::Button::new("Make active"),
                    )
                    .on_hover_text("Switch the controller to the selected slot")
                    .clicked()
                {
                    self.start(
                        Job::SwitchSlot(self.target_slot),
                        "Switching slot",
                        ctx,
                    );
                }
            });
        });

        let warnings = Vader4Codec::host_emulation_warnings(&self.profile);
        if !warnings.is_empty() {
            egui::Frame::none()
                .fill(theme::WARN.gamma_multiply(0.12))
                .rounding(6.0)
                .inner_margin(8.0)
                .show(ui, |ui| {
                    for warn in &warnings {
                        ui.label(RichText::new(format!("⚠ {warn}")).color(theme::WARN).size(12.5));
                    }
                });
        }
    }

    fn sidebar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.add_space(10.0);
        for tab in Tab::ALL {
            let selected = self.tab == tab;
            let text = RichText::new(format!("{}  {}", tab.icon(), tab.label())).size(15.0);
            let button = egui::Button::new(if selected {
                text.color(egui::Color32::WHITE)
            } else {
                text
            })
            .fill(if selected { theme::ACCENT_DIM } else { egui::Color32::TRANSPARENT })
            .min_size(egui::vec2(ui.available_width(), 34.0));
            if ui.add(button).clicked() {
                self.tab = tab;
            }
        }
        ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
            ui.add_space(10.0);
            ui.add(egui::TextEdit::singleline(&mut self.backup_dir).desired_width(f32::INFINITY));
            theme::hint(ui, "Backups folder");
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let can_pick = picker::available() && self.picker.is_none();
                if ui.button("Open…").clicked() {
                    if can_pick {
                        self.pick(picker::Purpose::OpenProfile, &self.profile_path.clone(), ctx);
                    } else {
                        let p = PathBuf::from(&self.profile_path);
                        self.load_profile_file(&p);
                    }
                }
                if ui.button("Save as…").clicked() {
                    if can_pick {
                        self.pick(picker::Purpose::SaveProfile, &self.profile_path.clone(), ctx);
                    } else {
                        let p = PathBuf::from(&self.profile_path);
                        self.save_profile_file(&p);
                    }
                }
            });
            ui.add(egui::TextEdit::singleline(&mut self.profile_path).desired_width(f32::INFINITY));
            theme::hint(ui, "Profile file (TOML/JSON)");
            ui.separator();
        });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if let Some(job) = &self.job {
                ui.add(egui::Spinner::new());
                ui.label(format!("{}…", job.label));
                if let Some(f) = job.progress.fraction() {
                    ui.add(egui::ProgressBar::new(f).show_percentage().desired_width(260.0));
                }
            } else {
                let (text, level) = &self.status;
                let color = match level {
                    Level::Info => theme::MUTED,
                    Level::Ok => theme::OK,
                    Level::Warn => theme::WARN,
                    Level::Error => theme::ERR,
                };
                ui.label(RichText::new(text).color(color));
            }
        });
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_job();
        self.poll_picker(ctx);
        self.handle_dropped_files(ctx);
        if self.busy() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }

        egui::TopBottomPanel::top("header")
            .frame(egui::Frame::none().fill(theme::PANEL).inner_margin(egui::Margin::symmetric(16.0, 4.0)))
            .show(ctx, |ui| self.header(ui, ctx));
        egui::TopBottomPanel::bottom("status")
            .frame(egui::Frame::none().fill(theme::PANEL).inner_margin(egui::Margin::symmetric(16.0, 6.0)))
            .show(ctx, |ui| self.status_bar(ui));
        egui::SidePanel::left("nav")
            .resizable(false)
            .exact_width(210.0)
            .frame(egui::Frame::none().fill(theme::PANEL).inner_margin(egui::Margin::symmetric(10.0, 4.0)))
            .show(ctx, |ui| self.sidebar(ui, ctx));
        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(theme::BG).inner_margin(egui::Margin::same(18.0)))
            .show(ctx, |ui| {
                // Cap the content width to what is visible (at most 1100 px).
                let width = ui.available_width().min(1100.0);
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.set_width(width - 12.0);
                        views::show(self, ui, ctx);
                    });
            });
    }
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Flydigi Configurator")
            .with_app_id("vader4-gui")
            .with_inner_size([1180.0, 800.0])
            .with_min_inner_size([900.0, 600.0])
            .with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native(
        "vader4-gui",
        options,
        Box::new(|cc| Ok(Box::new(App::new(cc)))),
    )
}
