pub mod codec;
pub mod frame;
pub mod screen;
#[cfg(feature = "images")]
pub mod screen_image;

use serde::{Deserialize, Serialize};

use crate::{Error, Result};

/// Wired XInput USB Vendor ID (Microsoft Xbox 360 compatibility mode).
pub const VID_XINPUT: u16 = 0x045E;
/// Wired XInput USB Product ID.
pub const PID_XINPUT: u16 = 0x028E;
/// Wired XInput serial string observed on Vader 4 Pro.
pub const XINPUT_SERIAL_VADER4: &str = "FLYDIGI_VADER4";
/// Wired XInput serial string observed on Apex 4 (`"Flydigi APEX 4"` USB descriptor).
pub const XINPUT_SERIAL_APEX4: &str = "Flydigi APEX 4";

/// Verified wired DInput / Flydigi vendor HID (VID, PID) pairs.
pub const DINPUT_VID_PIDS: &[(u16, u16)] = &[
    (0x04B4, 0x2410),
    (0x04B4, 0x2411),
    (0x04B4, 0x2412),
    (0x04B4, 0x2414),
    (0x04B5, 0x2413),
    (0x04B5, 0x2415),
];

/// Vendor HID interface number in wired DInput mode (`MI_02`).
pub const DINPUT_VENDOR_INTERFACE_INDEX: i32 = 2;

/// Hardware device IDs belonging to the Vader 4 Pro family.
pub const DEVICE_ID_VADER4: u8 = 85;
pub const DEVICE_ID_VADER4_ACC: u8 = 91;
pub const DEVICE_ID_VADER4_JL: u8 = 105;
/// Hardware device ID reported by the Flydigi Apex 4 (`GamePadInfo[16]`, live-verified on FW 6.8.3.7).
pub const DEVICE_ID_APEX4: u8 = 84;

/// V3.0 profile payload (Apex 4): same layout as V3.1 bytes `0..790`, without the V3.1 tail
/// (extra stick curves, macro repeat, motion curve). Transferred as `79` ten-byte packages.
pub const V30_CONFIG_LEN: usize = 790;
pub const V30_PACKAGES: usize = 79;

/// V3.1 profile payload lengths and 10-byte packet counts.
pub const V31_CONFIG_READ_LEN: usize = 840;
pub const V31_CONFIG_WRITE_LEN: usize = 830;
pub const V31_READ_PACKAGES: usize = 84;
pub const V31_WRITE_PACKAGES: usize = 83;

/// `NewLedConfig` payload size and 10-byte packet count.
pub const NEW_LED_LEN: usize = 500;
pub const NEW_LED_PACKAGES: usize = 50;

/// Payload bytes carried by each config/LED transfer packet.
pub const CHUNK_DATA_LEN: usize = 10;

/// Wire framing constants.
pub const XINPUT_CMD_LEN: usize = 15;
pub const RESPONSE_LEN: usize = 32;
pub const XINPUT_PREFIX: u8 = 0xA5;
pub const DINPUT_REPORT_ID: u8 = 0x05;
pub const DINPUT_RESP_REPORT_ID: u8 = 0x04;
pub const SPECIFY_CONFIG_ID: u8 = 0xA0;

/// Returns `true` if `id` belongs to a Vader 4 Pro hardware variant.
pub fn is_vader4_device_id(id: u8) -> bool {
    matches!(
        id,
        DEVICE_ID_VADER4 | DEVICE_ID_VADER4_ACC | DEVICE_ID_VADER4_JL
    )
}

/// Returns `true` if `id` is a Flydigi Apex 4.
pub fn is_apex4_device_id(id: u8) -> bool {
    id == DEVICE_ID_APEX4
}

/// Returns `true` if `(vid, pid)` matches a known wired DInput Flydigi interface.
pub fn is_dinput_vid_pid(vid: u16, pid: u16) -> bool {
    DINPUT_VID_PIDS.contains(&(vid, pid))
}

fn normalize_serial(serial: &str) -> String {
    serial
        .chars()
        .filter(|c| !c.is_ascii_whitespace() && *c != '_')
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Returns `true` if a USB serial matches a wired XInput Vader 4 Pro
/// (`"Flydigi VADER4"` on USB descriptors or `"FLYDIGI_VADER4"` in Windows PnP IDs).
pub fn is_vader4_xinput_serial(serial: &str) -> bool {
    normalize_serial(serial) == "flydigivader4"
}

/// Returns `true` if a USB serial matches a wired XInput Apex 4 (`"Flydigi APEX 4"`).
pub fn is_apex4_xinput_serial(serial: &str) -> bool {
    normalize_serial(serial) == "flydigiapex4"
}

/// Returns `true` for Flydigi's 2.4 GHz receiver (`"Flydigi VADER3"` on `045E:028E`). It relays
/// the wired XInput protocol to whichever controller is paired; the model comes from
/// `GamePadInfo`, never from this serial.
pub fn is_dongle_xinput_serial(serial: &str) -> bool {
    normalize_serial(serial) == "flydigivader3"
}

/// Returns `true` if an XInput USB serial belongs to a supported Flydigi controller or receiver.
pub fn is_supported_xinput_serial(serial: &str) -> bool {
    is_vader4_xinput_serial(serial) || is_apex4_xinput_serial(serial) || is_dongle_xinput_serial(serial)
}

/// Human-readable model name inferred from a wired XInput USB serial string.
pub fn model_name_from_serial(serial: Option<&str>) -> &'static str {
    match serial {
        Some(s) if is_apex4_xinput_serial(s) => "Flydigi Apex 4",
        Some(s) if is_dongle_xinput_serial(s) => "Flydigi controller (via dongle)",
        _ => "Flydigi Vader 4 Pro",
    }
}

/// Raw onboard flash bytes for one profile slot before/after codec serialization.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawFlashBlob {
    pub bytes: Vec<u8>,
    pub led_bytes: Option<Vec<u8>>,
}

impl RawFlashBlob {
    /// Wraps raw V3.1 slot bytes without a separate `NewLedConfig` payload.
    pub fn new(bytes: Vec<u8>) -> Self {
        Self {
            bytes,
            led_bytes: None,
        }
    }

    /// Wraps raw V3.1 slot bytes alongside the 500-byte `NewLedConfig` payload.
    pub fn with_led(bytes: Vec<u8>, led_bytes: Vec<u8>) -> Self {
        Self {
            bytes,
            led_bytes: Some(led_bytes),
        }
    }

    /// Serializes config bytes and optional `NewLedConfig` bytes into a flat archive buffer.
    pub fn to_archive_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(
            self.bytes.len() + self.led_bytes.as_ref().map_or(0, Vec::len),
        );
        out.extend_from_slice(&self.bytes);
        if let Some(led) = &self.led_bytes {
            out.extend_from_slice(led);
        }
        out
    }

    /// Returns `true` if the config bytes use the shorter V3.0 (Apex 4, `790` B) layout.
    pub fn is_v30(&self) -> bool {
        self.bytes.len() == V30_CONFIG_LEN
    }

    /// Restores a `RawFlashBlob` from an archive file
    /// (`790`, `830`, `840`, `1290`, `1330`, or `1340` bytes).
    pub fn from_archive_bytes(raw: &[u8]) -> Result<Self> {
        match raw.len() {
            V30_CONFIG_LEN | V31_CONFIG_WRITE_LEN | V31_CONFIG_READ_LEN => {
                Ok(Self::new(raw.to_vec()))
            }
            len if len == V30_CONFIG_LEN + NEW_LED_LEN => Ok(Self::with_led(
                raw[..V30_CONFIG_LEN].to_vec(),
                raw[V30_CONFIG_LEN..].to_vec(),
            )),
            len if len == V31_CONFIG_WRITE_LEN + NEW_LED_LEN => Ok(Self::with_led(
                raw[..V31_CONFIG_WRITE_LEN].to_vec(),
                raw[V31_CONFIG_WRITE_LEN..].to_vec(),
            )),
            len if len == V31_CONFIG_READ_LEN + NEW_LED_LEN => Ok(Self::with_led(
                raw[..V31_CONFIG_READ_LEN].to_vec(),
                raw[V31_CONFIG_READ_LEN..].to_vec(),
            )),
            other => Err(Error::Protocol(format!(
                "invalid raw slot archive size {other}; expected 790, 830, 840, 1290, 1330, or 1340 bytes"
            ))),
        }
    }
}

/// Sleep timeouts (minutes) offered by Flydigi Space Station; `0` = never sleep.
pub const APEX4_SLEEP_OPTIONS_MIN: [u8; 6] = [0, 1, 5, 15, 60, 180];

/// Apex 4 controller-wide settings. The Apex 4 does not answer the Vader 4 `FuncSetConfig`
/// query; Space Station reads these with `A5 30 04` (sleep, quick-switch) and `A5 30 02`
/// (screen) and writes them with `A5 30 05`, `A5 A2` and `A5 30 03`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Apex4Settings {
    /// Auto-sleep timeout in minutes (`0` = never). One of [`APEX4_SLEEP_OPTIONS_MIN`].
    pub sleep_timeout_min: u8,
    /// Switch onboard profiles with a button combo on the controller.
    pub quick_switch_config: bool,
    /// Keep the screen's status bar always visible. `None` when it cannot be read (the
    /// 2.4 GHz dongle does not relay the screen-settings query).
    pub status_bar_always_on: Option<bool>,
}

impl Apex4Settings {
    pub fn validate(&self) -> Result<()> {
        if !APEX4_SLEEP_OPTIONS_MIN.contains(&self.sleep_timeout_min) {
            return Err(Error::Validation(format!(
                "sleep timeout {} min is not supported; choose one of {:?} (0 = never)",
                self.sleep_timeout_min, APEX4_SLEEP_OPTIONS_MIN
            )));
        }
        Ok(())
    }
}

/// Controller-wide settings read from and written via `FuncSetConfig` (`0x50`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GlobalSettings {
    pub keymap_enabled: bool,
    pub trigger_anti_jitter: bool,
    pub stick_auto_correct: bool,
    pub sleep_timeout_min: u8,
    pub shift_config_switch: bool,
    pub polling_rate_hz: u16,
    pub stick_resolution_bits: u8,
    pub stick_center_sensitivity: u8,
    pub stick_rebounce_algorithm: bool,
    pub round_type: u8,
}

impl GlobalSettings {
    /// Decodes the 10-byte `HandlerAllFuncSetConfigCB` payload.
    pub fn from_bytes(d: &[u8; 10]) -> Self {
        let polling_rate_hz = match d[5] {
            1 => 1000,
            2 => 500,
            4 => 250,
            8 => 125,
            _ => 1000,
        };
        let stick_resolution_bits = match d[6] {
            1 => 8,
            2 => 10,
            3 => 12,
            4 => 9,
            5 => 11,
            _ => 12,
        };

        Self {
            keymap_enabled: d[0] == 1,
            trigger_anti_jitter: d[1] == 0,
            stick_auto_correct: d[2] == 0,
            sleep_timeout_min: d[3],
            shift_config_switch: d[4] == 1,
            polling_rate_hz,
            stick_resolution_bits,
            stick_center_sensitivity: d[7],
            stick_rebounce_algorithm: d[8] == 0,
            round_type: d[9],
        }
    }

    /// Converts polling rate in Hz to the controller's `ReturnRate` wire code.
    pub fn polling_rate_to_wire(hz: u16) -> Option<u8> {
        match hz {
            1000 => Some(1),
            500 => Some(2),
            250 => Some(4),
            125 => Some(8),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{is_apex4_xinput_serial, is_supported_xinput_serial, is_vader4_xinput_serial};

    #[test]
    fn matches_both_usb_descriptor_and_windows_xinput_serial_formats() {
        assert!(is_vader4_xinput_serial("Flydigi VADER4"));
        assert!(is_vader4_xinput_serial("FLYDIGI_VADER4"));
        assert!(is_vader4_xinput_serial("flydigi_vader4"));
        assert!(!is_vader4_xinput_serial("FLYDIGI_APEX4"));
        assert!(!is_vader4_xinput_serial(""));
    }

    #[test]
    fn matches_apex4_xinput_serial() {
        assert!(is_apex4_xinput_serial("Flydigi APEX 4"));
        assert!(is_apex4_xinput_serial("FLYDIGI_APEX4"));
        assert!(!is_apex4_xinput_serial("Flydigi VADER4"));
        assert!(is_supported_xinput_serial("Flydigi APEX 4"));
        assert!(is_supported_xinput_serial("Flydigi VADER4"));
        assert!(!is_supported_xinput_serial("Flydigi Other"));
        assert!(is_supported_xinput_serial("Flydigi VADER3"), "2.4 GHz dongle");
        assert!(super::is_dongle_xinput_serial("Flydigi VADER3"));
        assert!(!super::is_dongle_xinput_serial("Flydigi APEX 4"));
    }
}
