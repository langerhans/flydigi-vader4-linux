#[cfg(feature = "usb")]
pub mod usb;
pub mod xinput;

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

use crate::model::{ConnectionMode, DeviceInfo, Slot};
use crate::protocol::{Apex4Settings, CHUNK_DATA_LEN, GlobalSettings, RawFlashBlob};
use crate::{Error, Result};

/// Hardware transport abstraction for wired USB and in-memory mock controllers.
pub trait ControllerTransport {
    fn device_info(&self) -> Result<DeviceInfo>;
    fn read_raw_slot(&mut self, slot: Slot) -> Result<RawFlashBlob>;
    fn write_raw_slot(&mut self, slot: Slot, blob: &RawFlashBlob) -> Result<()>;
    fn save_flash(&mut self) -> Result<()>;
    fn set_active_slot(&mut self, slot: Slot) -> Result<()>;

    /// Opt in to profile writes through the 2.4 GHz dongle (refused by default: the receiver
    /// occasionally resets after a save, which can cut a following write short).
    fn allow_wireless_writes(&mut self, _allow: bool) {}

    fn read_global_settings(&mut self) -> Result<Option<GlobalSettings>> {
        Ok(None)
    }

    fn write_global_settings(&mut self, _settings: &GlobalSettings) -> Result<()> {
        Ok(())
    }

    /// Applies a force-trigger effect live (Apex 4). Not stored in any profile slot.
    fn set_trigger_effect(
        &mut self,
        _side: crate::model::TriggerSide,
        _effect: &crate::model::LiveTriggerEffect,
    ) -> Result<()> {
        Err(Error::Transport(
            "live trigger effects need a controller with force triggers (Apex 4)".into(),
        ))
    }

    /// Uploads a screen image / animation (Apex 4) and commits it to the controller.
    /// `progress(done, total)` is called after each acknowledged packet.
    fn upload_screen_frames(
        &mut self,
        _frames: &[Vec<u8>],
        _interval_ms: u32,
        _progress: &mut dyn FnMut(usize, usize),
    ) -> Result<()> {
        Err(Error::Transport(
            "screen upload needs a controller with a screen (Apex 4)".into(),
        ))
    }

    /// Apex 4 controller-wide settings; `None` on other models.
    fn read_apex4_settings(&mut self) -> Result<Option<Apex4Settings>> {
        Ok(None)
    }

    fn write_apex4_settings(&mut self, _settings: &Apex4Settings) -> Result<()> {
        Err(Error::Transport(
            "Apex 4 settings are not supported by this controller".into(),
        ))
    }
}

/// Reassembles sequential 10-byte config/LED chunks into a contiguous buffer.
pub(crate) fn reassemble_chunks(
    chunks: &BTreeMap<u8, [u8; CHUNK_DATA_LEN]>,
    min_chunks: usize,
    label: &str,
) -> Result<Vec<u8>> {
    if chunks.len() < min_chunks {
        return Err(Error::Protocol(format!(
            "incomplete {label} transfer: received {} of at least {min_chunks} chunks",
            chunks.len()
        )));
    }
    let max_idx = *chunks.keys().last().unwrap_or(&0) as usize;
    let total_chunks = max_idx + 1;
    let mut out = Vec::with_capacity(total_chunks * CHUNK_DATA_LEN);
    for idx in 0..total_chunks {
        let key = u8::try_from(idx)
            .map_err(|_| Error::Protocol(format!("{label} chunk index {idx} overflow")))?;
        let chunk = chunks.get(&key).ok_or_else(|| {
            Error::Protocol(format!(
                "missing {label} chunk index {idx} of {total_chunks}"
            ))
        })?;
        out.extend_from_slice(chunk);
    }
    Ok(out)
}

/// Validates and maps controller-wide settings fields into protocol codes.
pub(crate) fn encode_global_setting_codes(settings: &GlobalSettings) -> Result<(u8, u8)> {
    let rate_wire = GlobalSettings::polling_rate_to_wire(settings.polling_rate_hz).ok_or_else(|| {
        Error::Validation(format!(
            "unsupported polling rate {} Hz; expected 125, 250, 500, or 1000",
            settings.polling_rate_hz
        ))
    })?;
    let res_wire = match settings.stick_resolution_bits {
        8 => 1,
        9 => 4,
        10 => 2,
        11 => 5,
        12 => 3,
        other => {
            return Err(Error::Validation(format!(
                "unsupported stick resolution {other} bits; expected 8..=12"
            )));
        }
    };
    Ok((rate_wire, res_wire))
}

/// In-memory mock controller for unit tests and offline GUI/CLI prototyping.
#[derive(Debug, Clone)]
pub struct MockTransport {
    state: Arc<Mutex<MockState>>,
}

#[derive(Debug, Clone)]
struct MockState {
    info: DeviceInfo,
    slots: HashMap<Slot, RawFlashBlob>,
    global_settings: GlobalSettings,
}

impl Default for MockTransport {
    fn default() -> Self {
        Self {
            state: Arc::new(Mutex::new(MockState {
                info: DeviceInfo {
                    model: "Flydigi Vader 4 Pro (Mock)".into(),
                    firmware_version: "0.0.0-mock".into(),
                    active_slot: Slot::Slot1,
                    mode: ConnectionMode::WiredXInput,
                    serial: Some("MOCK_VADER4".into()),
                    vid: 0x045E,
                    pid: 0x028E,
                },
                slots: HashMap::new(),
                global_settings: GlobalSettings {
                    keymap_enabled: true,
                    trigger_anti_jitter: true,
                    stick_auto_correct: true,
                    sleep_timeout_min: 15,
                    shift_config_switch: true,
                    polling_rate_hz: 1000,
                    stick_resolution_bits: 12,
                    stick_center_sensitivity: 14,
                    stick_rebounce_algorithm: true,
                    round_type: 1,
                },
            })),
        }
    }
}

impl ControllerTransport for MockTransport {
    fn device_info(&self) -> Result<DeviceInfo> {
        Ok(self.state.lock().expect("mock lock").info.clone())
    }

    fn read_raw_slot(&mut self, slot: Slot) -> Result<RawFlashBlob> {
        let guard = self.state.lock().expect("mock lock");
        guard
            .slots
            .get(&slot)
            .cloned()
            .ok_or_else(|| Error::Protocol(format!("mock slot {slot} is empty")))
    }

    fn write_raw_slot(&mut self, slot: Slot, blob: &RawFlashBlob) -> Result<()> {
        let mut guard = self.state.lock().expect("mock lock");
        guard.slots.insert(slot, blob.clone());
        Ok(())
    }

    fn save_flash(&mut self) -> Result<()> {
        Ok(())
    }

    fn set_active_slot(&mut self, slot: Slot) -> Result<()> {
        let mut guard = self.state.lock().expect("mock lock");
        guard.info.active_slot = slot;
        Ok(())
    }

    fn read_global_settings(&mut self) -> Result<Option<GlobalSettings>> {
        Ok(Some(
            self.state.lock().expect("mock lock").global_settings.clone(),
        ))
    }

    fn write_global_settings(&mut self, settings: &GlobalSettings) -> Result<()> {
        self.state.lock().expect("mock lock").global_settings = settings.clone();
        Ok(())
    }
}
