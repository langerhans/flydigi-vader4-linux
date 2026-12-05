use super::{
    NEW_LED_LEN, RawFlashBlob, V30_CONFIG_LEN, V31_CONFIG_READ_LEN, V31_CONFIG_WRITE_LEN,
    V31_READ_PACKAGES,
};
use crate::model::{
    BasicConfig, ButtonAction, ButtonMapping, ButtonsConfig, CircularityMode, CurvePoint,
    GyroActivation, GyroConfig, GyroOutputMode, LedMode, LightingConfig, MacroDefinition,
    MacroStep, MacroTriggerMode, MacrosConfig, PhysicalButton, Profile, RgbColor, RumbleConfig,
    ForceFeedback, Slot, StickConfig, SticksConfig, TriggerConfig, TriggersConfig, TurboConfig,
    TurboMode,
};
use crate::{Error, Result};

/// Total press/release actions the controller stores across all macros
/// (`MappingConfigParser.GetMaxMacroActionCount` for V3.x profiles).
pub const MAX_MACRO_ACTIONS: usize = 128;

/// Hardware macro step tick unit in milliseconds.
///
/// NOTE (Phase 1B Quirk 2): Space Station writes `TriggerTime / 10` while its decoder multiplies
/// by `8`; treating one raw tick as `10 ms` keeps encode stable pending live macro capture.
pub const MACRO_TICK_MS: u32 = 10;

/// Binary codec translating between `Profile` and Vader 4 Pro onboard flash bytes.
pub trait ProfileCodec {
    fn encode_profile(&self, profile: &Profile) -> Result<RawFlashBlob>;
    fn decode_profile(&self, raw: &RawFlashBlob) -> Result<Profile>;
}

/// Vader 4 Pro V3.1 (`830`/`840`-byte config + `500`-byte `NewLedConfig`) binary codec.
#[derive(Debug, Default, Clone, Copy)]
pub struct Vader4Codec;

impl Vader4Codec {
    /// Returns notes describing profile features that require host-side software emulation
    /// rather than running standalone from controller onboard flash.
    pub fn host_emulation_warnings(profile: &Profile) -> Vec<String> {
        let mut warnings = Vec::new();
        for mapping in &profile.buttons.mappings {
            match &mapping.action {
                ButtonAction::KeyboardKey { key } => warnings.push(format!(
                    "{:?} -> KEY:{key} suppresses native button output (0xFE) in flash and requires host-side emulation",
                    mapping.physical
                )),
                ButtonAction::MouseButton { button } => warnings.push(format!(
                    "{:?} -> MOUSE:{button:?} suppresses native button output (0xFE) in flash and requires host-side emulation",
                    mapping.physical
                )),
                _ => {}
            }
        }
        if profile.gyro.output_mode == GyroOutputMode::Mouse {
            warnings.push(
                "gyro.output_mode = mouse requires host-side emulation (use right_stick or left_stick for standalone onboard gyro)".into(),
            );
        }
        warnings
    }

    /// Encodes `profile` into V3.1 config bytes (`840` B, compatible with `830`-byte writes) and
    /// `500`-byte `NewLedConfig` bytes, optionally preserving untouched/reserved bytes from `base`.
    ///
    /// When `base` is a V3.0 (`790` B, Apex 4) slot, the output keeps the base header bytes
    /// `[0..3]` and is truncated to `790` bytes so it matches the controller's layout.
    pub fn encode_profile_onto(
        &self,
        profile: &Profile,
        base: Option<&RawFlashBlob>,
    ) -> Result<RawFlashBlob> {
        profile.validate()?;

        let v30_base = base.filter(|b| b.is_v30());
        let mut buf = vec![0xFFu8; V31_CONFIG_READ_LEN];
        if let Some(base_blob) = base {
            let copy_len = base_blob.bytes.len().min(V31_CONFIG_READ_LEN);
            buf[..copy_len].copy_from_slice(&base_blob.bytes[..copy_len]);
        } else {
            // Fresh baseline header and factory calibration defaults
            buf[225] = 0x00;
            buf[226] = 0x01;
            buf[145..154].copy_from_slice(&[0, 0, 94, 255, 50, 0, 125, 255, 50]);
            buf[154..183].copy_from_slice(&[
                0, 1, 30, 80, 5, 1, 50, 0, 255, 40, 120, 5, 0, 50, 0, 1, 30, 80, 5, 1, 50, 0, 255,
                40, 120, 5, 0, 50, 0,
            ]);
            buf[790..802].copy_from_slice(&[0, 50, 62, 75, 87, 100, 112, 125, 137, 150, 0, 0]);
            buf[802..814].copy_from_slice(&[0, 50, 62, 75, 87, 100, 112, 125, 137, 150, 0, 0]);
            // Stick / trigger curve Type bytes (`SensitivityType` Default = 0)
            for at in [109, 116, 123, 130] {
                buf[at] = 0;
            }
            // Force-trigger blocks: factory bind settings, Normal mode, zero params
            for at in [185, 205] {
                buf[at..at + 20].fill(0);
                buf[at + 2..at + 9].copy_from_slice(&[10, 10, 100, 1, 255, 70, 0]);
            }
            // LunpanMapping is never written by the vendor app; factory value is [0, 0]
            buf[183..185].fill(0);
        }

        // Header [0..3]: version "3.1" ([1, 3]) and package length header (84 -> 83 packages max).
        // V3.0 (Apex 4) slots keep their own header bytes from `base`.
        if v30_base.is_none() {
            buf[0] = 1;
            buf[1] = 3;
            buf[2] = V31_READ_PACKAGES as u8;
        }

        // Legacy LED block [3..13]. Flydigi Space Station never re-encodes this block for
        // controllers with a `NewLedConfig` payload: it copies the bytes it read back verbatim
        // (`OldLedConfig`) and only edits the NewLED block. Rewriting it here leaves an Apex 4
        // stuck on a static colour, so only encode it when there is no NewLED payload.
        let base_has_new_led = base
            .and_then(|b| b.led_bytes.as_deref())
            .is_some_and(|led| led.len() == NEW_LED_LEN);
        if !base_has_new_led {
            encode_legacy_led(&profile.lighting, &mut buf[3..13]);
        }

        // Key mapping block [13..109] + record macro -> trigger button map
        let mut macro_trigger_btn: std::collections::HashMap<u8, u8> =
            std::collections::HashMap::new();
        encode_key_mappings(&profile.buttons, &mut buf[13..109], &mut macro_trigger_btn)?;

        let (main_buf, tail_buf) = buf.split_at_mut(790);

        // Stick base curves [109..123] & extra curves [790..820]
        encode_stick(
            &profile.sticks.left,
            &mut main_buf[109..116],
            &mut tail_buf[0..12],
        );
        encode_stick(
            &profile.sticks.right,
            &mut main_buf[116..123],
            &mut tail_buf[12..24],
        );
        tail_buf[24..30].fill(0xFF);

        // Trigger curves [123..137], trigger motors [154..183], force-trigger blocks [185..225]
        encode_trigger_curve(&profile.triggers.left, &mut main_buf[123..130]);
        encode_trigger_curve(&profile.triggers.right, &mut main_buf[130..137]);
        encode_trigger_motors(&profile.rumble, &mut main_buf[154..183]);
        encode_force_feedback(&profile.triggers.left.force_feedback, &mut main_buf[185..205]);
        encode_force_feedback(&profile.triggers.right.force_feedback, &mut main_buf[205..225]);

        // Motion mapping [137..145] + MotionCurve [830..836]
        encode_motion(
            &profile.gyro,
            &mut main_buf[137..145],
            &mut tail_buf[40..46],
        );
        tail_buf[46..50].fill(0xFF);

        // Grip rumble motors [145..154]
        encode_rumble_motors(&profile.rumble, &mut main_buf[145..154]);

        // LunpanMapping [183..185] is copied through unchanged, as Space Station does.

        // Reserved ConfigRevNum [227..230]
        main_buf[227..230].fill(0xFF);

        // Macros [230..768] + MacroRevNum [768..770] + MacroRepeat [820..830]
        encode_macros(
            &profile.macros,
            &macro_trigger_btn,
            &mut main_buf[230..768],
            &mut tail_buf[30..40],
        )?;
        main_buf[768..770].fill(0xFF);

        // Profile name [770..790] (UTF-16LE, up to 10 code units)
        encode_name(&profile.name, &mut main_buf[770..790]);

        // NewLedConfig [500 bytes]
        let mut led_buf = vec![0xFFu8; NEW_LED_LEN];
        let mut preserve_led_hdr = false;
        if let Some(base_led) = base.and_then(|b| b.led_bytes.as_deref()) {
            if base_led.len() == NEW_LED_LEN {
                led_buf.copy_from_slice(base_led);
                preserve_led_hdr = true;
            }
        }
        encode_new_led(&profile.lighting, &mut led_buf, preserve_led_hdr);

        // Keep the slot's original bytes for every section the caller did not change, so that
        // settings the profile model cannot represent (per-LED colours, trigger force modes,
        // turbo details, ...) survive an edit of an unrelated field.
        if let Some(base_blob) = base {
            if let Ok(base_profile) = self.decode_profile(base_blob) {
                preserve_unchanged_sections(
                    profile,
                    &base_profile,
                    base_blob,
                    &mut buf,
                    &mut led_buf,
                );
            }
        }

        if v30_base.is_some() {
            buf.truncate(V30_CONFIG_LEN);
        }
        Ok(RawFlashBlob::with_led(buf, led_buf))
    }
}

impl ProfileCodec for Vader4Codec {
    fn encode_profile(&self, profile: &Profile) -> Result<RawFlashBlob> {
        self.encode_profile_onto(profile, None)
    }

    fn decode_profile(&self, raw: &RawFlashBlob) -> Result<Profile> {
        if raw.bytes.len() < V30_CONFIG_LEN {
            return Err(Error::Protocol(format!(
                "config buffer too short: {} bytes (expected at least {V30_CONFIG_LEN})",
                raw.bytes.len()
            )));
        }
        let d = &raw.bytes;
        if d[1] != 3 {
            return Err(Error::Protocol(format!(
                "unsupported protocol version byte {} at offset 1; expected 3 (V3.0/V3.1)",
                d[1]
            )));
        }

        let name = decode_name(&d[770..790]);
        let basic = BasicConfig {
            active_slot: Slot::Slot1,
            polling_rate_hz: 1000,
            sleep_timeout_min: 15,
            swap_ab_xy: false,
        };

        let macros = decode_macros(&d[230..768]);
        let buttons = decode_key_mappings(&d[13..109], &macros, &d[230..768]);

        // V3.0 (Apex 4) slots have no extra stick block; 0xFF means "absent" to `decode_stick`.
        const NO_EXTRA: [u8; 12] = [0xFF; 12];
        let (left_extra, right_extra) = if d.len() >= V31_CONFIG_WRITE_LEN {
            (&d[790..802], &d[802..814])
        } else {
            (&NO_EXTRA[..], &NO_EXTRA[..])
        };
        let sticks = SticksConfig {
            left: decode_stick(&d[109..116], left_extra),
            right: decode_stick(&d[116..123], right_extra),
        };

        let triggers = TriggersConfig {
            left: decode_trigger(&d[123..130], &d[185..205]),
            right: decode_trigger(&d[130..137], &d[205..225]),
        };

        let motion_curve = if d.len() >= V31_CONFIG_READ_LEN {
            &d[830..836]
        } else {
            &[]
        };
        let gyro = decode_motion(&d[137..145], motion_curve);

        let lighting = match &raw.led_bytes {
            Some(led) if led.len() == NEW_LED_LEN => decode_new_led(led),
            _ => decode_legacy_led(&d[3..13]),
        };

        let rumble = decode_rumble(&d[145..154], &d[154..183]);

        let profile = Profile {
            schema_version: 1,
            name,
            basic,
            buttons,
            sticks,
            triggers,
            macros,
            gyro,
            lighting,
            rumble,
        };
        profile.validate()?;
        Ok(profile)
    }
}

/// Copies `base` bytes back over `buf` for `range` (clamped to both buffers).
fn keep_base(buf: &mut [u8], base: &[u8], range: std::ops::Range<usize>) {
    let end = range.end.min(buf.len()).min(base.len());
    if range.start < end {
        buf[range.start..end].copy_from_slice(&base[range.start..end]);
    }
}

fn mapping_for(buttons: &ButtonsConfig, btn: PhysicalButton) -> Option<&ButtonMapping> {
    buttons.mappings.iter().find(|m| m.physical == btn)
}

/// Restores base-slot bytes for every profile section whose decoded value is unchanged.
///
/// `profile` was encoded over `base_blob` into `buf` / `led_buf`; `base_profile` is
/// `base_blob` decoded. A section is only re-encoded when the caller actually changed it.
fn preserve_unchanged_sections(
    profile: &Profile,
    base_profile: &Profile,
    base_blob: &RawFlashBlob,
    buf: &mut [u8],
    led_buf: &mut [u8],
) {
    let base = &base_blob.bytes;

    // Reserved / bookkeeping bytes are never modelled.
    keep_base(buf, base, 225..230);
    keep_base(buf, base, 768..770);
    keep_base(buf, base, 814..820);
    keep_base(buf, base, 836..840);

    if profile.lighting == base_profile.lighting {
        keep_base(buf, base, 3..13);
        if let Some(base_led) = base_blob.led_bytes.as_deref() {
            if base_led.len() == led_buf.len() {
                led_buf.copy_from_slice(base_led);
            }
        }
    }

    // Key mapping [13..109]: per key. Keys the model cannot represent always keep their bytes.
    let macros_equal = profile.macros == base_profile.macros;
    for key_id in 0..32u8 {
        let keep = match key_id_to_button(key_id) {
            None => true,
            Some(btn) => {
                let new = mapping_for(&profile.buttons, btn);
                let old = mapping_for(&base_profile.buttons, btn);
                let is_macro = |m: Option<&ButtonMapping>| {
                    m.is_some_and(|m| matches!(m.action, ButtonAction::Macro { .. }))
                };
                new == old && (macros_equal || !(is_macro(new) || is_macro(old)))
            }
        };
        if keep {
            let start = 13 + usize::from(key_id) * 3;
            keep_base(buf, base, start..start + 3);
        }
    }
    if macros_equal {
        keep_base(buf, base, 230..768);
        keep_base(buf, base, 820..830);
    }

    if profile.sticks.left == base_profile.sticks.left {
        keep_base(buf, base, 109..116);
        keep_base(buf, base, 790..802);
    }
    if profile.sticks.right == base_profile.sticks.right {
        keep_base(buf, base, 116..123);
        keep_base(buf, base, 802..814);
    }

    // Trigger curve and force-feedback block are separate sections.
    let same_curve = |a: &TriggerConfig, b: &TriggerConfig| {
        a.inner_deadzone == b.inner_deadzone
            && a.outer_deadzone == b.outer_deadzone
            && a.curve == b.curve
    };
    for (new, old, curve_at, force_at) in [
        (&profile.triggers.left, &base_profile.triggers.left, 123, 185),
        (&profile.triggers.right, &base_profile.triggers.right, 130, 205),
    ] {
        if same_curve(new, old) {
            keep_base(buf, base, curve_at..curve_at + 7);
        }
        if new.force_feedback == old.force_feedback {
            keep_base(buf, base, force_at..force_at + 20);
        }
    }
    if profile.rumble.trigger_left == base_profile.rumble.trigger_left
        && profile.rumble.trigger_right == base_profile.rumble.trigger_right
    {
        keep_base(buf, base, 154..183);
    }
    if profile.rumble.grip_left == base_profile.rumble.grip_left
        && profile.rumble.grip_right == base_profile.rumble.grip_right
    {
        keep_base(buf, base, 145..154);
    }

    if profile.gyro == base_profile.gyro {
        keep_base(buf, base, 137..145);
        keep_base(buf, base, 830..836);
    }

    keep_base(buf, base, 183..185);

    if profile.name == base_profile.name {
        keep_base(buf, base, 770..790);
    }
}

/// Maps a physical button to its Flydigi `GamePadKey` index (`0..31`).
pub fn button_to_key_id(btn: PhysicalButton) -> u8 {
    match btn {
        PhysicalButton::DpadUp => 0,
        PhysicalButton::DpadRight => 1,
        PhysicalButton::DpadDown => 2,
        PhysicalButton::DpadLeft => 3,
        PhysicalButton::A => 4,
        PhysicalButton::B => 5,
        PhysicalButton::Select => 6,
        PhysicalButton::X => 7,
        PhysicalButton::Y => 8,
        PhysicalButton::Start => 9,
        PhysicalButton::Lb => 10,
        PhysicalButton::Rb => 11,
        PhysicalButton::Lt => 12,
        PhysicalButton::Rt => 13,
        PhysicalButton::Ls => 14,
        PhysicalButton::Rs => 15,
        PhysicalButton::C => 16,
        PhysicalButton::Z => 17,
        PhysicalButton::M1 => 18,
        PhysicalButton::M2 => 19,
        PhysicalButton::M3 => 20,
        PhysicalButton::M4 => 21,
        PhysicalButton::Menu => 24,
        PhysicalButton::Home => 27,
    }
}

/// Maps a Flydigi `GamePadKey` index (`0..31`) to `PhysicalButton` for keys present on Vader 4 Pro.
pub fn key_id_to_button(id: u8) -> Option<PhysicalButton> {
    match id {
        0 => Some(PhysicalButton::DpadUp),
        1 => Some(PhysicalButton::DpadRight),
        2 => Some(PhysicalButton::DpadDown),
        3 => Some(PhysicalButton::DpadLeft),
        4 => Some(PhysicalButton::A),
        5 => Some(PhysicalButton::B),
        6 => Some(PhysicalButton::Select),
        7 => Some(PhysicalButton::X),
        8 => Some(PhysicalButton::Y),
        9 => Some(PhysicalButton::Start),
        10 => Some(PhysicalButton::Lb),
        11 => Some(PhysicalButton::Rb),
        12 => Some(PhysicalButton::Lt),
        13 => Some(PhysicalButton::Rt),
        14 => Some(PhysicalButton::Ls),
        15 => Some(PhysicalButton::Rs),
        16 => Some(PhysicalButton::C),
        17 => Some(PhysicalButton::Z),
        18 => Some(PhysicalButton::M1),
        19 => Some(PhysicalButton::M2),
        20 => Some(PhysicalButton::M3),
        21 => Some(PhysicalButton::M4),
        24 => Some(PhysicalButton::Menu),
        27 => Some(PhysicalButton::Home),
        _ => None,
    }
}

fn pct_to_hw(pct: u8) -> u8 {
    (((pct.min(100) as u16) * 127 + 50) / 100) as u8
}

fn hw_to_pct(hw: u8) -> u8 {
    (((hw.min(127) as u16) * 100 + 63) / 127).min(100) as u8
}

/// Writes a UTF-16LE profile name into the 20-byte name field (`770..790`).
///
/// Factory slots zero-pad to byte 16 and keep `0xFF` in the last 4 bytes, so a name of up to
/// 8 units leaves `dst[16..20]` as it was; longer names (up to 10 units) use those bytes.
fn encode_name(name: &str, dst: &mut [u8]) {
    dst[..16].fill(0);
    let units: Vec<u16> = name.encode_utf16().take(dst.len() / 2).collect();
    if units.len() > 8 {
        dst[16..].fill(0);
    }
    for (idx, unit) in units.iter().enumerate() {
        let le = unit.to_le_bytes();
        dst[idx * 2] = le[0];
        dst[idx * 2 + 1] = le[1];
    }
}

fn decode_name(src: &[u8]) -> String {
    let units: Vec<u16> = src
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .take_while(|&u| u != 0 && u != 0xFFFF)
        .collect();
    let decoded = String::from_utf16_lossy(&units).trim().to_string();
    if decoded.is_empty() {
        "Slot Profile".into()
    } else {
        decoded
    }
}

/// Key mapping [13..109], 32 keys x `[target, turbo_type, turbo_freq]`, written the way
/// Space Station's `ParseKeyConfigToArray` does:
/// turbo `[target, type, freq]` (type Press = 1, Click = 2), macro `[32, FF, FF]`,
/// host-emulated / suppressed `[254, FF, FF]`, self `[FF, FF, FF]`, remap `[target, 0, 0]`.
/// Keys without an entry in `buttons.mappings` are written as self-mapped.
fn encode_key_mappings(
    buttons: &ButtonsConfig,
    dst: &mut [u8],
    macro_trigger_btn: &mut std::collections::HashMap<u8, u8>,
) -> Result<()> {
    for idx in 0..32 {
        dst[idx * 3..idx * 3 + 3].copy_from_slice(&[255, 255, 255]);
    }

    for mapping in &buttons.mappings {
        let idx = button_to_key_id(mapping.physical);
        let base = usize::from(idx) * 3;
        let turbo = mapping.turbo.as_ref().filter(|t| t.enabled);
        let entry: [u8; 3] = match &mapping.action {
            ButtonAction::Macro { id } => {
                macro_trigger_btn.insert(*id, idx);
                [32, 255, 255]
            }
            ButtonAction::Disabled
            | ButtonAction::KeyboardKey { .. }
            | ButtonAction::MouseButton { .. } => [254, 255, 255],
            ButtonAction::Combo { .. } => {
                return Err(Error::Validation(
                    "combo button actions are not supported directly in the flash keymap; use an onboard macro instead"
                        .into(),
                ));
            }
            ButtonAction::Default | ButtonAction::GamepadButton { .. } => {
                let target = match &mapping.action {
                    ButtonAction::GamepadButton { button } => button_to_key_id(*button),
                    _ => idx,
                };
                match turbo {
                    Some(t) => {
                        let kind = match t.mode {
                            TurboMode::Hold => 1,
                            TurboMode::Toggle => 2,
                        };
                        [target, kind, t.rate_hz]
                    }
                    None if target == idx => [255, 255, 255],
                    None => [target, 0, 0],
                }
            }
        };
        dst[base..base + 3].copy_from_slice(&entry);
    }

    Ok(())
}

fn decode_key_mappings(
    src: &[u8],
    macros: &MacrosConfig,
    macro_raw: &[u8],
) -> ButtonsConfig {
    let mut macro_btn_to_id: Vec<(u8, u8)> = Vec::new();
    let macro_count = macro_raw[0] as usize;
    if (1..=5).contains(&macro_count) {
        for i in 0..macro_count {
            let start = 6 + (macro_raw[1 + i] as usize) * 4;
            if start < macro_raw.len() {
                let trigger_btn = macro_raw[start];
                if let Some(def) = macros.definitions.get(i) {
                    macro_btn_to_id.push((trigger_btn, def.id));
                }
            }
        }
    }

    let mut mappings = Vec::new();
    for idx in 0..32u8 {
        let Some(physical) = key_id_to_button(idx) else {
            continue;
        };
        let base = (idx as usize) * 3;
        let target = src[base];
        // Turbo only when the type byte is Press (1) / Click (2) with a real frequency;
        // `[FF, FF, FF]` (self) and `[FF, 0, 0]` (factory) are plain mappings.
        let turbo = match (src[base + 1], src[base + 2]) {
            (kind @ (1 | 2), rate @ 1..=254) => Some(TurboConfig {
                enabled: true,
                rate_hz: rate,
                mode: if kind == 2 {
                    TurboMode::Toggle
                } else {
                    TurboMode::Hold
                },
            }),
            _ => None,
        };

        if target == 32 {
            let macro_id = macro_btn_to_id
                .iter()
                .find(|(btn, _)| *btn == idx)
                .map(|(_, id)| *id)
                .or_else(|| macros.definitions.first().map(|m| m.id));
            if let Some(id) = macro_id {
                mappings.push(ButtonMapping {
                    physical,
                    action: ButtonAction::Macro { id },
                    turbo: None,
                });
            }
        } else if target == 254 {
            mappings.push(ButtonMapping {
                physical,
                action: ButtonAction::Disabled,
                turbo,
            });
        } else if target == 255 || target >= 32 || target == idx {
            if let Some(turbo) = turbo {
                mappings.push(ButtonMapping {
                    physical,
                    action: ButtonAction::Default,
                    turbo: Some(turbo),
                });
            }
        } else if let Some(dest) = key_id_to_button(target) {
            mappings.push(ButtonMapping {
                physical,
                action: ButtonAction::GamepadButton { button: dest },
                turbo,
            });
        }
    }

    ButtonsConfig { mappings }
}

fn pct_to_u8_255(pct: u8) -> u8 {
    (((pct.min(100) as u16) * 255 + 50) / 100) as u8
}

fn u8_255_to_pct(v: u8) -> u8 {
    (((v as u16) * 100 + 127) / 255).min(100) as u8
}

fn encode_stick(stick: &StickConfig, base_dst: &mut [u8], extra_dst: &mut [u8]) {
    let p0 = stick.curve.get(1).copied().unwrap_or(CurvePoint { x: 35, y: 35 });
    let p1 = stick.curve.get(2).copied().unwrap_or(CurvePoint { x: 70, y: 70 });

    // base_dst[0] (`SensitivityType`: Default/Quick/Slow/Custom) is kept as read.
    base_dst[1] = pct_to_hw(stick.inner_deadzone);
    base_dst[2] = pct_to_hw(p0.x).max(base_dst[1]);
    base_dst[3] = pct_to_hw(p0.y);
    base_dst[4] = pct_to_hw(p1.x).max(base_dst[2]);
    base_dst[5] = pct_to_hw(p1.y).max(base_dst[3]);
    base_dst[6] = pct_to_hw(stick.outer_deadzone);

    extra_dst[0] = 0;
    if extra_dst[1] == 0xFF {
        extra_dst[1..10].copy_from_slice(&[50, 62, 75, 87, 100, 112, 125, 137, 150]);
    }
    extra_dst[10] = match stick.circularity {
        CircularityMode::Radial => 0,
        CircularityMode::Square => 2,
    };
    extra_dst[11] = pct_to_hw(100u8.saturating_sub(stick.outer_deadzone));
}

fn decode_stick(base_src: &[u8], extra_src: &[u8]) -> StickConfig {
    let zero_pct = hw_to_pct(base_src[1]).min(50);
    let end_pct = hw_to_pct(base_src[6]).clamp(50, 100);
    let edge_outer = hw_to_pct(extra_src[11]);
    let outer_deadzone = if extra_src[11] == 0xFF {
        end_pct.max(zero_pct + 1).clamp(50, 100)
    } else {
        100u8.saturating_sub(edge_outer).max(zero_pct + 1).clamp(50, 100)
    };
    let inner_deadzone = zero_pct.min(outer_deadzone - 1);

    let p0_x = hw_to_pct(base_src[2]);
    let p0_y = hw_to_pct(base_src[3]);
    let p1_x = hw_to_pct(base_src[4]).max(p0_x);
    let p1_y = hw_to_pct(base_src[5]).max(p0_y);

    let circularity = if extra_src[10] == 2 {
        CircularityMode::Square
    } else {
        CircularityMode::Radial
    };

    StickConfig {
        inner_deadzone,
        outer_deadzone,
        anti_deadzone: 0,
        center_sensitivity: 100,
        circularity,
        invert_x: false,
        invert_y: false,
        curve: vec![
            CurvePoint { x: 0, y: 0 },
            CurvePoint { x: p0_x, y: p0_y },
            CurvePoint { x: p1_x, y: p1_y },
            CurvePoint {
                x: end_pct.max(p1_x),
                y: 100,
            },
        ],
    }
}

fn encode_trigger_curve(trig: &TriggerConfig, dst: &mut [u8]) {
    let (p0, p1) = if trig.curve.len() == 3 {
        (trig.curve[1], trig.curve[1])
    } else {
        (
            trig.curve.get(1).copied().unwrap_or(CurvePoint { x: 35, y: 35 }),
            trig.curve.get(2).copied().unwrap_or(CurvePoint { x: 70, y: 70 }),
        )
    };
    // dst[0] (curve Type) is kept as read, as Space Station does.
    dst[1] = pct_to_u8_255(trig.inner_deadzone);
    dst[2] = pct_to_u8_255(p0.x).max(dst[1]);
    dst[3] = pct_to_u8_255(p0.y);
    dst[4] = pct_to_u8_255(p1.x).max(dst[2]);
    dst[5] = pct_to_u8_255(p1.y).max(dst[3]);
    dst[6] = pct_to_u8_255(trig.outer_deadzone);
}

/// Trigger vibration motors [154..183] (Vader 4 Pro impulse triggers). Like Space Station's
/// `SaveTriggerVibrationConfig`, only the main switch and the linear-motor scale bytes are
/// written; the type and micro-motor bytes are kept as read. Apex 4 never uses this block.
fn encode_trigger_motors(rumble: &RumbleConfig, dst: &mut [u8]) {
    let any_on = rumble.trigger_left > 0 || rumble.trigger_right > 0;
    dst[0] = u8::from(!any_on);
    dst[6] = rumble.trigger_left;
    dst[20] = rumble.trigger_right;
}

/// Writes one force-trigger block (20 bytes) the way `SaveTriggerAdapterConfig` does:
/// `[mode, vib_flag, filter, scale, bind_param[5], mixed_border, param[10]]`. Filter, scale,
/// bind params (except in Vibration mode), MixedBorder and `param[5..10]` are kept as read.
fn encode_force_feedback(ff: &ForceFeedback, dst: &mut [u8]) {
    dst[0] = ff.wire_mode();
    dst[1] = if matches!(ff, ForceFeedback::Vibration { .. }) { 2 } else { 0 };
    let params: [u8; 5] = match *ff {
        ForceFeedback::Normal => [0, 0, 0, 0, 0],
        ForceFeedback::Race { start, resistance } => [start, resistance, 0, 0, 0],
        ForceFeedback::Sniper {
            start,
            press_level,
            vibration_level,
            vibration_frequency,
            match_start,
        } => [start, press_level, vibration_level, vibration_frequency, match_start],
        ForceFeedback::Recoil {
            start,
            end,
            resistance,
            match_start,
        } => [start, end, resistance, 0, match_start],
        ForceFeedback::Lock { start } => [start, 255, 1, 0, 0],
        ForceFeedback::Vibration { stroke, frequency } => {
            dst[4..9].copy_from_slice(&[stroke, 1, 1, frequency, 0]);
            [stroke, frequency, 1, 90, 0]
        }
    };
    dst[10..15].copy_from_slice(&params);
}

fn decode_force_feedback(src: &[u8]) -> ForceFeedback {
    let p = &src[10..15];
    match src[0] {
        1 => ForceFeedback::Race {
            start: p[0],
            resistance: p[1],
        },
        2 => ForceFeedback::Sniper {
            start: p[0],
            press_level: p[1],
            vibration_level: p[2],
            vibration_frequency: p[3],
            match_start: p[4],
        },
        3 => ForceFeedback::Recoil {
            start: p[0],
            end: p[1],
            resistance: p[2],
            match_start: p[4],
        },
        4 => ForceFeedback::Lock { start: p[0] },
        5 => ForceFeedback::Vibration {
            stroke: p[0],
            frequency: p[1],
        },
        _ => ForceFeedback::Normal,
    }
}

fn decode_trigger(curve_src: &[u8], force_src: &[u8]) -> TriggerConfig {
    let inner_deadzone = u8_255_to_pct(curve_src[1]).min(99);
    let outer_deadzone = u8_255_to_pct(curve_src[6]).max(inner_deadzone + 1).clamp(1, 100);
    let p0 = CurvePoint {
        x: u8_255_to_pct(curve_src[2]),
        y: u8_255_to_pct(curve_src[3]),
    };
    let p1 = CurvePoint {
        x: u8_255_to_pct(curve_src[4]).clamp(p0.x, 100),
        y: u8_255_to_pct(curve_src[5]).max(p0.y),
    };
    let curve = if p0 == (CurvePoint { x: 0, y: 0 }) && p1 == (CurvePoint { x: 100, y: 100 }) {
        vec![
            CurvePoint { x: 0, y: 0 },
            CurvePoint { x: 50, y: 50 },
            CurvePoint { x: 100, y: 100 },
        ]
    } else if p0 == p1 {
        vec![CurvePoint { x: 0, y: 0 }, p0, CurvePoint { x: 100, y: 100 }]
    } else {
        vec![
            CurvePoint { x: 0, y: 0 },
            p0,
            p1,
            CurvePoint { x: 100, y: 100 },
        ]
    };

    TriggerConfig {
        inner_deadzone,
        outer_deadzone,
        curve,
        force_feedback: decode_force_feedback(force_src),
    }
}

fn sens_to_hw(s: u8) -> u8 {
    (((s.clamp(1, 200) as u16) * 127 + 100) / 200)
        .clamp(1, 127) as u8
}

fn hw_to_sens(hw: u8) -> u8 {
    ((hw.clamp(1, 127) as u16 * 200) / 127).clamp(1, 200) as u8
}

/// Motion mapping [137..145]:
/// `[MapType, EnableKey0, EnableType, DeadZone, Sens, Sens, UseMode, EnableKey1]`.
/// `EnableKey1` (a second activation key) is kept as read.
fn encode_motion(gyro: &GyroConfig, dst: &mut [u8], curve_dst: &mut [u8]) {
    dst[0] = match gyro.output_mode {
        GyroOutputMode::Off => 0,
        GyroOutputMode::LeftStick => 1,
        GyroOutputMode::RightStick => 2,
        GyroOutputMode::Mouse => 3,
    };
    match gyro.activation {
        GyroActivation::AlwaysOn => {
            dst[1] = 255;
            dst[2] = 0;
        }
        GyroActivation::ToggleButton { button } => {
            dst[1] = button_to_key_id(button);
            dst[2] = 0;
        }
        GyroActivation::HoldButton { button } => {
            dst[1] = button_to_key_id(button);
            dst[2] = 1;
        }
    }
    dst[3] = gyro.deadzone;
    dst[4] = sens_to_hw(gyro.sensitivity_x);
    dst[5] = sens_to_hw(gyro.sensitivity_y);
    dst[6] = u8::from(gyro.racing_mode);

    let (p0, p1) = if gyro.curve.len() == 3 {
        (gyro.curve[1], gyro.curve[1])
    } else {
        (
            gyro.curve.get(1).copied().unwrap_or(CurvePoint { x: 50, y: 50 }),
            gyro.curve.get(2).copied().unwrap_or(CurvePoint { x: 50, y: 50 }),
        )
    };
    curve_dst[0] = pct_to_hw(gyro.curve.first().map_or(0, |p| p.x));
    curve_dst[1] = pct_to_hw(p0.x).max(curve_dst[0]);
    curve_dst[2] = pct_to_hw(p0.y);
    curve_dst[3] = pct_to_hw(p1.x).max(curve_dst[1]);
    curve_dst[4] = pct_to_hw(p1.y).max(curve_dst[2]);
    curve_dst[5] = pct_to_hw(gyro.curve.last().map_or(100, |p| p.x)).max(curve_dst[3]);
}

fn decode_motion(src: &[u8], curve_src: &[u8]) -> GyroConfig {
    let output_mode = match src[0] {
        1 => GyroOutputMode::LeftStick,
        2 => GyroOutputMode::RightStick,
        3 => GyroOutputMode::Mouse,
        _ => GyroOutputMode::Off,
    };
    let activation = if src[1] == 255 || src[1] >= 32 {
        GyroActivation::AlwaysOn
    } else if let Some(button) = key_id_to_button(src[1]) {
        if src[2] == 1 {
            GyroActivation::HoldButton { button }
        } else {
            GyroActivation::ToggleButton { button }
        }
    } else {
        GyroActivation::HoldButton {
            button: PhysicalButton::Lt,
        }
    };

    let curve = if curve_src.len() >= 6 && curve_src[5] <= 127 && curve_src[0] <= curve_src[1] {
        let start_x = hw_to_pct(curve_src[0]);
        let p0 = CurvePoint {
            x: hw_to_pct(curve_src[1]).clamp(start_x, 100),
            y: hw_to_pct(curve_src[2]),
        };
        let p1 = CurvePoint {
            x: hw_to_pct(curve_src[3]).clamp(p0.x, 100),
            y: hw_to_pct(curve_src[4]).max(p0.y),
        };
        let end = CurvePoint {
            x: hw_to_pct(curve_src[5]).clamp(p1.x, 100),
            y: 100,
        };
        if p0 == p1 {
            vec![
                CurvePoint {
                    x: start_x.min(p0.x),
                    y: 0,
                },
                p0,
                end,
            ]
        } else {
            vec![
                CurvePoint {
                    x: start_x.min(p0.x),
                    y: 0,
                },
                p0,
                p1,
                end,
            ]
        }
    } else {
        GyroConfig::default().curve
    };

    GyroConfig {
        output_mode,
        activation,
        sensitivity_x: hw_to_sens(if src[4] == 0 { 64 } else { src[4] }),
        sensitivity_y: hw_to_sens(if src[5] == 0 { 64 } else { src[5] }),
        deadzone: src[3].min(50),
        invert_x: false,
        invert_y: false,
        curve,
        racing_mode: src[6] == 1,
    }
}

/// Grip rumble [145..154] (`ParseVibrationConfigToArray`):
/// `[Main, L.Enable, L.Min, L.Max, L.Scale, R.Enable, R.Min, R.Max, R.Scale]`, where the
/// switches are `0` = on and `255` = off. Min/Max PWM bounds are kept as read.
fn encode_rumble_motors(rumble: &RumbleConfig, dst: &mut [u8]) {
    let switch = |on: bool| if on { 0 } else { 255 };
    dst[0] = switch(rumble.grip_left > 0 || rumble.grip_right > 0);
    dst[1] = switch(rumble.grip_left > 0);
    dst[4] = rumble.grip_left;
    dst[5] = switch(rumble.grip_right > 0);
    dst[8] = rumble.grip_right;
}

fn decode_rumble(motor_src: &[u8], trig_motor_src: &[u8]) -> RumbleConfig {
    let grip_main_off = motor_src[0] != 0;
    let grip_left = if grip_main_off || motor_src[1] != 0 {
        0
    } else {
        motor_src[4].min(100)
    };
    let grip_right = if grip_main_off || motor_src[5] != 0 {
        0
    } else {
        motor_src[8].min(100)
    };
    let trig_off = trig_motor_src[0] != 0;
    let trigger_left = if trig_off {
        0
    } else {
        trig_motor_src[6].min(100)
    };
    let trigger_right = if trig_off {
        0
    } else {
        trig_motor_src[20].min(100)
    };

    RumbleConfig {
        grip_left,
        grip_right,
        trigger_left,
        trigger_right,
    }
}

fn led_mode_to_wire(mode: LedMode) -> u8 {
    match mode {
        LedMode::Rainbow => 1,
        LedMode::Breathing => 2,
        LedMode::Reactive => 4,
        LedMode::Static => 5,
        LedMode::Off => 6,
    }
}

fn wire_to_led_mode(mode: u8) -> LedMode {
    match mode {
        1 | 3 => LedMode::Rainbow,
        2 => LedMode::Breathing,
        4 => LedMode::Reactive,
        6 => LedMode::Off,
        _ => LedMode::Static,
    }
}

fn encode_legacy_led(lighting: &LightingConfig, dst: &mut [u8]) {
    dst[0] = 32;
    dst[1] = led_mode_to_wire(lighting.mode);
    dst[2] = lighting.speed;
    dst[3] = lighting.brightness;
    dst[4] = lighting.color.r;
    dst[5] = lighting.color.g;
    dst[6] = lighting.color.b;
    dst[7] = lighting.color.r;
    dst[8] = lighting.color.g;
    dst[9] = lighting.color.b;
}

fn decode_legacy_led(src: &[u8]) -> LightingConfig {
    LightingConfig {
        mode: wire_to_led_mode(src[1]),
        speed: src[2].min(100),
        brightness: src[3].min(100),
        color: RgbColor {
            r: src[4],
            g: src[5],
            b: src[6],
        },
    }
}

fn encode_new_led(lighting: &LightingConfig, dst: &mut [u8], preserve_hdr: bool) {
    if !preserve_hdr {
        dst[0] = 0;
        dst[1] = 2;
        dst[2] = 0; // Type
        dst[3] = 0; // Loop_start
        dst[4] = 5; // Loop_end
        dst[7] = 5; // Rgb_num
        dst[9..20].fill(0xFF);
    }
    dst[5] = lighting.speed;
    dst[6] = lighting.brightness;
    dst[8] = led_mode_to_wire(lighting.mode);

    // Mirrors Space Station's `ControllerDataMapper.ConvertLedConfigToBean`:
    // - `Close` (off) paints every active LED black with LoopEnd 0 and LoopTime 1. Mode 6
    //   alone is not enough: the controller keeps showing the stored colours.
    // - `On` (static) also uses LoopEnd 0.
    // - Only the first `RgbNum` units of each group are real LEDs; the rest are left as-is.
    let color = match lighting.mode {
        LedMode::Off => {
            dst[2] = 0; // ClickFeedback
            dst[4] = 0; // LoopEnd
            dst[5] = 1; // LoopTime
            RgbColor { r: 0, g: 0, b: 0 }
        }
        LedMode::Static => {
            dst[4] = 0;
            lighting.color
        }
        _ => lighting.color,
    };
    let units = usize::from(dst[7]).clamp(1, 10);
    for group in 0..16 {
        for unit in 0..units {
            let off = 20 + (group * 10 + unit) * 3;
            dst[off] = color.r;
            dst[off + 1] = color.g;
            dst[off + 2] = color.b;
        }
    }
}

fn decode_new_led(src: &[u8]) -> LightingConfig {
    LightingConfig {
        mode: wire_to_led_mode(src[8]),
        speed: src[5].min(100),
        brightness: src[6].min(100),
        color: RgbColor {
            r: src[20],
            g: src[21],
            b: src[22],
        },
    }
}

fn encode_macros(
    macros: &MacrosConfig,
    macro_trigger_btn: &std::collections::HashMap<u8, u8>,
    dst: &mut [u8],
    repeat_dst: &mut [u8],
) -> Result<()> {
    dst.fill(0xFF);
    repeat_dst.fill(0xFF);

    let count = macros.definitions.len();
    if count > 5 {
        return Err(Error::Validation(format!(
            "onboard flash supports at most 5 macros; profile defines {count}"
        )));
    }
    if count == 0 {
        dst[0] = 0;
        dst[1..6].fill(0);
        return Ok(());
    }

    // Flatten each macro into (timestamp_ticks, key_id, event) actions. As in Space Station's
    // `ParseMacroConfigToArray`, the timestamp is a running total (`t += duration / 10 ms`).
    let mut encoded_macros: Vec<(u8, u8, Vec<(u16, u8, u8)>)> = Vec::with_capacity(count);
    let mut total_actions = 0usize;
    for (idx, def) in macros.definitions.iter().enumerate() {
        let mut steps = Vec::new();
        let mut elapsed_ms: u32 = 0;
        for step in &def.steps {
            let (button, event) = match step {
                MacroStep::WaitMs { ms } => {
                    elapsed_ms = elapsed_ms.saturating_add(*ms);
                    continue;
                }
                MacroStep::Press { button } => (button, 1),
                MacroStep::Release { button } => (button, 0),
            };
            let ticks = (elapsed_ms + MACRO_TICK_MS / 2) / MACRO_TICK_MS;
            if ticks > u32::from(u16::MAX) {
                return Err(Error::Validation(format!(
                    "macro {} is longer than {} ms",
                    def.id,
                    u32::from(u16::MAX) * MACRO_TICK_MS
                )));
            }
            steps.push((ticks as u16, button_to_key_id(*button), event));
        }
        total_actions += steps.len();
        let trigger_btn = macro_trigger_btn.get(&def.id).copied().unwrap_or(255);
        // `MacroEnableType`: None 0, Once 1, Press 2 (repeat while held), Click 3 (toggle)
        let trigger_type = match def.trigger_mode {
            MacroTriggerMode::Once => 1,
            MacroTriggerMode::HoldLoop => 2,
            MacroTriggerMode::ToggleLoop => 3,
        };
        encoded_macros.push((trigger_btn, trigger_type, steps));
        repeat_dst[idx] = 3;
    }
    if total_actions > MAX_MACRO_ACTIONS {
        return Err(Error::Validation(format!(
            "macros contain {total_actions} press/release actions; the controller allows at most {MAX_MACRO_ACTIONS} in total"
        )));
    }

    dst[0] = count as u8;
    dst[1..6].fill(0);
    let mut unit_offset = 0usize;
    for i in 0..count {
        if i != count - 1 {
            unit_offset += encoded_macros[i].2.len() + 1;
            if unit_offset > u8::MAX as usize {
                return Err(Error::Validation(
                    "macro step offset exceeds V3.1 single-byte offset limit (255 records)".into(),
                ));
            }
            dst[2 + i] = unit_offset as u8;
        }
    }

    let mut pos = 6usize;
    for (trigger_btn, trigger_type, steps) in &encoded_macros {
        let needed = 4 + steps.len() * 4;
        if pos + needed > dst.len() {
            return Err(Error::Validation(
                "total macro payload exceeds 538-byte V3.1 flash buffer".into(),
            ));
        }
        let count_le = (steps.len() as u16).to_le_bytes();
        dst[pos] = *trigger_btn;
        dst[pos + 1] = count_le[0];
        dst[pos + 2] = count_le[1];
        dst[pos + 3] = *trigger_type;
        pos += 4;
        for &(ticks, key_id, state) in steps {
            let t = ticks.to_le_bytes();
            dst[pos] = t[0];
            dst[pos + 1] = t[1];
            dst[pos + 2] = key_id;
            dst[pos + 3] = state;
            pos += 4;
        }
    }

    Ok(())
}

fn decode_macros(src: &[u8]) -> MacrosConfig {
    let count = src[0] as usize;
    if !(1..=5).contains(&count) {
        return MacrosConfig::default();
    }

    let mut definitions = Vec::new();
    for i in 0..count {
        let start = 6 + (src[1 + i] as usize) * 4;
        if start + 4 > src.len() {
            continue;
        }
        let step_count_declared = usize::from(u16::from_le_bytes([src[start + 1], src[start + 2]]));
        let max_end = if i + 1 < count {
            (6 + (src[2 + i] as usize) * 4).min(src.len())
        } else {
            src.len()
        };
        let available_steps = max_end.saturating_sub(start + 4) / 4;
        let step_count = step_count_declared.min(available_steps);
        if step_count == 0 {
            continue;
        }

        let trigger_mode = match src[start + 3] {
            2 => MacroTriggerMode::HoldLoop,
            3 => MacroTriggerMode::ToggleLoop,
            _ => MacroTriggerMode::Once,
        };

        let mut steps = Vec::new();
        let mut prev_ticks: u32 = 0;
        for s in 0..step_count {
            let p = start + 4 + s * 4;
            let ticks = u32::from(u16::from_le_bytes([src[p], src[p + 1]]));
            let ms = ticks.saturating_sub(prev_ticks) * MACRO_TICK_MS;
            prev_ticks = prev_ticks.max(ticks);
            if ms > 0 {
                steps.push(MacroStep::WaitMs {
                    ms: ms.min(60_000),
                });
            }
            if let Some(button) = key_id_to_button(src[p + 2]) {
                if src[p + 3] == 0 {
                    steps.push(MacroStep::Release { button });
                } else {
                    steps.push(MacroStep::Press { button });
                }
            }
        }

        if !steps.is_empty() {
            let id = (definitions.len() + 1) as u8;
            definitions.push(MacroDefinition {
                id,
                name: format!("Macro {id}"),
                trigger_mode,
                steps,
            });
        }
    }

    MacrosConfig { definitions }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_profile_roundtrips_cleanly() {
        let codec = Vader4Codec;
        let profile = Profile::default();
        let raw = codec.encode_profile(&profile).expect("encode default");
        assert_eq!(raw.bytes.len(), V31_CONFIG_READ_LEN);
        assert_eq!(raw.led_bytes.as_ref().map(Vec::len), Some(NEW_LED_LEN));

        let decoded = codec.decode_profile(&raw).expect("decode default");
        assert_eq!(decoded, profile);
    }

    #[test]
    fn example_default_profile_roundtrips_with_host_emulation_warnings() {
        let toml_text = include_str!("../../../../examples/default-profile.toml");
        let profile = crate::profile::from_toml(toml_text).expect("parse example profile");
        let warnings = Vader4Codec::host_emulation_warnings(&profile);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("KEY:F12"));

        let codec = Vader4Codec;
        let raw = codec.encode_profile(&profile).expect("encode example");
        let decoded = codec.decode_profile(&raw).expect("decode example");

        // Name truncates to the 10 UTF-16 units the controller stores
        assert_eq!(decoded.name, "Default Co");
        assert!(decoded.buttons.mappings.iter().any(|m| {
            m.physical == PhysicalButton::M1
                && m.action == ButtonAction::GamepadButton {
                    button: PhysicalButton::A,
                }
        }));
        assert!(decoded.buttons.mappings.iter().any(|m| {
            m.physical == PhysicalButton::Z && m.action == ButtonAction::Macro { id: 1 }
        }));
        assert_eq!(
            decoded.triggers.right.force_feedback,
            ForceFeedback::Race {
                start: 0,
                resistance: 30
            }
        );
        assert_eq!(decoded.macros.definitions.len(), 1);
        // WaitMs(45) rounds to 5 ticks * 10ms = 50ms
        assert_eq!(
            decoded.macros.definitions[0].steps,
            vec![
                MacroStep::Press {
                    button: PhysicalButton::X
                },
                MacroStep::WaitMs { ms: 50 },
                MacroStep::Release {
                    button: PhysicalButton::X
                },
            ]
        );
    }

    #[test]
    fn custom_profile_exercising_all_six_categories_roundtrips() {
        let profile = Profile {
            schema_version: 1,
            name: "FPSPro1".into(),
            basic: BasicConfig::default(),
            buttons: ButtonsConfig {
                mappings: vec![
                    ButtonMapping {
                        physical: PhysicalButton::M1,
                        action: ButtonAction::GamepadButton {
                            button: PhysicalButton::Rs,
                        },
                        turbo: Some(TurboConfig {
                            enabled: true,
                            rate_hz: 15,
                            mode: TurboMode::Toggle,
                        }),
                    },
                    ButtonMapping {
                        physical: PhysicalButton::M2,
                        action: ButtonAction::Disabled,
                        turbo: None,
                    },
                    ButtonMapping {
                        physical: PhysicalButton::M3,
                        action: ButtonAction::Macro { id: 1 },
                        turbo: None,
                    },
                    ButtonMapping {
                        physical: PhysicalButton::M4,
                        action: ButtonAction::Macro { id: 2 },
                        turbo: None,
                    },
                ],
            },
            sticks: SticksConfig {
                left: StickConfig {
                    inner_deadzone: 5,
                    outer_deadzone: 95,
                    anti_deadzone: 8,
                    circularity: CircularityMode::Square,
                    curve: vec![
                        CurvePoint { x: 0, y: 0 },
                        CurvePoint { x: 30, y: 40 },
                        CurvePoint { x: 70, y: 80 },
                        CurvePoint { x: 95, y: 100 },
                    ],
                    ..StickConfig::default()
                },
                right: StickConfig::default(),
            },
            triggers: TriggersConfig {
                left: TriggerConfig {
                    force_feedback: ForceFeedback::Sniper {
                        start: 0,
                        press_level: 1,
                        vibration_level: 50,
                        vibration_frequency: 15,
                        match_start: 1,
                    },
                    ..TriggerConfig::default()
                },
                right: TriggerConfig {
                    force_feedback: ForceFeedback::Recoil {
                        start: 50,
                        end: 30,
                        resistance: 1,
                        match_start: 1,
                    },
                    curve: vec![
                        CurvePoint { x: 0, y: 0 },
                        CurvePoint { x: 25, y: 45 },
                        CurvePoint { x: 70, y: 85 },
                        CurvePoint { x: 100, y: 100 },
                    ],
                    ..TriggerConfig::default()
                },
            },
            macros: MacrosConfig {
                definitions: vec![
                    MacroDefinition {
                        id: 1,
                        name: "Macro 1".into(),
                        trigger_mode: MacroTriggerMode::HoldLoop,
                        steps: vec![
                            MacroStep::Press {
                                button: PhysicalButton::A,
                            },
                            MacroStep::WaitMs { ms: 80 },
                            MacroStep::Release {
                                button: PhysicalButton::A,
                            },
                        ],
                    },
                    MacroDefinition {
                        id: 2,
                        name: "Macro 2".into(),
                        trigger_mode: MacroTriggerMode::ToggleLoop,
                        steps: vec![
                            MacroStep::Press {
                                button: PhysicalButton::Rb,
                            },
                            MacroStep::WaitMs { ms: 120 },
                            MacroStep::Release {
                                button: PhysicalButton::Rb,
                            },
                        ],
                    },
                ],
            },
            gyro: GyroConfig {
                output_mode: GyroOutputMode::RightStick,
                activation: GyroActivation::HoldButton {
                    button: PhysicalButton::Lt,
                },
                sensitivity_x: 120,
                sensitivity_y: 90,
                deadzone: 4,
                invert_x: false,
                invert_y: false,
                curve: vec![
                    CurvePoint { x: 0, y: 0 },
                    CurvePoint { x: 40, y: 55 },
                    CurvePoint { x: 80, y: 90 },
                    CurvePoint { x: 100, y: 100 },
                ],
                racing_mode: true,
            },
            lighting: LightingConfig {
                mode: LedMode::Breathing,
                brightness: 80,
                speed: 35,
                color: RgbColor {
                    r: 255,
                    g: 64,
                    b: 16,
                },
            },
            rumble: RumbleConfig {
                grip_left: 55,
                grip_right: 45,
                trigger_left: 60,
                trigger_right: 75,
            },
        };

        let codec = Vader4Codec;
        let raw = codec.encode_profile(&profile).expect("encode custom");
        let decoded = codec.decode_profile(&raw).expect("decode custom");

        assert_eq!(decoded.name, "FPSPro1");
        assert_eq!(decoded.buttons.mappings.len(), 4);
        assert_eq!(decoded.sticks.left.inner_deadzone, 5);
        assert_eq!(decoded.sticks.left.outer_deadzone, 95);
        assert_eq!(decoded.sticks.left.anti_deadzone, 0);
        assert_eq!(decoded.sticks.left.circularity, CircularityMode::Square);
        assert_eq!(decoded.buttons, profile.buttons);
        assert_eq!(
            decoded.triggers.left.force_feedback,
            profile.triggers.left.force_feedback
        );
        assert_eq!(
            decoded.triggers.right.force_feedback,
            profile.triggers.right.force_feedback
        );
        assert!(decoded.gyro.racing_mode);
        assert_eq!(decoded.macros.definitions, profile.macros.definitions);
        assert_eq!(decoded.gyro.output_mode, GyroOutputMode::RightStick);
        assert_eq!(
            decoded.gyro.activation,
            GyroActivation::HoldButton {
                button: PhysicalButton::Lt
            }
        );
        assert!((decoded.gyro.sensitivity_x as i16 - 120).abs() <= 2);
        assert!((decoded.gyro.sensitivity_y as i16 - 90).abs() <= 2);
        assert_eq!(decoded.lighting, profile.lighting);
        assert_eq!(decoded.rumble, profile.rumble);
    }

    /// Builds a V3.0 (Apex 4) 790-byte slot from the default encoding, with the header
    /// bytes observed on live Apex 4 hardware (`[0, 3, 77]`).
    fn apex4_v30_base() -> RawFlashBlob {
        let full = Vader4Codec
            .encode_profile(&Profile::default())
            .expect("encode default");
        let mut bytes = full.bytes[..V30_CONFIG_LEN].to_vec();
        bytes[0..3].copy_from_slice(&[0, 3, 77]);
        RawFlashBlob::with_led(bytes, full.led_bytes.expect("led"))
    }

    #[test]
    fn v30_apex4_slot_decodes_and_reencodes_at_790_bytes() {
        let codec = Vader4Codec;
        let base = apex4_v30_base();
        assert!(base.is_v30());

        let decoded = codec.decode_profile(&base).expect("decode V3.0 slot");
        assert_eq!(decoded.buttons, Profile::default().buttons);

        let mut edited = decoded.clone();
        edited.name = "Apex".into();
        let updated = codec
            .encode_profile_onto(&edited, Some(&base))
            .expect("encode onto V3.0 base");
        assert_eq!(updated.bytes.len(), V30_CONFIG_LEN);
        assert_eq!(&updated.bytes[0..3], &[0, 3, 77]);
        assert_eq!(codec.decode_profile(&updated).expect("re-decode").name, "Apex");
    }

    /// Live Apex 4 factory "racing" slot (790 B config + 500 B LED), which uses trigger
    /// mode 3, per-LED colours and explicit M1–M4 self-mappings the model does not represent.
    fn apex4_racing_slot() -> RawFlashBlob {
        let hex: String = include_str!("testdata/apex4_slot4_racing.hex")
            .lines()
            .filter(|l| !l.starts_with('#'))
            .collect();
        let bytes: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).expect("hex"))
            .collect();
        RawFlashBlob::from_archive_bytes(&bytes).expect("archive")
    }

    fn changed_offsets(a: &[u8], b: &[u8]) -> Vec<usize> {
        assert_eq!(a.len(), b.len());
        (0..a.len()).filter(|&i| a[i] != b[i]).collect()
    }

    #[test]
    fn unchanged_profile_reencodes_byte_identical() {
        let codec = Vader4Codec;
        let base = apex4_racing_slot();
        let profile = codec.decode_profile(&base).expect("decode");
        let out = codec.encode_profile_onto(&profile, Some(&base)).expect("encode");
        assert_eq!(out, base);
    }

    #[test]
    fn rename_only_touches_name_bytes() {
        let codec = Vader4Codec;
        let base = apex4_racing_slot();
        let mut profile = codec.decode_profile(&base).expect("decode");
        profile.name = "ApexTest".into();
        let out = codec.encode_profile_onto(&profile, Some(&base)).expect("encode");

        let changed = changed_offsets(&base.bytes, &out.bytes);
        assert!(!changed.is_empty());
        assert!(changed.iter().all(|i| (770..786).contains(i)), "{changed:?}");
        assert_eq!(out.led_bytes, base.led_bytes);
    }

    #[test]
    fn lights_off_only_touches_new_led_block() {
        let codec = Vader4Codec;
        let base = apex4_racing_slot();
        let mut profile = codec.decode_profile(&base).expect("decode");
        profile.lighting.mode = LedMode::Off;
        let out = codec.encode_profile_onto(&profile, Some(&base)).expect("encode");

        // Config bytes (including the legacy LED block [3..13]) stay untouched.
        assert_eq!(out.bytes, base.bytes);

        // Byte pattern Space Station writes for `Close`, verified to turn an Apex 4's lights off.
        let led = out.led_bytes.as_ref().expect("led");
        let base_led = base.led_bytes.as_ref().expect("base led");
        assert_eq!(led[8], 6, "LedMode = Close");
        assert_eq!(led[4], 0, "LoopEnd");
        assert_eq!(led[5], 1, "LoopTime");
        let rgb_num = usize::from(led[7]);
        for group in 0..16 {
            for unit in 0..10 {
                let off = 20 + (group * 10 + unit) * 3;
                if unit < rgb_num {
                    assert_eq!(&led[off..off + 3], &[0, 0, 0], "group {group} unit {unit}");
                } else {
                    assert_eq!(&led[off..off + 3], &base_led[off..off + 3], "unused unit kept");
                }
            }
        }

        // Re-encoding the decoded result is stable.
        let decoded = codec.decode_profile(&out).expect("decode off");
        assert_eq!(decoded.lighting.mode, LedMode::Off);
        assert_eq!(codec.encode_profile_onto(&decoded, Some(&out)).expect("re-encode"), out);
    }

    #[test]
    fn apex4_racing_slot_decodes_vendor_semantics() {
        let profile = Vader4Codec.decode_profile(&apex4_racing_slot()).expect("decode");
        assert_eq!(
            profile.triggers.left.force_feedback,
            ForceFeedback::Recoil {
                start: 50,
                end: 30,
                resistance: 1,
                match_start: 1
            }
        );
        assert_eq!(
            profile.triggers.right.force_feedback,
            ForceFeedback::Sniper {
                start: 0,
                press_level: 1,
                vibration_level: 50,
                vibration_frequency: 15,
                match_start: 1
            }
        );
        // Factory keymap: only C -> L3 and Z -> R3; no phantom turbo on untouched keys.
        assert!(profile.buttons.mappings.iter().all(|m| m.turbo.is_none()));
        assert_eq!(profile.buttons.mappings.len(), 2);
        // Factory grip rumble [0,0,60,160,60,0,80,160,60]
        assert_eq!((profile.rumble.grip_left, profile.rumble.grip_right), (60, 60));
        // Factory gyro: toggle on LT, FPS mode
        assert!(!profile.gyro.racing_mode);
        assert_eq!(
            profile.gyro.activation,
            GyroActivation::ToggleButton {
                button: PhysicalButton::Lt
            }
        );
    }

    #[test]
    fn force_feedback_change_only_touches_mode_and_params() {
        let codec = Vader4Codec;
        let base = apex4_racing_slot();
        let mut profile = codec.decode_profile(&base).expect("decode");
        profile.triggers.left.force_feedback = ForceFeedback::Race {
            start: 10,
            resistance: 40,
        };
        let out = codec.encode_profile_onto(&profile, Some(&base)).expect("encode");
        let changed = changed_offsets(&base.bytes, &out.bytes);
        assert!(
            changed.iter().all(|&i| i == 185 || (195..200).contains(&i)),
            "{changed:?}"
        );
        assert_eq!(out.bytes[185], 1, "AdapterTriggerType.Race");
        assert_eq!(&out.bytes[195..200], &[10, 40, 0, 0, 0]);
        // Bind settings (filter, scale, bind params) are kept as read.
        assert_eq!(&out.bytes[187..194], &base.bytes[187..194]);
    }

    #[test]
    fn vibration_force_feedback_writes_bind_params() {
        let mut dst = [0u8; 20];
        dst[2..9].copy_from_slice(&[10, 10, 100, 1, 255, 70, 0]);
        encode_force_feedback(
            &ForceFeedback::Vibration {
                stroke: 20,
                frequency: 30,
            },
            &mut dst,
        );
        assert_eq!(&dst[..4], &[5, 2, 10, 10]);
        assert_eq!(&dst[4..9], &[20, 1, 1, 30, 0]);
        assert_eq!(&dst[10..15], &[20, 30, 1, 90, 0]);
        assert_eq!(
            decode_force_feedback(&dst),
            ForceFeedback::Vibration {
                stroke: 20,
                frequency: 30
            }
        );
    }

    #[test]
    fn key_mapping_uses_vendor_byte_patterns() {
        let buttons = ButtonsConfig {
            mappings: vec![
                ButtonMapping {
                    physical: PhysicalButton::A,
                    action: ButtonAction::Default,
                    turbo: Some(TurboConfig {
                        enabled: true,
                        rate_hz: 12,
                        mode: TurboMode::Toggle,
                    }),
                },
                ButtonMapping {
                    physical: PhysicalButton::M1,
                    action: ButtonAction::GamepadButton {
                        button: PhysicalButton::B,
                    },
                    turbo: None,
                },
                ButtonMapping {
                    physical: PhysicalButton::M2,
                    action: ButtonAction::Macro { id: 1 },
                    turbo: None,
                },
                ButtonMapping {
                    physical: PhysicalButton::Menu,
                    action: ButtonAction::Disabled,
                    turbo: None,
                },
            ],
        };
        let mut dst = [0u8; 96];
        let mut macro_btn = std::collections::HashMap::new();
        encode_key_mappings(&buttons, &mut dst, &mut macro_btn).expect("encode");
        let key = |id: usize| &dst[id * 3..id * 3 + 3];
        assert_eq!(key(4), &[4, 2, 12], "A: turbo toggle on itself");
        assert_eq!(key(18), &[5, 0, 0], "M1 -> B");
        assert_eq!(key(19), &[32, 255, 255], "M2 -> macro");
        assert_eq!(key(24), &[254, 255, 255], "Menu suppressed");
        assert_eq!(key(5), &[255, 255, 255], "untouched B is self-mapped");
        assert_eq!(macro_btn.get(&1), Some(&19));
    }

    #[test]
    fn macro_timestamps_are_running_totals() {
        let macros = MacrosConfig {
            definitions: vec![MacroDefinition {
                id: 1,
                name: "Macro 1".into(),
                trigger_mode: MacroTriggerMode::HoldLoop,
                steps: vec![
                    MacroStep::Press {
                        button: PhysicalButton::A,
                    },
                    MacroStep::WaitMs { ms: 50 },
                    MacroStep::Release {
                        button: PhysicalButton::A,
                    },
                    MacroStep::WaitMs { ms: 30 },
                    MacroStep::Press {
                        button: PhysicalButton::B,
                    },
                    MacroStep::WaitMs { ms: 20 },
                    MacroStep::Release {
                        button: PhysicalButton::B,
                    },
                ],
            }],
        };
        let mut trigger = std::collections::HashMap::new();
        trigger.insert(1u8, 18u8);
        let mut dst = [0u8; 538];
        let mut repeat = [0u8; 10];
        encode_macros(&macros, &trigger, &mut dst, &mut repeat).expect("encode");
        // header [count, 0, offsets...], macro header [key, count lo, count hi, type]
        assert_eq!(&dst[..6], &[1, 0, 0, 0, 0, 0]);
        assert_eq!(&dst[6..10], &[18, 4, 0, 2], "MacroEnableType.Press = 2");
        let ticks: Vec<u16> = (0..4)
            .map(|s| u16::from_le_bytes([dst[10 + s * 4], dst[11 + s * 4]]))
            .collect();
        assert_eq!(ticks, vec![0, 5, 8, 10]);
        assert_eq!(decode_macros(&dst).definitions[0].steps, macros.definitions[0].steps);
    }

    #[test]
    fn macro_action_budget_is_enforced() {
        let step = MacroStep::Press {
            button: PhysicalButton::A,
        };
        let macros = MacrosConfig {
            definitions: vec![MacroDefinition {
                id: 1,
                name: "Too long".into(),
                trigger_mode: MacroTriggerMode::Once,
                steps: vec![step; MAX_MACRO_ACTIONS + 1],
            }],
        };
        let mut dst = [0u8; 538];
        let mut repeat = [0u8; 10];
        let res = encode_macros(&macros, &Default::default(), &mut dst, &mut repeat);
        assert!(res.is_err());
    }

    #[test]
    fn grip_rumble_off_uses_255_switches() {
        let mut dst = [0u8, 0, 60, 160, 60, 0, 80, 160, 60];
        let rumble = RumbleConfig {
            grip_left: 0,
            grip_right: 40,
            ..RumbleConfig::default()
        };
        encode_rumble_motors(&rumble, &mut dst);
        assert_eq!(dst, [0, 255, 60, 160, 0, 0, 80, 160, 40]);
        assert_eq!(decode_rumble(&dst, &[1u8; 29]).grip_left, 0);

        let off = RumbleConfig {
            grip_left: 0,
            grip_right: 0,
            ..RumbleConfig::default()
        };
        encode_rumble_motors(&off, &mut dst);
        assert_eq!((dst[0], dst[1], dst[5]), (255, 255, 255));
    }

    #[test]
    fn ten_character_names_roundtrip() {
        let codec = Vader4Codec;
        let base = apex4_racing_slot();
        let mut profile = codec.decode_profile(&base).expect("decode");
        profile.name = "Apex4Racer".into();
        let out = codec.encode_profile_onto(&profile, Some(&base)).expect("encode");
        assert_eq!(codec.decode_profile(&out).expect("decode").name, "Apex4Racer");
        let changed = changed_offsets(&base.bytes, &out.bytes);
        assert!(changed.iter().all(|i| (770..790).contains(i)), "{changed:?}");
    }

    #[test]
    fn remapping_one_button_only_touches_that_key() {
        let codec = Vader4Codec;
        let base = apex4_racing_slot();
        let mut profile = codec.decode_profile(&base).expect("decode");
        profile.buttons.mappings.retain(|m| m.physical != PhysicalButton::M1);
        profile.buttons.mappings.push(ButtonMapping {
            physical: PhysicalButton::M1,
            action: ButtonAction::GamepadButton {
                button: PhysicalButton::A,
            },
            turbo: None,
        });
        let out = codec.encode_profile_onto(&profile, Some(&base)).expect("encode");

        let m1 = 13 + 18 * 3;
        let changed = changed_offsets(&base.bytes, &out.bytes);
        assert!(changed.iter().all(|i| (m1..m1 + 3).contains(i)), "{changed:?}");
        assert_eq!(out.bytes[m1], 4, "M1 -> A (key id 4)");
    }

    #[test]
    fn v30_archive_roundtrips_through_file_format() {
        let base = apex4_v30_base();
        let archive = base.to_archive_bytes();
        assert_eq!(archive.len(), V30_CONFIG_LEN + NEW_LED_LEN);
        assert_eq!(RawFlashBlob::from_archive_bytes(&archive).expect("parse"), base);
    }

    #[test]
    fn encode_profile_onto_preserves_base_random_and_reserved_bytes() {
        let mut base_bytes = vec![0xAAu8; V31_CONFIG_READ_LEN];
        base_bytes[225] = 0x42;
        base_bytes[226] = 0x99;
        let mut base_led = vec![0x77u8; NEW_LED_LEN];
        base_led[12] = 0x55;

        let base = RawFlashBlob::with_led(base_bytes, base_led);
        let updated = Vader4Codec
            .encode_profile_onto(&Profile::default(), Some(&base))
            .expect("encode onto base");

        assert_eq!(updated.bytes[225], 0x42);
        assert_eq!(updated.bytes[226], 0x99);
        // LunpanMapping [183..185] is passed through like Space Station does
        assert_eq!(&updated.bytes[183..185], &[0xAA, 0xAA]);
    }

    #[test]
    fn codec_rejects_invalid_buffers_combos_and_excess_macros() {
        let codec = Vader4Codec;
        assert!(codec.decode_profile(&RawFlashBlob::new(vec![0u8; 100])).is_err());

        let mut combo_profile = Profile::default();
        combo_profile.buttons.mappings.push(ButtonMapping {
            physical: PhysicalButton::M1,
            action: ButtonAction::Combo {
                buttons: vec![PhysicalButton::A, PhysicalButton::B],
            },
            turbo: None,
        });
        assert!(codec.encode_profile(&combo_profile).is_err());

        let mut too_many_macros = Profile::default();
        for id in 1..=6u8 {
            too_many_macros.macros.definitions.push(MacroDefinition {
                id,
                name: format!("M{id}"),
                trigger_mode: MacroTriggerMode::Once,
                steps: vec![MacroStep::Press {
                    button: PhysicalButton::A,
                }],
            });
        }
        assert!(codec.encode_profile(&too_many_macros).is_err());
    }

    #[test]
    fn golden_live_vader4_slot_decodes_cleanly() {
        let mut cfg = vec![0xFFu8; V31_CONFIG_READ_LEN];
        cfg[0..3].copy_from_slice(&[1, 3, 83]);
        cfg[3..13].copy_from_slice(&[32, 4, 40, 160, 0, 0, 255, 0, 0, 0]);
        for i in 0..32 {
            cfg[13 + i * 3] = 255;
            cfg[13 + i * 3 + 1] = 1;
            cfg[13 + i * 3 + 2] = 0;
        }
        // Factory Slot 0: C -> LS (14), Z -> RS (15)
        cfg[13 + 16 * 3] = 14;
        cfg[13 + 17 * 3] = 15;
        cfg[109..116].copy_from_slice(&[0, 0, 63, 63, 127, 127, 127]);
        cfg[116..123].copy_from_slice(&[0, 0, 63, 63, 127, 127, 127]);
        cfg[123..130].copy_from_slice(&[0, 0, 0, 0, 255, 255, 255]);
        cfg[130..137].copy_from_slice(&[0, 0, 0, 0, 255, 255, 255]);
        cfg[137..145].copy_from_slice(&[0, 12, 0, 15, 25, 25, 0, 0]);
        cfg[145..154].copy_from_slice(&[0, 0, 94, 255, 50, 0, 125, 255, 50]);
        cfg[154..183].copy_from_slice(&[
            0, 1, 30, 80, 5, 1, 50, 0, 255, 40, 120, 5, 0, 50, 0, 1, 30, 80, 5, 1, 50, 0, 255, 40,
            120, 5, 0, 50, 0,
        ]);
        cfg[183..185].copy_from_slice(&[0, 0]);
        cfg[185..225].fill(0);
        cfg[185..189].copy_from_slice(&[0, 0, 10, 10]);
        cfg[205..209].copy_from_slice(&[0, 0, 10, 10]);
        cfg[225..227].copy_from_slice(&[0, 0]);
        cfg[230..236].copy_from_slice(&[0, 0, 0, 0, 0, 0]);
        encode_name("格斗游戏配置", &mut cfg[770..786]);
        cfg[790..802].copy_from_slice(&[0, 50, 62, 75, 87, 100, 112, 125, 137, 150, 0, 0]);
        cfg[802..814].copy_from_slice(&[0, 50, 62, 75, 87, 100, 112, 125, 137, 150, 0, 0]);
        cfg[820..830].copy_from_slice(&[3, 3, 3, 3, 3, 255, 255, 255, 255, 255]);
        cfg[830..840].copy_from_slice(&[0, 63, 63, 127, 127, 127, 255, 255, 255, 255]);

        let mut led = vec![0xFFu8; NEW_LED_LEN];
        led[0..20].copy_from_slice(&[
            0, 2, 0, 0, 5, 16, 50, 5, 1, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255,
        ]);
        led[20..23].copy_from_slice(&[50, 50, 0]);

        let profile = Vader4Codec
            .decode_profile(&RawFlashBlob::with_led(cfg, led))
            .expect("decode golden live slot");

        assert_eq!(profile.name, "格斗游戏配置");
        assert!(profile.buttons.mappings.iter().any(|m| {
            m.physical == PhysicalButton::C
                && m.action == ButtonAction::GamepadButton {
                    button: PhysicalButton::Ls,
                }
        }));
        assert!(profile.buttons.mappings.iter().any(|m| {
            m.physical == PhysicalButton::Z
                && m.action == ButtonAction::GamepadButton {
                    button: PhysicalButton::Rs,
                }
        }));
        assert_eq!(profile.sticks.left.inner_deadzone, 0);
        assert_eq!(profile.sticks.left.outer_deadzone, 100);
        assert_eq!(profile.sticks.left.anti_deadzone, 0);
        assert_eq!(profile.sticks.left.circularity, CircularityMode::Radial);
        assert_eq!(profile.rumble.grip_left, 50);
        assert_eq!(profile.rumble.grip_right, 50);
        assert_eq!(profile.rumble.trigger_left, 50);
        assert_eq!(profile.rumble.trigger_right, 50);
        assert_eq!(profile.lighting.mode, LedMode::Rainbow);
        assert_eq!(profile.lighting.brightness, 50);
        assert_eq!(profile.lighting.speed, 16);
    }
}
