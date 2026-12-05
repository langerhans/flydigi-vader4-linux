//! Apex 4 screen image upload (Flydigi Space Station `UploadPicCommandK2Factory`).
//!
//! The screen shows 160×80 frames. Each frame is a 4-byte LVGL v8 image header followed by
//! RGB565 pixels, high byte first (25 604 bytes). Up to 35 frames form an animation.
//!
//! Upload, per frame `i` (1-based) of `n`:
//! 1. Start  `A5 D0 09 01 <n > 1> <n> <i> <interval/100 ms> 64 04 <sum[1..10]>`
//! 2. Data   `A5 D1 <offHi> <offLo> <26 bytes> <sum[1..30]>` × 985 (last chunk zero-padded)
//! 3. End    `A5 D2 07 01 <i> 64 04 00 <sum[1..8]>` (the controller commits the frame; slow)
//!
//! then once: Finish `A5 D3 07 01 <n> 64 04 00 <sum[1..8]>`. (Apex 4 FW 6.8.3.7 does not
//! acknowledge Finish; it simply leaves upload mode.)
//! Every step is acknowledged with a `5A A5 <cmd> <len> <status> [offHi offLo] <sum>` frame at
//! `report[14..]` (verified on an Apex 4; matches Space Station's `IsAck`: command at `[16]`,
//! status at `[18]`, data offset at `[19..21]`). `status == 0` is success. The controller keeps
//! repeating its latest reply, so acks must be matched by command and offset.

use crate::{Error, Result};

pub const SCREEN_WIDTH: usize = 160;
pub const SCREEN_HEIGHT: usize = 80;
/// LVGL v8 header: colour format 4 (true colour), w = 160, h = 80.
pub const LVGL_HEADER: [u8; 4] = [0x04, 0x80, 0x02, 0x0A];
pub const FRAME_BYTES: usize = LVGL_HEADER.len() + SCREEN_WIDTH * SCREEN_HEIGHT * 2;
/// Maximum number of animation frames Space Station uploads to an Apex 4.
pub const MAX_FRAMES: usize = 35;
/// Payload bytes per data packet over wired XInput (`32 - 6`).
pub const DATA_CHUNK: usize = 26;
/// Longest frame interval Space Station accepts.
pub const MAX_INTERVAL_MS: u32 = 2500;

pub const CMD_START: u8 = 0xD0;
pub const CMD_DATA: u8 = 0xD1;
pub const CMD_END: u8 = 0xD2;
pub const CMD_FINISH: u8 = 0xD3;

const PIC_ID: u8 = 1;
const SIZE_HI: u8 = (FRAME_BYTES >> 8) as u8;
const SIZE_LO: u8 = (FRAME_BYTES & 0xFF) as u8;

/// 8-bit additive checksum over `buf[start..end]` (`ByteExtension.Crc`).
fn sum(buf: &[u8], start: usize, end: usize) -> u8 {
    buf[start..end].iter().fold(0u8, |acc, &b| acc.wrapping_add(b))
}

/// Encodes 160×80 RGB888 pixels (row-major, 3 bytes per pixel) into one screen frame.
pub fn encode_frame_rgb888(rgb: &[u8]) -> Result<Vec<u8>> {
    let expected = SCREEN_WIDTH * SCREEN_HEIGHT * 3;
    if rgb.len() != expected {
        return Err(Error::Validation(format!(
            "screen frame needs {expected} RGB bytes (160x80), got {}",
            rgb.len()
        )));
    }
    let mut out = Vec::with_capacity(FRAME_BYTES);
    out.extend_from_slice(&LVGL_HEADER);
    for px in rgb.as_chunks::<3>().0 {
        let (r, g, b) = (u16::from(px[0]), u16::from(px[1]), u16::from(px[2]));
        let v = ((r >> 3) << 11) | ((g >> 2) << 5) | (b >> 3);
        out.extend_from_slice(&v.to_be_bytes());
    }
    Ok(out)
}

/// Decodes one screen frame back to RGB888 (for previews and tests).
pub fn decode_frame_rgb888(frame: &[u8]) -> Result<Vec<u8>> {
    validate_frame(frame)?;
    let mut out = Vec::with_capacity(SCREEN_WIDTH * SCREEN_HEIGHT * 3);
    for px in frame[LVGL_HEADER.len()..].as_chunks::<2>().0 {
        let v = u16::from_be_bytes([px[0], px[1]]);
        let r = ((v >> 11) & 0x1F) as u32;
        let g = ((v >> 5) & 0x3F) as u32;
        let b = (v & 0x1F) as u32;
        out.extend_from_slice(&[(r * 255 / 31) as u8, (g * 255 / 63) as u8, (b * 255 / 31) as u8]);
    }
    Ok(out)
}

fn validate_frame(frame: &[u8]) -> Result<()> {
    if frame.len() != FRAME_BYTES || frame[..4] != LVGL_HEADER {
        return Err(Error::Validation(format!(
            "screen frame must be {FRAME_BYTES} bytes starting with the 160x80 LVGL header"
        )));
    }
    Ok(())
}

/// Splits a raw image file (like Space Station's `default_screen_image_84.bin`) into frames.
pub fn frames_from_bin(raw: &[u8]) -> Result<Vec<Vec<u8>>> {
    if raw.is_empty() || !raw.len().is_multiple_of(FRAME_BYTES) {
        return Err(Error::Validation(format!(
            "raw screen image must be a multiple of {FRAME_BYTES} bytes, got {}",
            raw.len()
        )));
    }
    let frames: Vec<Vec<u8>> = raw.as_chunks::<FRAME_BYTES>().0.iter().map(|f| f.to_vec()).collect();
    validate_frames(&frames)?;
    Ok(frames)
}

/// Checks frame count and every frame's size and header.
pub fn validate_frames(frames: &[Vec<u8>]) -> Result<()> {
    if frames.is_empty() || frames.len() > MAX_FRAMES {
        return Err(Error::Validation(format!(
            "screen animations need 1..={MAX_FRAMES} frames, got {}",
            frames.len()
        )));
    }
    frames.iter().try_for_each(|f| validate_frame(f))
}

/// Frame interval byte: Space Station sends `interval_ms / 100`.
pub fn period_byte(interval_ms: u32) -> u8 {
    (interval_ms.min(MAX_INTERVAL_MS) / 100) as u8
}

pub fn cmd_start(frame_idx: u8, frame_count: u8, period: u8) -> [u8; 15] {
    let mut c = [0u8; 15];
    c[..10].copy_from_slice(&[
        0xA5,
        CMD_START,
        9,
        PIC_ID,
        u8::from(frame_count > 1),
        frame_count,
        frame_idx,
        period,
        SIZE_HI,
        SIZE_LO,
    ]);
    c[10] = sum(&c, 1, 10);
    c[14] = sum(&c, 0, 14);
    c
}

/// One data packet (31 bytes). `chunk` is at most [`DATA_CHUNK`] bytes; it is zero-padded.
pub fn cmd_data(offset: u16, chunk: &[u8]) -> [u8; DATA_CHUNK + 5] {
    let mut c = [0u8; DATA_CHUNK + 5];
    c[0] = 0xA5;
    c[1] = CMD_DATA;
    c[2..4].copy_from_slice(&offset.to_be_bytes());
    c[4..4 + chunk.len()].copy_from_slice(chunk);
    c[DATA_CHUNK + 4] = sum(&c, 1, DATA_CHUNK + 4);
    c
}

fn cmd_tail(cmd: u8, value: u8) -> [u8; 15] {
    let mut c = [0u8; 15];
    c[..8].copy_from_slice(&[0xA5, cmd, 7, PIC_ID, value, SIZE_HI, SIZE_LO, 0]);
    c[8] = sum(&c, 1, 8);
    c[14] = sum(&c, 0, 14);
    c
}

pub fn cmd_end(frame_idx: u8) -> [u8; 15] {
    cmd_tail(CMD_END, frame_idx)
}

pub fn cmd_finish(frame_count: u8) -> [u8; 15] {
    cmd_tail(CMD_FINISH, frame_count)
}

/// Acknowledgement of an upload step, parsed from a 32-byte input report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UploadAck {
    pub cmd: u8,
    pub ok: bool,
    /// Offset echoed by data acks (`report[19..21]`); 0 for other steps.
    pub offset: u16,
}

pub fn parse_ack(report: &[u8]) -> Option<UploadAck> {
    if report.len() < 21 || report[14] != 0x5A || report[15] != 0xA5 {
        return None;
    }
    let cmd = report[16];
    if !(CMD_START..=CMD_FINISH).contains(&cmd) {
        return None;
    }
    let offset = if cmd == CMD_DATA {
        u16::from_be_bytes([report[19], report[20]])
    } else {
        0
    };
    Some(UploadAck {
        cmd,
        ok: report[18] == 0,
        offset,
    })
}

/// Every packet of a full upload, in order, with the ack it expects.
pub fn upload_plan(frames: &[Vec<u8>], interval_ms: u32) -> Result<Vec<(Vec<u8>, UploadAck)>> {
    validate_frames(frames)?;
    let count = frames.len() as u8;
    let period = period_byte(interval_ms);
    let ack = |cmd, offset| UploadAck { cmd, ok: true, offset };
    let mut plan = Vec::new();
    for (i, frame) in frames.iter().enumerate() {
        let idx = (i + 1) as u8;
        plan.push((cmd_start(idx, count, period).to_vec(), ack(CMD_START, 0)));
        for (n, chunk) in frame.chunks(DATA_CHUNK).enumerate() {
            let offset = (n * DATA_CHUNK) as u16;
            plan.push((cmd_data(offset, chunk).to_vec(), ack(CMD_DATA, offset)));
        }
        plan.push((cmd_end(idx).to_vec(), ack(CMD_END, 0)));
    }
    plan.push((cmd_finish(count).to_vec(), ack(CMD_FINISH, 0)));
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_size_and_header_match_factory_file() {
        assert_eq!(FRAME_BYTES, 25_604);
        assert_eq!((SIZE_HI, SIZE_LO), (0x64, 0x04));
        let header = u32::from_le_bytes(LVGL_HEADER);
        assert_eq!(header & 0x1F, 4, "true colour");
        assert_eq!((header >> 10) & 0x7FF, 160);
        assert_eq!((header >> 21) & 0x7FF, 80);
    }

    #[test]
    fn rgb565_is_high_byte_first_and_roundtrips_primaries() {
        let mut rgb = vec![0u8; SCREEN_WIDTH * SCREEN_HEIGHT * 3];
        rgb[..3].copy_from_slice(&[255, 0, 0]);
        rgb[3..6].copy_from_slice(&[0, 0, 255]);
        let frame = encode_frame_rgb888(&rgb).expect("encode");
        assert_eq!(&frame[4..6], &[0xF8, 0x00], "red");
        assert_eq!(&frame[6..8], &[0x00, 0x1F], "blue");
        let back = decode_frame_rgb888(&frame).expect("decode");
        assert_eq!(&back[..6], &[255, 0, 0, 0, 0, 255]);
    }

    #[test]
    fn command_bytes_match_vendor_layout() {
        let start = cmd_start(1, 35, 0);
        assert_eq!(&start[..10], &[0xA5, 0xD0, 9, 1, 1, 35, 1, 0, 0x64, 0x04]);
        assert_eq!(start[10], (0xD0u32 + 9 + 1 + 1 + 35 + 1 + 0x64 + 4) as u8);

        let data = cmd_data(0x0102, &[0xAA; 20]);
        assert_eq!(data.len(), 31);
        assert_eq!(&data[..4], &[0xA5, 0xD1, 0x01, 0x02]);
        assert_eq!(&data[24..30], &[0; 6], "short chunk is zero-padded");
        let expected: u32 = 0xD1 + 1 + 2 + 20 * 0xAA;
        assert_eq!(data[30], expected as u8);

        assert_eq!(&cmd_end(3)[..9], &[0xA5, 0xD2, 7, 1, 3, 0x64, 0x04, 0, (0xD2u32 + 7 + 1 + 3 + 0x64 + 4) as u8]);
        assert_eq!(&cmd_finish(35)[..8], &[0xA5, 0xD3, 7, 1, 35, 0x64, 0x04, 0]);
        assert_eq!(cmd_start(1, 1, 5)[4], 0, "single frame is not multi");
    }

    #[test]
    fn upload_plan_has_985_data_packets_per_frame() {
        let frame = encode_frame_rgb888(&vec![0; SCREEN_WIDTH * SCREEN_HEIGHT * 3]).expect("encode");
        let plan = upload_plan(&[frame.clone(), frame], 200).expect("plan");
        assert_eq!(plan.len(), 2 * (1 + 985 + 1) + 1);
        assert_eq!(plan[0].0[7], 2, "200 ms -> period 2");
        assert_eq!(plan[985].1, UploadAck { cmd: CMD_DATA, ok: true, offset: 984 * 26 });
        assert_eq!(plan.last().expect("finish").0[1], CMD_FINISH);
    }

    #[test]
    fn rejects_bad_frames() {
        assert!(frames_from_bin(&[0u8; 100]).is_err());
        assert!(validate_frames(&vec![vec![0u8; FRAME_BYTES]; 1]).is_err(), "missing header");
        let frame = encode_frame_rgb888(&vec![0; SCREEN_WIDTH * SCREEN_HEIGHT * 3]).expect("encode");
        assert!(validate_frames(&vec![frame; MAX_FRAMES + 1]).is_err());
    }

    #[test]
    fn parses_upload_acks_captured_from_apex4() {
        let report = |tail: &[u8]| {
            let mut r = [0u8; 32];
            r[14..14 + tail.len()].copy_from_slice(tail);
            r
        };
        // Captured live (FW 6.8.3.7): start ack, data ack for offset 26.
        let start = report(&[0x5A, 0xA5, 0xD0, 0x03, 0x00, 0xD3]);
        assert_eq!(parse_ack(&start), Some(UploadAck { cmd: CMD_START, ok: true, offset: 0 }));
        let data = report(&[0x5A, 0xA5, 0xD1, 0x05, 0x00, 0x00, 0x1A, 0xF0]);
        assert_eq!(parse_ack(&data), Some(UploadAck { cmd: CMD_DATA, ok: true, offset: 26 }));
        let failed = report(&[0x5A, 0xA5, 0xD2, 0x03, 0x01, 0xD6]);
        assert!(!parse_ack(&failed).expect("ack").ok);
        // Ordinary vendor replies / input reports are not upload acks.
        let mut other = [0u8; 32];
        other[14] = 0xA5;
        other[15] = 0x30;
        assert_eq!(parse_ack(&other), None);
    }
}
