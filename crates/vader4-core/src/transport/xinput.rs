use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use super::{ControllerTransport, encode_global_setting_codes, reassemble_chunks};
use crate::model::{ConnectionMode, DeviceInfo, Slot};
use crate::protocol::frame::{self, xinput};
use crate::protocol::{
    Apex4Settings,
    CHUNK_DATA_LEN, GlobalSettings, NEW_LED_LEN, NEW_LED_PACKAGES, PID_XINPUT, RESPONSE_LEN,
    RawFlashBlob, V30_CONFIG_LEN, V30_PACKAGES, V31_CONFIG_READ_LEN, V31_CONFIG_WRITE_LEN,
    V31_READ_PACKAGES, V31_WRITE_PACKAGES, VID_XINPUT, is_apex4_device_id, is_apex4_xinput_serial,
    is_vader4_device_id,
};
use crate::{Error, Result};

const READ_TIMEOUT: Duration = Duration::from_millis(100);
const QUERY_TIMEOUT: Duration = Duration::from_millis(1200);
const QUERY_ATTEMPTS: usize = 3;

/// Opt-in timing trace for transport debugging (`VADER4_TRACE=1`).
fn trace(msg: impl FnOnce() -> String) {
    if std::env::var_os("VADER4_TRACE").is_some() {
        eprintln!("[trace {:?}] {}", std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() % 100_000)
            .unwrap_or(0), msg());
    }
}
#[cfg(not(test))]
const DONGLE_READY_TIMEOUT: Duration = Duration::from_secs(20);
#[cfg(test)]
const DONGLE_READY_TIMEOUT: Duration = Duration::from_millis(200);
const TRANSFER_TIMEOUT: Duration = Duration::from_millis(3000);
const CHUNK_ACK_TIMEOUT: Duration = Duration::from_millis(400);
#[cfg(not(test))]
const SETTING_WRITE_GAP: Duration = Duration::from_millis(100);
#[cfg(test)]
const SETTING_WRITE_GAP: Duration = Duration::from_millis(0);
#[cfg(not(test))]
const CONFIG_TO_LED_SETTLE: Duration = Duration::from_millis(500);
#[cfg(test)]
const CONFIG_TO_LED_SETTLE: Duration = Duration::from_millis(0);

/// Low-level interrupt pipe abstraction for wired XInput (`0xA5`) communication.
pub trait XInputPipe {
    fn write_cmd(&mut self, packet: &[u8]) -> Result<()>;
    fn read_report(&mut self, timeout: Duration) -> Result<Option<[u8; RESPONSE_LEN]>>;
}

/// Platform-independent wired XInput session over any [`XInputPipe`].
pub struct XInputSession<P: XInputPipe> {
    pipe: P,
    info: DeviceInfo,
    last_written_slot: Slot,
    /// `true` for controllers using the shorter V3.0 (`790` B) config layout (Apex 4).
    v30_layout: bool,
    /// Connected through the 2.4 GHz dongle (`"Flydigi VADER3"`).
    via_dongle: bool,
    /// The controller identified itself as a supported model. Through the dongle this is only
    /// known after `GamePadInfo`; profile and settings writes are refused until then.
    known_model: bool,
    /// User opted in to profile writes through the dongle.
    wireless_writes: bool,
}

impl<P: XInputPipe> XInputSession<P> {
    /// Wraps `pipe` and queries initial controller metadata (`GamePadInfo`).
    pub fn new(pipe: P, serial: Option<String>) -> Self {
        let model = crate::protocol::model_name_from_serial(serial.as_deref()).to_string();
        let v30_layout = serial.as_deref().is_some_and(is_apex4_xinput_serial);
        let via_dongle = serial
            .as_deref()
            .is_some_and(crate::protocol::is_dongle_xinput_serial);
        let mut session = Self {
            pipe,
            info: DeviceInfo {
                model,
                firmware_version: "unknown".to_string(),
                active_slot: Slot::Slot1,
                mode: if via_dongle {
                    ConnectionMode::WirelessDongle
                } else {
                    ConnectionMode::WiredXInput
                },
                serial,
                vid: VID_XINPUT,
                pid: PID_XINPUT,
            },
            last_written_slot: Slot::Slot1,
            v30_layout,
            via_dongle,
            known_model: !via_dongle,
            wireless_writes: false,
        };
        session.query_device_metadata();
        session
    }

    fn query_device_metadata(&mut self) {
        let info = self.request(&xinput::cmd_gamepad_info(), |resp| match *resp {
            xinput::XInputResponse::GamePadInfo {
                device_id,
                fw_major,
                fw_minor,
                active_slot_idx,
                ..
            } => Some((device_id, fw_major, fw_minor, active_slot_idx)),
            _ => None,
        });
        let Ok(Some((device_id, fw_major, fw_minor, active_slot_idx))) = info else {
            return;
        };
        self.info.firmware_version = format!(
            "{}.{}.{}.{}",
            fw_minor >> 4,
            fw_minor & 0x0F,
            fw_major >> 4,
            fw_major & 0x0F
        );
        let is_apex4 = is_apex4_device_id(device_id)
            || self.info.serial.as_deref().is_some_and(is_apex4_xinput_serial);
        self.v30_layout = is_apex4;
        let suffix = if self.via_dongle { ", via dongle" } else { "" };
        if is_apex4 {
            self.info.model = format!("Flydigi Apex 4 (DeviceId {device_id}{suffix})");
        } else if is_vader4_device_id(device_id) {
            if self.via_dongle {
                self.info.model = format!("Flydigi Vader 4 Pro (DeviceId {device_id}{suffix})");
            }
        } else {
            self.info.model = format!("Flydigi Controller (DeviceId {device_id}{suffix})");
        }
        if self.via_dongle {
            self.known_model = is_apex4 || is_vader4_device_id(device_id);
        }
        if let Ok(slot) = Slot::try_from(active_slot_idx.saturating_add(1)) {
            self.info.active_slot = slot;
            self.last_written_slot = slot;
        }
    }

    /// Number of ten-byte config packages a full slot read returns, and the minimum accepted.
    fn config_read_packages(&self) -> (usize, usize) {
        if self.v30_layout {
            (V30_PACKAGES, V30_PACKAGES)
        } else {
            (V31_READ_PACKAGES, V31_WRITE_PACKAGES)
        }
    }

    /// Sends an idempotent query and waits for a matching reply, re-sending up to
    /// [`QUERY_ATTEMPTS`] times. Over the 2.4 GHz dongle a command occasionally gets no reply.
    fn request<R>(
        &mut self,
        packet: &[u8],
        mut pick: impl FnMut(&xinput::XInputResponse) -> Option<R>,
    ) -> Result<Option<R>> {
        for _ in 0..QUERY_ATTEMPTS {
            self.send_safe(packet)?;
            let deadline = Instant::now() + QUERY_TIMEOUT;
            while Instant::now() < deadline {
                if let Some(resp) = self.read_packet()? {
                    if let Some(r) = pick(&resp) {
                        return Ok(Some(r));
                    }
                }
            }
        }
        Ok(None)
    }

    fn send_safe(&mut self, packet: &[u8]) -> Result<()> {
        frame::validate_safe_command(packet)?;
        self.pipe.write_cmd(packet)
    }

    fn read_packet(&mut self) -> Result<Option<xinput::XInputResponse>> {
        let Some(buf) = self.pipe.read_report(READ_TIMEOUT)? else {
            return Ok(None);
        };
        Ok(xinput::parse_response(&buf))
    }

    fn await_ack<F>(&mut self, timeout: Duration, mut pred: F) -> Result<()>
    where
        F: FnMut(&xinput::XInputResponse) -> bool,
    {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if let Some(resp) = self.read_packet()? {
                if pred(&resp) {
                    return Ok(());
                }
            }
        }
        Err(Error::Transport(
            "timed out waiting for wired XInput acknowledgment".into(),
        ))
    }

    /// Sends a (re-sendable) start command until it is acknowledged; re-sending restarts the
    /// write session. Over the 2.4 GHz dongle an occasional command gets no reply.
    fn send_until_ack<F>(&mut self, label: &str, packet: &[u8], mut is_ack: F) -> Result<()>
    where
        F: FnMut(&xinput::XInputResponse) -> bool,
    {
        for _ in 0..QUERY_ATTEMPTS {
            self.send_safe(packet)?;
            if self.await_ack(QUERY_TIMEOUT, &mut is_ack).is_ok() {
                return Ok(());
            }
        }
        Err(Error::Transport(format!(
            "no acknowledgement for {label} after {QUERY_ATTEMPTS} attempts"
        )))
    }

    fn send_chunk_with_retry<F>(
        &mut self,
        label: &str,
        pkg_idx: u8,
        packet: &[u8],
        mut is_ack: F,
    ) -> Result<()>
    where
        F: FnMut(&xinput::XInputResponse) -> bool,
    {
        for retry in 0..3 {
            self.send_safe(packet)?;
            if self.await_ack(CHUNK_ACK_TIMEOUT, &mut is_ack).is_ok() {
                if retry > 0 {
                    trace(|| format!("{label} chunk {pkg_idx} acked after {retry} re-send(s)"));
                }
                return Ok(());
            }
        }
        trace(|| format!("{label} chunk {pkg_idx} NOT acked"));
        Err(Error::Transport(format!(
            "failed writing XInput {label} chunk {pkg_idx}"
        )))
    }

    /// Apex 4 makes any slot it reads or writes the active profile. Returns the slot index
    /// that was active beforehand so it can be switched back; `None` on other models.
    fn active_slot_idx_before_transfer(&mut self) -> Option<u8> {
        if !self.v30_layout {
            return None;
        }
        self.request(&xinput::cmd_gamepad_info(), |resp| match *resp {
            xinput::XInputResponse::GamePadInfo {
                active_slot_idx, ..
            } => Some(active_slot_idx),
            _ => None,
        })
        .ok()
        .flatten()
    }

    /// Switches back to `prev` (from [`Self::active_slot_idx_before_transfer`]) if a transfer
    /// on `touched` changed the active slot.
    fn restore_active_slot(&mut self, prev: Option<u8>, touched: Slot) -> Result<()> {
        let Some(prev_idx) = prev else {
            return Ok(());
        };
        if prev_idx == touched.as_u8() - 1 {
            return Ok(());
        }
        let prev_slot = Slot::try_from(prev_idx.saturating_add(1)).map_err(Error::Protocol)?;
        self.set_active_slot(prev_slot)
    }

    /// Through the dongle, only write once the paired controller identified as supported.
    fn check_known_model(&self) -> Result<()> {
        if self.known_model {
            Ok(())
        } else {
            Err(Error::Transport(format!(
                "refusing to write: {} did not identify as a supported controller \
                 (is it switched on and paired with the dongle?)",
                self.info.model
            )))
        }
    }

    /// Never write a profile in one layout to a controller using the other.
    fn check_write_layout(&self, blob: &RawFlashBlob) -> Result<()> {
        self.check_known_model()?;
        if self.v30_layout {
            if blob.bytes.len() != V30_CONFIG_LEN {
                return Err(Error::Protocol(format!(
                    "cannot write {} config bytes to {}; it uses the {V30_CONFIG_LEN}-byte V3.0 layout",
                    blob.bytes.len(),
                    self.info.model
                )));
            }
        } else if blob.bytes.len() < V31_CONFIG_WRITE_LEN {
            return Err(Error::Protocol(format!(
                "cannot write {} config bytes; expected at least {V31_CONFIG_WRITE_LEN}",
                blob.bytes.len()
            )));
        }
        Ok(())
    }

    /// Over the 2.4 GHz dongle: poll `GamePadInfo` until the controller answers again
    /// (it goes quiet for several seconds while saving a slot). No-op over the cable.
    fn wait_until_ready(&mut self) -> Result<()> {
        if !self.via_dongle {
            return Ok(());
        }
        let started = Instant::now();
        let deadline = started + DONGLE_READY_TIMEOUT;
        let mut attempts = 0;
        while Instant::now() < deadline {
            attempts += 1;
            self.send_safe(&xinput::cmd_gamepad_info())?;
            let answered = Instant::now() + Duration::from_millis(1000);
            while Instant::now() < answered {
                if let Some(xinput::XInputResponse::GamePadInfo { .. }) = self.read_packet()? {
                    trace(|| format!("ready after {attempts} attempt(s), {:?}", started.elapsed()));
                    return Ok(());
                }
            }
        }
        trace(|| format!("NOT ready after {attempts} attempts"));
        Err(Error::Transport(
            "the controller stopped answering through the wireless dongle".into(),
        ))
    }

    /// Reads `slot` back and compares it with what was written.
    fn verify_slot(&mut self, slot: Slot, blob: &RawFlashBlob) -> Result<()> {
        let back = self.read_raw_slot_inner(slot)?;
        let led_ok = blob.led_bytes.is_none() || back.led_bytes == blob.led_bytes;
        if back.bytes == blob.bytes && led_ok {
            Ok(())
        } else {
            Err(Error::Transport(format!("{slot} read back different from what was written")))
        }
    }

    /// Status byte the controller returns in `SwitchConfigAck` on success.
    fn switch_ok_status(&self) -> u8 {
        if self.v30_layout { 1 } else { 0 }
    }

    fn read_raw_slot_inner(&mut self, slot: Slot) -> Result<RawFlashBlob> {
        let slot_idx = slot.as_u8() - 1;
        self.send_safe(&xinput::cmd_read_config(slot_idx))?;

        let (full_packages, min_packages) = self.config_read_packages();
        let mut cfg_chunks: BTreeMap<u8, [u8; CHUNK_DATA_LEN]> = BTreeMap::new();
        let deadline = Instant::now() + TRANSFER_TIMEOUT;
        let mut last_rx = Instant::now();
        while Instant::now() < deadline {
            if let Some(xinput::XInputResponse::ConfigChunk { pkg_idx, data }) =
                self.read_packet()?
            {
                // The controller/dongle may still repeat the last chunk of an earlier
                // transfer; only collect once this transfer's first chunk has arrived.
                if pkg_idx != 0 && cfg_chunks.is_empty() {
                    continue;
                }
                cfg_chunks.insert(pkg_idx, data);
                last_rx = Instant::now();
                if cfg_chunks.len() >= full_packages {
                    break;
                }
            } else if cfg_chunks.len() >= min_packages
                && last_rx.elapsed() >= Duration::from_millis(250)
            {
                break;
            }
        }
        let config_bytes = reassemble_chunks(&cfg_chunks, min_packages, "config")?;

        self.send_safe(&xinput::cmd_read_led(slot_idx))?;
        let mut led_chunks: BTreeMap<u8, [u8; CHUNK_DATA_LEN]> = BTreeMap::new();
        let led_deadline = Instant::now() + TRANSFER_TIMEOUT;
        while Instant::now() < led_deadline {
            if let Some(xinput::XInputResponse::LedChunk { pkg_idx, data }) = self.read_packet()? {
                if pkg_idx != 0 && led_chunks.is_empty() {
                    continue;
                }
                led_chunks.insert(pkg_idx, data);
                if led_chunks.len() >= NEW_LED_PACKAGES {
                    break;
                }
            }
        }

        if led_chunks.len() >= NEW_LED_PACKAGES {
            let led_bytes = reassemble_chunks(&led_chunks, NEW_LED_PACKAGES, "LED")?;
            Ok(RawFlashBlob::with_led(config_bytes, led_bytes))
        } else if self.v30_layout {
            // The Apex 4 always has a NewLED block; a short read is a lost packet, not a
            // missing block (seen over the 2.4 GHz dongle). Fail so the read is retried.
            Err(Error::Protocol(format!(
                "incomplete LED transfer: received {} of {NEW_LED_PACKAGES} chunks",
                led_chunks.len()
            )))
        } else {
            Ok(RawFlashBlob::new(config_bytes))
        }
    }

    fn write_raw_slot_inner(&mut self, slot: Slot, blob: &RawFlashBlob) -> Result<()> {
        self.check_write_layout(blob)?;

        let write_len = if self.v30_layout {
            V30_CONFIG_LEN
        } else if blob.bytes.len() >= V31_CONFIG_READ_LEN {
            V31_CONFIG_READ_LEN
        } else {
            V31_CONFIG_WRITE_LEN
        };
        let pkg_count = (write_len / CHUNK_DATA_LEN) as u8;
        let slot_idx = slot.as_u8() - 1;
        trace(|| format!("start config write: {pkg_count} chunks to {slot}"));
        self.send_until_ack(
            "start config write",
            &xinput::cmd_start_write_config(pkg_count, slot_idx),
            |r| matches!(r, xinput::XInputResponse::StartWriteConfigAck),
        )?;

        for (idx, slice) in blob.bytes[..write_len]
            .chunks_exact(CHUNK_DATA_LEN)
            .enumerate()
        {
            let mut chunk = [0u8; CHUNK_DATA_LEN];
            chunk.copy_from_slice(slice);
            let pkg_idx = idx as u8;
            let expected_ack = pkg_idx.saturating_add(1);
            let pkt = xinput::cmd_write_config_chunk(pkg_idx, &chunk);
            self.send_chunk_with_retry("config", pkg_idx, &pkt, |r| {
                matches!(r, xinput::XInputResponse::WriteConfigChunkAck { pkg_idx: p } if *p == expected_ack)
            })?;
        }

        if let Some(led) = &blob.led_bytes {
            if led.len() == NEW_LED_LEN {
                if !CONFIG_TO_LED_SETTLE.is_zero() {
                    std::thread::sleep(CONFIG_TO_LED_SETTLE);
                }
                trace(|| "start LED write".to_string());
                self.send_until_ack(
                    "start LED write",
                    &xinput::cmd_start_write_led(slot_idx, NEW_LED_PACKAGES as u8),
                    |r| matches!(r, xinput::XInputResponse::StartWriteLedAck),
                )?;

                for (idx, slice) in led.chunks_exact(CHUNK_DATA_LEN).enumerate() {
                    let mut chunk = [0u8; CHUNK_DATA_LEN];
                    chunk.copy_from_slice(slice);
                    let pkg_idx = idx as u8;
                    let expected_ack = pkg_idx.saturating_add(1);
                    let pkt = xinput::cmd_write_led_chunk(pkg_idx, &chunk);
                    self.send_chunk_with_retry("LED", pkg_idx, &pkt, |r| {
                        matches!(r, xinput::XInputResponse::WriteLedChunkAck { pkg_idx: p } if *p == expected_ack)
                    })?;
                }
            }
        }

        self.last_written_slot = slot;
        Ok(())
    }
}

impl<P: XInputPipe> ControllerTransport for XInputSession<P> {
    fn device_info(&self) -> Result<DeviceInfo> {
        Ok(self.info.clone())
    }

    fn read_raw_slot(&mut self, slot: Slot) -> Result<RawFlashBlob> {
        // Through the dongle the layout is only known once the controller identified itself.
        self.check_known_model()?;
        let prev = self.active_slot_idx_before_transfer();
        let mut result = self.read_raw_slot_inner(slot);
        for _ in 1..QUERY_ATTEMPTS {
            if result.is_ok() {
                break;
            }
            result = self.read_raw_slot_inner(slot);
        }
        self.restore_active_slot(prev, slot)?;
        result
    }

    fn write_raw_slot(&mut self, slot: Slot, blob: &RawFlashBlob) -> Result<()> {
        self.check_write_layout(blob)?;
        if self.via_dongle && !self.wireless_writes {
            return Err(Error::Transport(
                "profile writes over the wireless dongle are opt-in: the receiver occasionally \
                 resets after a save, which can cut a following write short. Use the USB cable, \
                 or pass --wireless (GUI: tick \"Allow profile writes over the dongle\")."
                    .into(),
            ));
        }
        // Over the dongle the controller stops answering for a few seconds after a write
        // while it saves; commands sent in that window are lost (verified on an Apex 4).
        self.wait_until_ready()?;
        let prev = self.active_slot_idx_before_transfer();
        let mut result = self.write_raw_slot_inner(slot, blob);
        if self.via_dongle {
            result = result
                .and_then(|()| self.wait_until_ready())
                .and_then(|()| self.verify_slot(slot, blob))
                .map_err(|e| {
                    Error::Transport(format!(
                        "writing {slot} over the wireless dongle failed, so the slot may be \
                         incomplete ({e}). Write it again (`apply` saved a backup first; \
                         `vader4ctl restore <backup> --slot {}`), ideally over the USB cable.",
                        slot.as_u8()
                    ))
                });
            self.wait_until_ready()?;
        }
        self.restore_active_slot(prev, slot)?;
        result
    }

    fn allow_wireless_writes(&mut self, allow: bool) {
        self.wireless_writes = allow;
    }

    fn save_flash(&mut self) -> Result<()> {
        trace(|| "save_flash".to_string());
        self.send_safe(&xinput::cmd_open_key_map())?;
        self.send_safe(&xinput::cmd_close_macro())?;
        self.wait_until_ready()
    }

    fn set_active_slot(&mut self, slot: Slot) -> Result<()> {
        let slot_idx = slot.as_u8() - 1;
        let status = self.request(&xinput::cmd_switch_config(slot_idx), |resp| match *resp {
            xinput::XInputResponse::SwitchConfigAck { status } => Some(status),
            _ => None,
        })?;
        match status {
            Some(s) if s == self.switch_ok_status() => {
                self.info.active_slot = slot;
                Ok(())
            }
            Some(_) => Err(Error::Transport(format!(
                "controller rejected switching to {slot}"
            ))),
            None => Err(Error::Transport(format!("timed out switching to {slot}"))),
        }
    }

    fn upload_screen_frames(
        &mut self,
        frames: &[Vec<u8>],
        interval_ms: u32,
        progress: &mut dyn FnMut(usize, usize),
    ) -> Result<()> {
        use crate::protocol::screen;
        if !self.v30_layout {
            return Err(Error::Transport(format!(
                "screen upload is not supported on {}",
                self.info.model
            )));
        }
        if self.via_dongle {
            // Space Station only uploads screen images over a cable; a wireless dropout
            // mid-upload could leave a half-written image.
            return Err(Error::Transport(
                "screen upload needs the USB cable; it is disabled over the wireless dongle".into(),
            ));
        }
        let plan = screen::upload_plan(frames, interval_ms)?;
        let total = plan.len();
        for (done, (packet, expected)) in plan.iter().enumerate() {
            // Space Station timeouts: start/finish 500 ms, data 1 s, end 30 s; 3 attempts each.
            let timeout = match expected.cmd {
                screen::CMD_DATA => Duration::from_millis(1000),
                screen::CMD_END => Duration::from_secs(30),
                _ => Duration::from_millis(500),
            };
            let mut acked = false;
            for _attempt in 0..3 {
                self.send_safe(packet)?;
                let deadline = Instant::now() + timeout;
                while Instant::now() < deadline {
                    let Some(report) = self.pipe.read_report(READ_TIMEOUT)? else {
                        continue;
                    };
                    let Some(ack) = screen::parse_ack(&report) else {
                        continue;
                    };
                    if ack.cmd != expected.cmd
                        || (ack.cmd == screen::CMD_DATA && ack.offset != expected.offset)
                    {
                        continue;
                    }
                    if !ack.ok {
                        return Err(Error::Transport(format!(
                            "controller rejected screen upload step 0x{:02X} (offset {}) at packet {done}/{total}",
                            ack.cmd, ack.offset
                        )));
                    }
                    acked = true;
                    break;
                }
                if acked {
                    break;
                }
            }
            // Apex 4 FW 6.8.3.7 ends the upload session on Finish without acknowledging it
            // (every frame was already committed by its acknowledged End step).
            if !acked && expected.cmd != screen::CMD_FINISH {
                return Err(Error::Transport(format!(
                    "no acknowledgement for screen upload step 0x{:02X} at packet {done}/{total}",
                    expected.cmd
                )));
            }
            progress(done + 1, total);
        }
        Ok(())
    }

    fn set_trigger_effect(
        &mut self,
        side: crate::model::TriggerSide,
        effect: &crate::model::LiveTriggerEffect,
    ) -> Result<()> {
        if !self.v30_layout {
            return Err(Error::Transport(format!(
                "live trigger effects are not supported on {}",
                self.info.model
            )));
        }
        // Preview (apply = 0), like Space Station's adapter-game path: nothing is stored.
        self.send_safe(&xinput::cmd_force_trigger(side, effect, false))
    }

    fn read_apex4_settings(&mut self) -> Result<Option<Apex4Settings>> {
        if !self.v30_layout {
            return Ok(None);
        }
        let sleep = self.request(&xinput::cmd_read_sleep_settings(), |resp| match *resp {
            xinput::XInputResponse::SleepSettings {
                sleep_timeout_min,
                quick_switch_config,
            } => Some((sleep_timeout_min, quick_switch_config)),
            _ => None,
        })?;
        let Some((sleep_timeout_min, quick_switch_config)) = sleep else {
            return Err(Error::Transport(
                "timed out reading Apex 4 sleep settings (A5 30 04)".into(),
            ));
        };

        let status_bar = self.request(&xinput::cmd_read_screen_settings(), |resp| match *resp {
            xinput::XInputResponse::ScreenSettings {
                status_bar_always_on,
            } => Some(status_bar_always_on),
            _ => None,
        })?;
        // The 2.4 GHz dongle does not relay the screen-settings query.
        Ok(Some(Apex4Settings {
            sleep_timeout_min,
            quick_switch_config,
            status_bar_always_on: status_bar,
        }))
    }

    /// Writes only the settings that differ from the controller's current values, then reads
    /// them back: the vendor setters have no acknowledgement.
    fn write_apex4_settings(&mut self, settings: &Apex4Settings) -> Result<()> {
        if !self.v30_layout {
            return Err(Error::Transport(format!(
                "Apex 4 settings are not supported on {}",
                self.info.model
            )));
        }
        settings.validate()?;
        let current = self.read_apex4_settings()?.ok_or_else(|| {
            Error::Transport("controller did not return Apex 4 settings".into())
        })?;
        let mut cmds = Vec::new();
        if current.sleep_timeout_min != settings.sleep_timeout_min {
            cmds.push(xinput::cmd_set_sleep_time(settings.sleep_timeout_min));
        }
        if current.quick_switch_config != settings.quick_switch_config {
            cmds.push(xinput::cmd_set_quick_switch(settings.quick_switch_config));
        }
        match (current.status_bar_always_on, settings.status_bar_always_on) {
            (Some(now), Some(wanted)) if now != wanted => {
                cmds.push(xinput::cmd_set_status_bar_always_on(wanted));
            }
            (None, Some(_)) => {
                return Err(Error::Transport(
                    "the screen status bar setting is not available here (over the wireless \
                     dongle it can only be changed with the USB cable)"
                        .into(),
                ));
            }
            _ => {}
        }
        if cmds.is_empty() {
            return Ok(());
        }
        for cmd in cmds {
            self.send_safe(&cmd)?;
            std::thread::sleep(SETTING_WRITE_GAP);
        }
        let after = self.read_apex4_settings()?.ok_or_else(|| {
            Error::Transport("controller did not return Apex 4 settings".into())
        })?;
        let wanted = Apex4Settings {
            status_bar_always_on: settings.status_bar_always_on.or(after.status_bar_always_on),
            ..*settings
        };
        if after != wanted {
            return Err(Error::Transport(format!(
                "controller did not apply all settings: wanted {settings:?}, read back {after:?}"
            )));
        }
        Ok(())
    }

    fn read_global_settings(&mut self) -> Result<Option<GlobalSettings>> {
        if self.v30_layout {
            // Apex 4 does not answer the XInput `80, 7` FuncSetConfig query.
            return Ok(None);
        }
        self.send_safe(&xinput::cmd_get_func_config())?;
        let deadline = Instant::now() + QUERY_TIMEOUT;
        while Instant::now() < deadline {
            if let Some(xinput::XInputResponse::FuncSettings { raw }) = self.read_packet()? {
                return Ok(Some(GlobalSettings::from_bytes(&raw)));
            }
        }
        Ok(None)
    }

    fn write_global_settings(&mut self, settings: &GlobalSettings) -> Result<()> {
        self.check_known_model()?;
        if self.v30_layout {
            return Err(Error::Transport(format!(
                "global settings are not supported on {} (FuncSetConfig is unverified on this model)",
                self.info.model
            )));
        }
        let (rate_wire, res_wire) = encode_global_setting_codes(settings)?;
        let cmds = [
            xinput::cmd_set_func_config(8, u8::from(!settings.trigger_anti_jitter)),
            xinput::cmd_set_func_config(9, u8::from(!settings.stick_auto_correct)),
            xinput::cmd_set_func_config(10, rate_wire),
            xinput::cmd_set_func_config(11, res_wire),
            xinput::cmd_set_func_config(13, settings.stick_center_sensitivity),
            xinput::cmd_set_func_config(14, u8::from(!settings.stick_rebounce_algorithm)),
            xinput::cmd_set_func_config(16, settings.round_type),
            xinput::cmd_set_sleep_time(settings.sleep_timeout_min),
        ];
        for cmd in cmds {
            self.send_safe(&cmd)?;
        }
        Ok(())
    }
}

/// Linux libusb (`rusb`) Interrupt OUT/IN pipe for wired XInput (`045E:028E`, `FLYDIGI_VADER4` / `Flydigi APEX 4`).
#[cfg(all(target_os = "linux", feature = "usb"))]
pub struct RusbXInputPipe {
    handle: rusb::DeviceHandle<rusb::Context>,
    ep_in: u8,
    ep_out: u8,
    iface: u8,
}

#[cfg(all(target_os = "linux", feature = "usb"))]
impl RusbXInputPipe {
    /// Discovers a wired Vader 4 Pro / Apex 4 XInput interface via libusb and claims interface 0.
    pub fn open() -> Result<(Self, Option<String>)> {
        use rusb::{Direction, TransferType, UsbContext};

        use crate::protocol::is_supported_xinput_serial;

        let ctx = rusb::Context::new().map_err(|e| Error::Transport(e.to_string()))?;
        let devices = ctx.devices().map_err(|e| Error::Transport(e.to_string()))?;
        let mut last_err: Option<Error> = None;

        for dev in devices.iter() {
            let Ok(desc) = dev.device_descriptor() else {
                continue;
            };
            if desc.vendor_id() != VID_XINPUT || desc.product_id() != PID_XINPUT {
                continue;
            }
            let handle = match dev.open() {
                Ok(handle) => handle,
                Err(e) => {
                    last_err = Some(Error::Transport(e.to_string()));
                    continue;
                }
            };
            let serial = handle
                .read_serial_number_string_ascii(&desc)
                .ok();
            if !serial
                .as_deref()
                .is_some_and(is_supported_xinput_serial)
            {
                continue;
            }

            let config = dev
                .active_config_descriptor()
                .map_err(|e| Error::Transport(e.to_string()))?;
            let iface = 0u8;
            let mut ep_in = None;
            let mut ep_out = None;
            for interface in config.interfaces() {
                if interface.number() != iface {
                    continue;
                }
                for iface_desc in interface.descriptors() {
                    for ep in iface_desc.endpoint_descriptors() {
                        if ep.transfer_type() == TransferType::Interrupt {
                            match ep.direction() {
                                Direction::In if ep_in.is_none() => ep_in = Some(ep.address()),
                                Direction::Out if ep_out.is_none() => ep_out = Some(ep.address()),
                                _ => {}
                            }
                        }
                    }
                }
            }
            let (Some(ep_in), Some(ep_out)) = (ep_in, ep_out) else {
                continue;
            };

            let _ = handle.set_auto_detach_kernel_driver(true);
            handle
                .claim_interface(iface)
                .map_err(|e| Error::Transport(e.to_string()))?;

            return Ok((
                Self {
                    handle,
                    ep_in,
                    ep_out,
                    iface,
                },
                serial,
            ));
        }

        Err(last_err.unwrap_or(Error::DeviceNotFound))
    }
}

#[cfg(all(target_os = "linux", feature = "usb"))]
impl XInputPipe for RusbXInputPipe {
    fn write_cmd(&mut self, packet: &[u8]) -> Result<()> {
        let written = self
            .handle
            .write_interrupt(self.ep_out, packet, Duration::from_millis(500))
            .map_err(|e| Error::Transport(e.to_string()))?;
        if written == 0 {
            return Err(Error::Transport(
                "zero bytes written to libusb interrupt endpoint".into(),
            ));
        }
        Ok(())
    }

    fn read_report(&mut self, timeout: Duration) -> Result<Option<[u8; RESPONSE_LEN]>> {
        let mut buf = [0u8; 64];
        match self.handle.read_interrupt(self.ep_in, &mut buf, timeout) {
            Ok(n) if n >= RESPONSE_LEN => {
                let mut out = [0u8; RESPONSE_LEN];
                out.copy_from_slice(&buf[..RESPONSE_LEN]);
                Ok(Some(out))
            }
            Ok(_) => Ok(None),
            Err(rusb::Error::Timeout) => Ok(None),
            Err(e) => Err(Error::Transport(e.to_string())),
        }
    }
}

#[cfg(all(target_os = "linux", feature = "usb"))]
impl Drop for RusbXInputPipe {
    fn drop(&mut self) {
        let _ = self.handle.release_interface(self.iface);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use super::*;
    use crate::protocol::{DEVICE_ID_APEX4, DEVICE_ID_VADER4, XINPUT_PREFIX};

    struct MockXInputPipe {
        tx_log: Vec<Vec<u8>>,
        rx_queue: VecDeque<[u8; RESPONSE_LEN]>,
        device_id: u8,
        config_packages: usize,
        /// Apex 4 settings state: (sleep minutes, quick-switch, status bar raw byte)
        apex_settings: (u8, u8, u8),
    }

    impl MockXInputPipe {
        fn new() -> Self {
            Self {
                tx_log: Vec::new(),
                rx_queue: VecDeque::new(),
                device_id: DEVICE_ID_VADER4,
                config_packages: V31_READ_PACKAGES,
                apex_settings: (15, 0, 0),
            }
        }

        fn apex4() -> Self {
            Self {
                device_id: DEVICE_ID_APEX4,
                config_packages: V30_PACKAGES,
                ..Self::new()
            }
        }

        fn push_resp(&mut self, sub_cmd: u8, payload: &[u8]) {
            let mut pkt = [0u8; RESPONSE_LEN];
            pkt[14] = XINPUT_PREFIX;
            pkt[15] = sub_cmd;
            let len = payload.len().min(RESPONSE_LEN - 16);
            pkt[16..16 + len].copy_from_slice(&payload[..len]);
            self.rx_queue.push_back(pkt);
        }
    }

    impl XInputPipe for MockXInputPipe {
        fn write_cmd(&mut self, packet: &[u8]) -> Result<()> {
            let cmd = packet.to_vec();
            let sub = cmd[1];
            match sub {
                16 => self.push_resp(
                    16,
                    &[self.device_id, 0xAA, 0xBB, 0xCC, 0xDD, 0x59, 0x69, 100, 1, 1, 1, 2],
                ),
                33 => {
                    for idx in 0..self.config_packages as u8 {
                        let mut p = [idx; 11];
                        p[0] = idx;
                        self.push_resp(34, &p);
                    }
                }
                38 => {
                    for idx in 0..NEW_LED_PACKAGES as u8 {
                        let mut p = [idx.wrapping_add(10); 11];
                        p[0] = idx;
                        self.push_resp(39, &p);
                    }
                }
                37 => self.push_resp(37, &[]),
                36 => self.push_resp(36, &[cmd[13].saturating_add(1)]),
                42 => self.push_resp(42, &[]),
                41 => self.push_resp(41, &[cmd[13].saturating_add(1)]),
                48 if self.device_id == DEVICE_ID_APEX4 => match cmd[2] {
                    4 => {
                        let (sleep, quick, _) = self.apex_settings;
                        self.push_resp(48, &[4, sleep, quick]);
                    }
                    2 => self.push_resp(48, &[2, self.apex_settings.2]),
                    5 => self.apex_settings.0 = cmd[3],
                    3 => self.apex_settings.2 = cmd[3],
                    _ => {}
                },
                162 if self.device_id == DEVICE_ID_APEX4 => self.apex_settings.1 = cmd[2],
                80 => match cmd[2] {
                    2 => self.push_resp(80, &[2, 0x00, 0x2A, cmd[3]]),
                    3 => self.push_resp(80, &[3, 1]),
                    5 => {
                        let ok = if self.device_id == DEVICE_ID_APEX4 { 1 } else { 0 };
                        self.push_resp(80, &[5, ok]);
                    }
                    7 => self.push_resp(80, &[7, 1, 0, 0, 15, 1, 2, 3, 14, 0, 1]),
                    _ => {}
                },
                _ => {}
            }
            self.tx_log.push(cmd);
            Ok(())
        }

        fn read_report(&mut self, _timeout: Duration) -> Result<Option<[u8; RESPONSE_LEN]>> {
            Ok(self.rx_queue.pop_front())
        }
    }

    #[test]
    fn xinput_session_reads_writes_saves_switches_and_configures_global() {
        let pipe = MockXInputPipe::new();
        let mut session = XInputSession::new(pipe, Some("FLYDIGI_VADER4".into()));

        let info = session.device_info().expect("device_info");
        assert_eq!(info.mode, ConnectionMode::WiredXInput);
        assert_eq!(info.firmware_version, "6.9.5.9");
        assert_eq!(info.active_slot, Slot::Slot3);

        let blob = session.read_raw_slot(Slot::Slot2).expect("read_raw_slot");
        assert_eq!(blob.bytes.len(), V31_READ_PACKAGES * CHUNK_DATA_LEN);
        assert_eq!(blob.bytes[0], 0);
        assert_eq!(blob.bytes[830], 83);
        assert_eq!(blob.led_bytes.as_ref().map(Vec::len), Some(NEW_LED_LEN));

        session
            .write_raw_slot(Slot::Slot2, &blob)
            .expect("write_raw_slot");
        let start_pkt = session
            .pipe
            .tx_log
            .iter()
            .find(|p| p[1] == 37)
            .expect("start write packet");
        assert_eq!(start_pkt[2], V31_READ_PACKAGES as u8);
        session.save_flash().expect("save_flash");

        // Verify OpenKeyMap (24, 2) + CloseMacro (25) finalization on full write
        assert!(session.pipe.tx_log.iter().any(|p| p[1] == 24 && p[2] == 2));
        assert!(session.pipe.tx_log.iter().any(|p| p[1] == 25));

        session.set_active_slot(Slot::Slot4).expect("set_active_slot");
        assert_eq!(session.device_info().unwrap().active_slot, Slot::Slot4);

        let gs = session
            .read_global_settings()
            .expect("read_global_settings")
            .expect("Some(gs)");
        assert_eq!(gs.polling_rate_hz, 500);
        assert_eq!(gs.stick_resolution_bits, 12);

        session
            .write_global_settings(&gs)
            .expect("write_global_settings");
        assert!(session.pipe.tx_log.iter().any(|p| p[1] == 80 && p[2] == 10 && p[3] == 2));
        assert!(session.pipe.tx_log.iter().any(|p| p[1] == 48 && p[2] == 5 && p[3] == 15));
    }

    #[test]
    fn xinput_session_handles_apex4_v30_layout() {
        let pipe = MockXInputPipe::apex4();
        let mut session = XInputSession::new(pipe, Some("Flydigi APEX 4".into()));

        let info = session.device_info().expect("device_info");
        assert_eq!(info.model, "Flydigi Apex 4 (DeviceId 84)");

        let blob = session.read_raw_slot(Slot::Slot1).expect("read_raw_slot");
        assert_eq!(blob.bytes.len(), V30_CONFIG_LEN);
        assert!(blob.is_v30());

        session
            .write_raw_slot(Slot::Slot1, &blob)
            .expect("write_raw_slot");
        let start_pkt = session
            .pipe
            .tx_log
            .iter()
            .find(|p| p[1] == 37)
            .expect("start write packet");
        assert_eq!(start_pkt[2], V30_PACKAGES as u8);
        let chunks_sent = session.pipe.tx_log.iter().filter(|p| p[1] == 36).count();
        assert_eq!(chunks_sent, V30_PACKAGES);

        // A V3.1-sized profile must never be written to a V3.0 controller.
        let v31 = RawFlashBlob::new(vec![0u8; V31_CONFIG_READ_LEN]);
        assert!(session.write_raw_slot(Slot::Slot1, &v31).is_err());

        // Mock reports Slot 3 active; touching Slot 1 must switch back to it (idx 2).
        let switch_backs = session
            .pipe
            .tx_log
            .iter()
            .filter(|p| p[1] == 80 && p[2] == 5 && p[3] == 2)
            .count();
        assert_eq!(switch_backs, 2, "one switch-back after the read, one after the write");

        // Apex 4 acknowledges a successful switch with status 1.
        session.set_active_slot(Slot::Slot4).expect("set_active_slot");
        assert_eq!(session.device_info().unwrap().active_slot, Slot::Slot4);

        assert_eq!(session.read_global_settings().expect("read"), None);
        assert!(session.pipe.tx_log.iter().all(|p| !(p[1] == 80 && p[2] == 7)));
    }

    #[test]
    fn apex4_settings_read_write_and_verify() {
        let mut session = XInputSession::new(MockXInputPipe::apex4(), Some("Flydigi APEX 4".into()));
        let current = session.read_apex4_settings().expect("read").expect("Some");
        assert_eq!(
            current,
            Apex4Settings {
                sleep_timeout_min: 15,
                quick_switch_config: false,
                status_bar_always_on: Some(true),
            }
        );

        let wanted = Apex4Settings {
            sleep_timeout_min: 60,
            quick_switch_config: true,
            status_bar_always_on: Some(false),
        };
        session.write_apex4_settings(&wanted).expect("write");
        assert_eq!(session.read_apex4_settings().expect("read"), Some(wanted));
        let log = &session.pipe.tx_log;
        assert!(log.iter().any(|p| p[1..4] == [48, 5, 60]), "sleep A5 30 05 3C");
        assert!(log.iter().any(|p| p[1..3] == [162, 1]), "quick-switch A5 A2 01");
        assert!(log.iter().any(|p| p[1..4] == [48, 3, 1]), "status bar off A5 30 03 01");

        // Unsupported sleep values are rejected before anything is sent.
        let sent = session.pipe.tx_log.len();
        let bad = Apex4Settings {
            sleep_timeout_min: 30,
            ..wanted
        };
        assert!(session.write_apex4_settings(&bad).is_err());
        assert_eq!(session.pipe.tx_log.len(), sent);
    }

    #[test]
    fn vader4_has_no_apex4_settings() {
        let mut session = XInputSession::new(MockXInputPipe::new(), Some("FLYDIGI_VADER4".into()));
        assert_eq!(session.read_apex4_settings().expect("read"), None);
        let any = Apex4Settings {
            sleep_timeout_min: 15,
            quick_switch_config: false,
            status_bar_always_on: Some(true),
        };
        assert!(session.write_apex4_settings(&any).is_err());
    }

    #[test]
    fn dongle_session_takes_model_from_gamepad_info() {
        let mut session =
            XInputSession::new(MockXInputPipe::apex4(), Some("Flydigi VADER3".into()));
        let info = session.device_info().expect("info");
        assert_eq!(info.model, "Flydigi Apex 4 (DeviceId 84, via dongle)");
        assert_eq!(info.mode, ConnectionMode::WirelessDongle);

        let blob = session.read_raw_slot(Slot::Slot1).expect("read over dongle");
        assert!(blob.is_v30());
        // Refused unless the user opted in.
        assert!(session.write_raw_slot(Slot::Slot1, &blob).is_err());
        assert!(!session.pipe.tx_log.iter().any(|p| p[1] == 37), "nothing written");
        session.allow_wireless_writes(true);
        session.write_raw_slot(Slot::Slot1, &blob).expect("write over dongle");
        // Waits for the controller to answer again before and after the write.
        let start = session.pipe.tx_log.iter().position(|p| p[1] == 37).expect("start");
        assert_eq!(session.pipe.tx_log[start - 2][1], 16, "ready check before the write");

        let frame = crate::protocol::screen::encode_frame_rgb888(&vec![0; 160 * 80 * 3])
            .expect("frame");
        assert!(session.upload_screen_frames(&[frame], 0, &mut |_, _| {}).is_err());
    }

    #[test]
    fn dongle_refuses_writes_for_unknown_controller() {
        let mut pipe = MockXInputPipe::new();
        pipe.device_id = 0x33; // some other Flydigi controller behind the receiver
        let mut session = XInputSession::new(pipe, Some("Flydigi VADER3".into()));
        assert_eq!(
            session.device_info().expect("info").model,
            "Flydigi Controller (DeviceId 51, via dongle)"
        );
        let blob = RawFlashBlob::new(vec![0u8; V31_CONFIG_READ_LEN]);
        assert!(session.write_raw_slot(Slot::Slot1, &blob).is_err());
        assert!(!session.pipe.tx_log.iter().any(|p| p[1] == 37), "nothing written");
    }

    #[test]
    fn slot_read_ignores_stale_chunks_from_an_earlier_transfer() {
        let mut session = XInputSession::new(MockXInputPipe::apex4(), Some("Flydigi VADER3".into()));
        let clean = session.read_raw_slot(Slot::Slot2).expect("clean read");
        // A repeated last chunk (index 78) from a previous transfer is still queued.
        session.pipe.push_resp(34, &[78, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE]);
        session.pipe.push_resp(39, &[49, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE, 0xEE]);
        let again = session.read_raw_slot(Slot::Slot2).expect("read with stale chunk queued");
        assert_eq!(again, clean);
    }
}

