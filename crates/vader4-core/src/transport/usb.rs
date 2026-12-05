use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use hidapi::{DeviceInfo as HidDeviceInfo, HidApi, HidDevice};

#[cfg(target_os = "linux")]
use super::xinput::XInputSession;
use super::{ControllerTransport, encode_global_setting_codes, reassemble_chunks};
use crate::model::{ConnectionMode, DeviceInfo, Slot};
use crate::protocol::frame::{self, dinput};
use crate::protocol::{
    Apex4Settings,
    CHUNK_DATA_LEN, DINPUT_VENDOR_INTERFACE_INDEX, GlobalSettings, NEW_LED_LEN, NEW_LED_PACKAGES,
    PID_XINPUT, RESPONSE_LEN, RawFlashBlob, V31_CONFIG_READ_LEN, V31_CONFIG_WRITE_LEN,
    V31_READ_PACKAGES, V31_WRITE_PACKAGES, VID_XINPUT, is_dinput_vid_pid, is_vader4_device_id,
};
use crate::{Error, Result};

const READ_TIMEOUT_MS: i32 = 100;
const QUERY_TIMEOUT: Duration = Duration::from_millis(1200);
const TRANSFER_TIMEOUT: Duration = Duration::from_millis(3000);
const CHUNK_ACK_TIMEOUT: Duration = Duration::from_millis(400);

enum WiredUsbBackend {
    DInput(Box<DInputHidTransport>),
    #[cfg(target_os = "linux")]
    XInput(Box<XInputSession<super::xinput::RusbXInputPipe>>),
}

/// Wired USB transport automatically selecting Wired DInput HID or Linux Wired XInput libusb.
pub struct WiredUsbTransport {
    backend: WiredUsbBackend,
}

impl WiredUsbTransport {
    /// Discovers and opens a wired Flydigi Vader 4 Pro (DInput HID `MI_02`, or Linux XInput libusb).
    pub fn open() -> Result<Self> {
        let api = HidApi::new().map_err(|e| Error::Transport(e.to_string()))?;
        let candidate = api
            .device_list()
            .find_map(|d| classify_candidate(d).map(|mode| (d, mode)));

        if let Some((hid_info, mode)) = candidate {
            let device = hid_info
                .open_device(&api)
                .map_err(|e| Error::Transport(e.to_string()))?;
            let mut dinput = DInputHidTransport {
                device,
                info: DeviceInfo {
                    model: "Flydigi Vader 4 Pro".to_string(),
                    firmware_version: "unknown".to_string(),
                    active_slot: Slot::Slot1,
                    mode,
                    serial: hid_info.serial_number().map(ToString::to_string),
                    vid: hid_info.vendor_id(),
                    pid: hid_info.product_id(),
                },
                last_written_slot: Slot::Slot1,
            };
            dinput.query_device_metadata();
            return Ok(Self {
                backend: WiredUsbBackend::DInput(Box::new(dinput)),
            });
        }

        #[cfg(target_os = "linux")]
        match super::xinput::RusbXInputPipe::open() {
            Ok((pipe, serial)) => {
                return Ok(Self {
                    backend: WiredUsbBackend::XInput(Box::new(XInputSession::new(pipe, serial))),
                });
            }
            Err(Error::DeviceNotFound) => {}
            Err(err) => return Err(err),
        }

        if has_xinput_controller(&api) {
            return Err(Error::Transport(
                "Vader 4 Pro detected in Wired XInput mode (045E:028E), which does not expose a generic HID MI_02 interface on Windows; switch the wired controller to DInput mode for HID access"
                    .into(),
            ));
        }

        Err(Error::DeviceNotFound)
    }
}

impl ControllerTransport for WiredUsbTransport {
    fn device_info(&self) -> Result<DeviceInfo> {
        match &self.backend {
            WiredUsbBackend::DInput(t) => t.device_info(),
            #[cfg(target_os = "linux")]
            WiredUsbBackend::XInput(t) => t.device_info(),
        }
    }

    fn read_raw_slot(&mut self, slot: Slot) -> Result<RawFlashBlob> {
        match &mut self.backend {
            WiredUsbBackend::DInput(t) => t.read_raw_slot(slot),
            #[cfg(target_os = "linux")]
            WiredUsbBackend::XInput(t) => t.read_raw_slot(slot),
        }
    }

    fn write_raw_slot(&mut self, slot: Slot, blob: &RawFlashBlob) -> Result<()> {
        match &mut self.backend {
            WiredUsbBackend::DInput(t) => t.write_raw_slot(slot, blob),
            #[cfg(target_os = "linux")]
            WiredUsbBackend::XInput(t) => t.write_raw_slot(slot, blob),
        }
    }

    fn save_flash(&mut self) -> Result<()> {
        match &mut self.backend {
            WiredUsbBackend::DInput(t) => t.save_flash(),
            #[cfg(target_os = "linux")]
            WiredUsbBackend::XInput(t) => t.save_flash(),
        }
    }

    fn set_active_slot(&mut self, slot: Slot) -> Result<()> {
        match &mut self.backend {
            WiredUsbBackend::DInput(t) => t.set_active_slot(slot),
            #[cfg(target_os = "linux")]
            WiredUsbBackend::XInput(t) => t.set_active_slot(slot),
        }
    }

    fn read_global_settings(&mut self) -> Result<Option<GlobalSettings>> {
        match &mut self.backend {
            WiredUsbBackend::DInput(t) => t.read_global_settings(),
            #[cfg(target_os = "linux")]
            WiredUsbBackend::XInput(t) => t.read_global_settings(),
        }
    }

    fn write_global_settings(&mut self, settings: &GlobalSettings) -> Result<()> {
        match &mut self.backend {
            WiredUsbBackend::DInput(t) => t.write_global_settings(settings),
            #[cfg(target_os = "linux")]
            WiredUsbBackend::XInput(t) => t.write_global_settings(settings),
        }
    }
    fn set_trigger_effect(
        &mut self,
        side: crate::model::TriggerSide,
        effect: &crate::model::LiveTriggerEffect,
    ) -> Result<()> {
        match &mut self.backend {
            WiredUsbBackend::DInput(t) => t.set_trigger_effect(side, effect),
            #[cfg(target_os = "linux")]
            WiredUsbBackend::XInput(t) => t.set_trigger_effect(side, effect),
        }
    }

    fn allow_wireless_writes(&mut self, allow: bool) {
        match &mut self.backend {
            WiredUsbBackend::DInput(t) => t.allow_wireless_writes(allow),
            #[cfg(target_os = "linux")]
            WiredUsbBackend::XInput(t) => t.allow_wireless_writes(allow),
        }
    }

    fn upload_screen_frames(
        &mut self,
        frames: &[Vec<u8>],
        interval_ms: u32,
        progress: &mut dyn FnMut(usize, usize),
    ) -> Result<()> {
        match &mut self.backend {
            WiredUsbBackend::DInput(t) => t.upload_screen_frames(frames, interval_ms, progress),
            #[cfg(target_os = "linux")]
            WiredUsbBackend::XInput(t) => t.upload_screen_frames(frames, interval_ms, progress),
        }
    }

    fn read_apex4_settings(&mut self) -> Result<Option<Apex4Settings>> {
        match &mut self.backend {
            WiredUsbBackend::DInput(t) => t.read_apex4_settings(),
            #[cfg(target_os = "linux")]
            WiredUsbBackend::XInput(t) => t.read_apex4_settings(),
        }
    }

    fn write_apex4_settings(&mut self, settings: &Apex4Settings) -> Result<()> {
        match &mut self.backend {
            WiredUsbBackend::DInput(t) => t.write_apex4_settings(settings),
            #[cfg(target_os = "linux")]
            WiredUsbBackend::XInput(t) => t.write_apex4_settings(settings),
        }
    }
}

struct DInputHidTransport {
    device: HidDevice,
    info: DeviceInfo,
    last_written_slot: Slot,
}

impl DInputHidTransport {

    fn query_device_metadata(&mut self) {
        if self.send_safe(&dinput::cmd_gamepad_info()).is_ok() {
            let deadline = Instant::now() + QUERY_TIMEOUT;
            while Instant::now() < deadline {
                if let Ok(Some(resp)) = self.read_dinput_packet() {
                    if let dinput::DInputResponse::GamePadInfo {
                        device_id,
                        active_slot_idx,
                        firmware_version,
                        ..
                    } = resp
                    {
                        self.info.firmware_version = firmware_version;
                        if !is_vader4_device_id(device_id) {
                            self.info.model =
                                format!("Flydigi Controller (DeviceId {device_id})");
                        }
                        if let Ok(slot) = Slot::try_from(active_slot_idx.saturating_add(1)) {
                            self.info.active_slot = slot;
                            self.last_written_slot = slot;
                        }
                        break;
                    }
                }
            }
        }
    }

    fn send_safe(&self, packet: &[u8]) -> Result<()> {
        frame::validate_safe_command(packet)?;
        let written = self
            .device
            .write(packet)
            .map_err(|e| Error::Transport(e.to_string()))?;
        if written == 0 {
            return Err(Error::Transport("zero bytes written to HID device".into()));
        }
        Ok(())
    }

    fn read_dinput_packet(&self) -> Result<Option<dinput::DInputResponse>> {
        let mut buf = [0u8; RESPONSE_LEN];
        let n = self
            .device
            .read_timeout(&mut buf, READ_TIMEOUT_MS)
            .map_err(|e| Error::Transport(e.to_string()))?;
        if n < RESPONSE_LEN {
            return Ok(None);
        }
        Ok(dinput::parse_response(&buf))
    }

    fn await_ack<F>(&self, timeout: Duration, mut pred: F) -> Result<()>
    where
        F: FnMut(&dinput::DInputResponse) -> bool,
    {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if let Some(resp) = self.read_dinput_packet()? {
                if pred(&resp) {
                    return Ok(());
                }
            }
        }
        Err(Error::Transport(
            "timed out waiting for controller acknowledgment".into(),
        ))
    }

    fn send_chunk_with_retry<P>(&self, label: &str, pkg_idx: u8, packet: &[u8], mut is_ack: P) -> Result<()>
    where
        P: FnMut(&dinput::DInputResponse) -> bool,
    {
        for _retry in 0..3 {
            self.send_safe(packet)?;
            if self.await_ack(CHUNK_ACK_TIMEOUT, &mut is_ack).is_ok() {
                return Ok(());
            }
        }
        Err(Error::Transport(format!(
            "failed writing {label} chunk {pkg_idx}"
        )))
    }
}

fn has_xinput_controller(api: &HidApi) -> bool {
    api.device_list().any(|d| {
        d.vendor_id() == VID_XINPUT && d.product_id() == PID_XINPUT
    })
}

fn classify_candidate(dev: &HidDeviceInfo) -> Option<ConnectionMode> {
    let path = dev.path().to_string_lossy();
    classify_device_fields(
        dev.vendor_id(),
        dev.product_id(),
        dev.interface_number(),
        &path,
    )
}

/// Pure device classification helper used by HID enumeration and unit tests.
pub(crate) fn classify_device_fields(
    vid: u16,
    pid: u16,
    interface_number: i32,
    path: &str,
) -> Option<ConnectionMode> {
    if is_dinput_vid_pid(vid, pid)
        && interface_number == DINPUT_VENDOR_INTERFACE_INDEX
        && !path.to_ascii_lowercase().contains("col02")
    {
        return Some(ConnectionMode::WiredDInput);
    }
    None
}

impl ControllerTransport for DInputHidTransport {
    fn device_info(&self) -> Result<DeviceInfo> {
        Ok(self.info.clone())
    }

    fn read_raw_slot(&mut self, slot: Slot) -> Result<RawFlashBlob> {
        let slot_idx = slot.as_u8() - 1;
        self.send_safe(&dinput::cmd_read_config(slot_idx))?;

        let mut cfg_chunks: BTreeMap<u8, [u8; CHUNK_DATA_LEN]> = BTreeMap::new();
        let deadline = Instant::now() + TRANSFER_TIMEOUT;
        let mut last_rx = Instant::now();
        while Instant::now() < deadline {
            if let Some(dinput::DInputResponse::ConfigChunk { pkg_idx, data }) =
                self.read_dinput_packet()?
            {
                cfg_chunks.insert(pkg_idx, data);
                last_rx = Instant::now();
                if cfg_chunks.len() >= V31_READ_PACKAGES {
                    break;
                }
            } else if cfg_chunks.len() >= V31_WRITE_PACKAGES
                && last_rx.elapsed() >= Duration::from_millis(250)
            {
                break;
            }
        }
        let config_bytes = reassemble_chunks(&cfg_chunks, V31_WRITE_PACKAGES, "config")?;

        self.send_safe(&dinput::cmd_read_led(slot_idx))?;
        let mut led_chunks: BTreeMap<u8, [u8; CHUNK_DATA_LEN]> = BTreeMap::new();
        let led_deadline = Instant::now() + TRANSFER_TIMEOUT;
        while Instant::now() < led_deadline {
            if let Some(dinput::DInputResponse::LedChunk { pkg_idx, data }) =
                self.read_dinput_packet()?
            {
                led_chunks.insert(pkg_idx, data);
                if led_chunks.len() >= NEW_LED_PACKAGES {
                    break;
                }
            }
        }

        if led_chunks.len() >= NEW_LED_PACKAGES {
            let led_bytes = reassemble_chunks(&led_chunks, NEW_LED_PACKAGES, "LED")?;
            Ok(RawFlashBlob::with_led(config_bytes, led_bytes))
        } else {
            Ok(RawFlashBlob::new(config_bytes))
        }
    }

    fn write_raw_slot(&mut self, slot: Slot, blob: &RawFlashBlob) -> Result<()> {
        if blob.bytes.len() < V31_CONFIG_WRITE_LEN {
            return Err(Error::Protocol(format!(
                "cannot write {} config bytes; expected at least {V31_CONFIG_WRITE_LEN}",
                blob.bytes.len()
            )));
        }

        let write_len = if blob.bytes.len() >= V31_CONFIG_READ_LEN {
            V31_CONFIG_READ_LEN
        } else {
            V31_CONFIG_WRITE_LEN
        };
        let pkg_count = (write_len / CHUNK_DATA_LEN) as u8;
        let slot_idx = slot.as_u8() - 1;
        self.send_safe(&dinput::cmd_start_write_config(pkg_count, slot_idx))?;
        self.await_ack(QUERY_TIMEOUT, |r| {
            matches!(r, dinput::DInputResponse::StartWriteConfigAck)
        })?;

        for (idx, slice) in blob.bytes[..write_len]
            .chunks_exact(CHUNK_DATA_LEN)
            .enumerate()
        {
            let mut chunk = [0u8; CHUNK_DATA_LEN];
            chunk.copy_from_slice(slice);
            let pkg_idx = idx as u8;
            let expected_ack = pkg_idx.saturating_add(1);
            let pkt = dinput::cmd_write_config_chunk(pkg_idx, &chunk);
            self.send_chunk_with_retry("config", pkg_idx, &pkt, |r| {
                matches!(r, dinput::DInputResponse::WriteConfigChunkAck { pkg_idx: p } if *p == expected_ack)
            })?;
        }

        if let Some(led) = &blob.led_bytes {
            if led.len() == NEW_LED_LEN {
                std::thread::sleep(Duration::from_millis(500));
                self.send_safe(&dinput::cmd_start_write_led(
                    slot_idx,
                    NEW_LED_PACKAGES as u8,
                ))?;
                self.await_ack(QUERY_TIMEOUT, |r| {
                    matches!(r, dinput::DInputResponse::StartWriteLedAck)
                })?;

                for (idx, slice) in led.chunks_exact(CHUNK_DATA_LEN).enumerate() {
                    let mut chunk = [0u8; CHUNK_DATA_LEN];
                    chunk.copy_from_slice(slice);
                    let pkg_idx = idx as u8;
                    let expected_ack = pkg_idx.saturating_add(1);
                    let pkt = dinput::cmd_write_led_chunk(pkg_idx, &chunk);
                    self.send_chunk_with_retry("LED", pkg_idx, &pkt, |r| {
                        matches!(r, dinput::DInputResponse::WriteLedChunkAck { pkg_idx: p } if *p == expected_ack)
                    })?;
                }
            }
        }

        self.last_written_slot = slot;
        Ok(())
    }

    fn save_flash(&mut self) -> Result<()> {
        let slot_idx = self.last_written_slot.as_u8() - 1;
        self.send_safe(&dinput::cmd_read_random_info(slot_idx))?;

        let mut rand_id: Option<u16> = None;
        let deadline = Instant::now() + QUERY_TIMEOUT;
        while Instant::now() < deadline {
            if let Some(dinput::DInputResponse::ReadRandomAck { rand_id: r, .. }) =
                self.read_dinput_packet()?
            {
                rand_id = Some(r);
                break;
            }
        }
        let current_rand = rand_id.ok_or_else(|| {
            Error::Transport("timed out reading config random ID before flash save".into())
        })?;
        let next_rand = current_rand.wrapping_add(1).max(1);

        self.send_safe(&dinput::cmd_save_flash_config(next_rand))?;
        let save_deadline = Instant::now() + QUERY_TIMEOUT;
        while Instant::now() < save_deadline {
            if let Some(dinput::DInputResponse::SaveFlashAck { ok }) =
                self.read_dinput_packet()?
            {
                return if ok {
                    Ok(())
                } else {
                    Err(Error::Transport("controller rejected flash save commit".into()))
                };
            }
        }
        Err(Error::Transport(
            "timed out waiting for flash save confirmation".into(),
        ))
    }

    fn set_active_slot(&mut self, slot: Slot) -> Result<()> {
        let slot_idx = slot.as_u8() - 1;
        self.send_safe(&dinput::cmd_switch_config(slot_idx))?;
        let deadline = Instant::now() + QUERY_TIMEOUT;
        while Instant::now() < deadline {
            if let Some(dinput::DInputResponse::SwitchConfigAck { ok }) =
                self.read_dinput_packet()?
            {
                return if ok {
                    self.info.active_slot = slot;
                    Ok(())
                } else {
                    Err(Error::Transport(format!(
                        "controller rejected switching to {slot}"
                    )))
                };
            }
        }
        Err(Error::Transport(format!(
            "timed out switching to {slot}"
        )))
    }

    fn read_global_settings(&mut self) -> Result<Option<GlobalSettings>> {
        self.send_safe(&dinput::cmd_get_func_config())?;
        let deadline = Instant::now() + QUERY_TIMEOUT;
        while Instant::now() < deadline {
            if let Some(dinput::DInputResponse::FuncSettings { raw }) =
                self.read_dinput_packet()?
            {
                return Ok(Some(GlobalSettings::from_bytes(&raw)));
            }
        }
        Ok(None)
    }

    fn write_global_settings(&mut self, settings: &GlobalSettings) -> Result<()> {
        let (rate_wire, res_wire) = encode_global_setting_codes(settings)?;

        let cmds: Vec<[u8; 5]> = vec![
            dinput::cmd_set_func_config(7, u8::from(!settings.trigger_anti_jitter)),
            dinput::cmd_set_func_config(8, u8::from(!settings.stick_auto_correct)),
            dinput::cmd_set_func_config(9, rate_wire),
            dinput::cmd_set_func_config(10, res_wire),
            dinput::cmd_set_func_config(12, settings.stick_center_sensitivity),
            dinput::cmd_set_func_config(13, u8::from(!settings.stick_rebounce_algorithm)),
            dinput::cmd_set_func_config(16, settings.round_type),
            dinput::cmd_set_sleep_time(settings.sleep_timeout_min),
        ];
        for cmd in cmds {
            self.send_safe(&cmd)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::DINPUT_VID_PIDS;

    #[test]
    fn classifies_all_dinput_vid_pids_on_mi_02_and_filters_col02() {
        for &(vid, pid) in DINPUT_VID_PIDS {
            let ok_path = format!(
                r"\\?\hid#vid_{vid:04x}&pid_{pid:04x}&mi_02#8&1234#{{4d1e55b2}}"
            );
            assert_eq!(
                classify_device_fields(vid, pid, 2, &ok_path),
                Some(ConnectionMode::WiredDInput)
            );

            let col02_path = format!(
                r"\\?\hid#vid_{vid:04x}&pid_{pid:04x}&mi_02&Col02#8&1234"
            );
            assert_eq!(classify_device_fields(vid, pid, 2, &col02_path), None);
            assert_eq!(classify_device_fields(vid, pid, 0, &ok_path), None);
        }

        // XInput VID:PID is NOT opened via HID MI_02
        assert_eq!(
            classify_device_fields(VID_XINPUT, PID_XINPUT, 2, r"\\?\hid#vid_045e&pid_028e&ig_00"),
            None
        );
    }

    #[test]
    fn reassembles_chunks_and_detects_missing_packages() {
        let mut map = BTreeMap::new();
        for idx in 0..3u8 {
            map.insert(idx, [idx; CHUNK_DATA_LEN]);
        }
        let bytes = reassemble_chunks(&map, 3, "test").expect("reassemble 3 chunks");
        assert_eq!(bytes.len(), 30);
        assert_eq!(&bytes[0..10], &[0; 10]);
        assert_eq!(&bytes[20..30], &[2; 10]);

        map.remove(&1);
        assert!(reassemble_chunks(&map, 2, "test").is_err());
    }
}
