//! Turns image files into Apex 4 screen frames (160x80). Enabled with the `images` feature.

use std::path::Path;

use image::codecs::gif::GifDecoder;
use image::imageops::FilterType;
use image::{AnimationDecoder, DynamicImage, ImageReader, RgbImage, RgbaImage};
use super::screen::{self, FRAME_BYTES, MAX_FRAMES, MAX_INTERVAL_MS, SCREEN_HEIGHT, SCREEN_WIDTH};
use crate::{Error, Result};

/// How an image is fitted onto the 160x80 screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Fit {
    /// Fill the screen, cropping the overflow (keeps aspect ratio)
    #[default]
    Cover,
    /// Show the whole image with black bars (keeps aspect ratio)
    Contain,
    /// Stretch to 160x80
    Stretch,
}

pub struct Prepared {
    pub frames: Vec<Vec<u8>>,
    pub interval_ms: u32,
    pub notes: Vec<String>,
}

/// Loads a PNG/JPEG/GIF (or a raw `.bin` of 25604-byte frames) into screen frames.
pub fn prepare(path: &Path, fit: Fit, interval_override: Option<u32>) -> Result<Prepared> {
    let mut notes = Vec::new();
    let is_bin = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("bin"));
    let (images, mut interval_ms) = if is_bin {
        let frames = screen::frames_from_bin(&std::fs::read(path)?)?;
        let interval = interval_override.unwrap_or(0);
        return Ok(Prepared { frames, interval_ms: interval, notes });
    } else if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("gif"))
    {
        load_gif(path)?
    } else {
        let img = ImageReader::open(path)?
            .with_guessed_format()?
            .decode()
            .map_err(|e| Error::Validation(format!("cannot decode {}: {e}", path.display())))?;
        (vec![img.to_rgba8()], 0)
    };

    let mut images = images;
    if images.len() > MAX_FRAMES {
        let original = images.len();
        let step = original as f64 / MAX_FRAMES as f64;
        images = (0..MAX_FRAMES)
            .map(|i| images[(i as f64 * step) as usize].clone())
            .collect();
        interval_ms = (f64::from(interval_ms) * step).round() as u32;
        notes.push(format!(
            "animation has {original} frames; sampled down to {MAX_FRAMES} (the controller's limit)"
        ));
    }
    if let Some(ms) = interval_override {
        interval_ms = ms;
    }
    if images.len() > 1 {
        if interval_ms == 0 {
            interval_ms = 100;
        }
        if interval_ms > MAX_INTERVAL_MS {
            notes.push(format!("frame interval capped at {MAX_INTERVAL_MS} ms"));
            interval_ms = MAX_INTERVAL_MS;
        }
        if interval_ms < 100 {
            notes.push(format!(
                "the controller stores the interval in 100 ms steps; {interval_ms} ms is sent as 0 (its fastest/default speed)"
            ));
        }
    }

    let frames = images
        .iter()
        .map(|img| screen::encode_frame_rgb888(fit_to_screen(img, fit).as_raw()))
        .collect::<Result<Vec<_>>>()?;
    Ok(Prepared { frames, interval_ms, notes })
}

fn load_gif(path: &Path) -> Result<(Vec<RgbaImage>, u32)> {
    let file = std::io::BufReader::new(std::fs::File::open(path)?);
    let decoder = GifDecoder::new(file)
        .map_err(|e| Error::Validation(format!("cannot decode GIF {}: {e}", path.display())))?;
    let frames = decoder
        .into_frames()
        .collect_frames()
        .map_err(|e| Error::Validation(format!("cannot decode GIF frames: {e}")))?;
    let delays: Vec<u32> = frames
        .iter()
        .map(|f| {
            let (n, d) = f.delay().numer_denom_ms();
            n.checked_div(d).unwrap_or(0)
        })
        .collect();
    let avg = if delays.is_empty() {
        0
    } else {
        delays.iter().sum::<u32>() / delays.len() as u32
    };
    Ok((frames.into_iter().map(|f| f.into_buffer()).collect(), avg))
}

fn fit_to_screen(img: &RgbaImage, fit: Fit) -> RgbImage {
    let (sw, sh) = (SCREEN_WIDTH as u32, SCREEN_HEIGHT as u32);
    let src = DynamicImage::ImageRgba8(img.clone());
    let mut canvas = RgbaImage::from_pixel(sw, sh, image::Rgba([0, 0, 0, 255]));
    match fit {
        Fit::Stretch => {
            let r = src.resize_exact(sw, sh, FilterType::Triangle).to_rgba8();
            image::imageops::overlay(&mut canvas, &r, 0, 0);
        }
        Fit::Cover => {
            let r = src.resize_to_fill(sw, sh, FilterType::Triangle).to_rgba8();
            image::imageops::overlay(&mut canvas, &r, 0, 0);
        }
        Fit::Contain => {
            let r = src.resize(sw, sh, FilterType::Triangle).to_rgba8();
            let (rw, rh) = r.dimensions();
            let x = i64::from((sw - rw.min(sw)) / 2);
            let y = i64::from((sh - rh.min(sh)) / 2);
            image::imageops::overlay(&mut canvas, &r, x, y);
        }
    }
    DynamicImage::ImageRgba8(canvas).to_rgb8()
}

/// Writes all frames stacked vertically as a PNG (exactly what will be shown, after RGB565).
pub fn write_preview(frames: &[Vec<u8>], path: &Path) -> Result<()> {
    let (w, h) = (SCREEN_WIDTH as u32, SCREEN_HEIGHT as u32);
    let mut sheet = RgbImage::new(w, h * frames.len() as u32);
    for (i, frame) in frames.iter().enumerate() {
        debug_assert_eq!(frame.len(), FRAME_BYTES);
        let rgb = screen::decode_frame_rgb888(frame)?;
        let img = RgbImage::from_raw(w, h, rgb)
            .ok_or_else(|| Error::Validation("preview frame size mismatch".into()))?;
        image::imageops::replace(&mut sheet, &img, 0, i64::from(h) * i as i64);
    }
    sheet
        .save(path)
        .map_err(|e| Error::Validation(format!("cannot write preview {}: {e}", path.display())))
}
