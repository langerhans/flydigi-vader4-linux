//! Controller operations run on a worker thread so the UI never freezes (wireless writes take
//! ~10 s, screen uploads up to a few minutes). The transport moves into the job and comes back
//! with the result.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;

use eframe::egui;
use vader4_core::model::{DeviceInfo, LiveTriggerEffect, Profile, Slot, TriggerSide};
use vader4_core::protocol::codec::Vader4Codec;
use vader4_core::protocol::{Apex4Settings, GlobalSettings, RawFlashBlob};
use vader4_core::transport::usb::WiredUsbTransport;
use vader4_core::transport::ControllerTransport;
use vader4_core::Result;

pub type Transport = Box<dyn ControllerTransport + Send>;

pub enum Job {
    Connect,
    ReadSlot(Slot),
    Apply {
        slot: Slot,
        profile: Box<Profile>,
        backup_dir: PathBuf,
        wireless: bool,
    },
    BackupAll(PathBuf),
    SwitchSlot(Slot),
    ReadApexSettings,
    WriteApexSettings(Apex4Settings),
    ReadGlobal,
    WriteGlobal(GlobalSettings),
    UploadScreen {
        frames: Vec<Vec<u8>>,
        interval_ms: u32,
    },
    TriggerEffect {
        sides: Vec<TriggerSide>,
        effect: LiveTriggerEffect,
    },
    TriggerReset,
}

pub enum Outcome {
    Connected {
        info: DeviceInfo,
        apex: Option<Apex4Settings>,
        global: Option<GlobalSettings>,
        slot: Result<(Slot, RawFlashBlob)>,
    },
    SlotRead(Slot, RawFlashBlob),
    Applied {
        slot: Slot,
        encoded: RawFlashBlob,
        backup: PathBuf,
    },
    BackedUp(PathBuf),
    Switched(Slot),
    ApexSettings(Option<Apex4Settings>, String),
    GlobalSettings(Option<GlobalSettings>, String),
    Message(String),
}

/// Upload progress shared with the worker (`done`, `total`).
#[derive(Default)]
pub struct Progress {
    pub done: AtomicUsize,
    pub total: AtomicUsize,
}

impl Progress {
    pub fn fraction(&self) -> Option<f32> {
        let total = self.total.load(Ordering::Relaxed);
        (total > 0).then(|| self.done.load(Ordering::Relaxed) as f32 / total as f32)
    }
}

pub struct Running {
    pub label: String,
    pub progress: Arc<Progress>,
    rx: Receiver<(Option<Transport>, Result<Outcome>)>,
}

impl Running {
    /// Returns the transport and outcome once the job has finished.
    pub fn poll(&self) -> Option<(Option<Transport>, Result<Outcome>)> {
        self.rx.try_recv().ok()
    }
}

pub fn spawn(job: Job, transport: Option<Transport>, label: String, ctx: egui::Context) -> Running {
    let (tx, rx) = mpsc::channel();
    let progress = Arc::new(Progress::default());
    let worker_progress = Arc::clone(&progress);
    std::thread::spawn(move || {
        let (transport, result) = run(job, transport, &worker_progress);
        let _ = tx.send((transport, result));
        ctx.request_repaint();
    });
    Running {
        label,
        progress,
        rx,
    }
}

fn run(
    job: Job,
    transport: Option<Transport>,
    progress: &Progress,
) -> (Option<Transport>, Result<Outcome>) {
    if let Job::Connect = job {
        drop(transport);
        return match WiredUsbTransport::open() {
            Ok(dev) => {
                let mut t: Transport = Box::new(dev);
                let outcome = connect(&mut t);
                (Some(t), outcome)
            }
            Err(e) => (None, Err(e)),
        };
    }
    let Some(mut t) = transport else {
        return (
            None,
            Err(vader4_core::Error::Transport("no controller connected".into())),
        );
    };
    let result = run_on(&mut t, job, progress);
    (Some(t), result)
}

fn connect(t: &mut Transport) -> Result<Outcome> {
    let info = t.device_info()?;
    let apex = t.read_apex4_settings().ok().flatten();
    let global = if apex.is_some() {
        None
    } else {
        t.read_global_settings().ok().flatten()
    };
    let slot = info.active_slot;
    let read = t.read_raw_slot(slot).map(|blob| (slot, blob));
    Ok(Outcome::Connected {
        info,
        apex,
        global,
        slot: read,
    })
}

fn run_on(t: &mut Transport, job: Job, progress: &Progress) -> Result<Outcome> {
    match job {
        Job::Connect => unreachable!("handled in run"),
        Job::ReadSlot(slot) => Ok(Outcome::SlotRead(slot, t.read_raw_slot(slot)?)),
        Job::Apply {
            slot,
            profile,
            backup_dir,
            wireless,
        } => {
            let existing = t.read_raw_slot(slot)?;
            fs::create_dir_all(&backup_dir)?;
            let backup = backup_dir.join(format!("slot-{}.bin", slot.as_u8()));
            fs::write(&backup, existing.to_archive_bytes())?;
            let encoded = Vader4Codec.encode_profile_onto(&profile, Some(&existing))?;
            t.allow_wireless_writes(wireless);
            t.write_raw_slot(slot, &encoded)?;
            t.save_flash()?;
            Ok(Outcome::Applied {
                slot,
                encoded,
                backup,
            })
        }
        Job::BackupAll(dir) => {
            fs::create_dir_all(&dir)?;
            for n in 1..=4u8 {
                let slot = Slot::try_from(n).map_err(vader4_core::Error::Validation)?;
                let blob = t.read_raw_slot(slot)?;
                fs::write(dir.join(format!("slot-{n}.bin")), blob.to_archive_bytes())?;
                progress.done.store(n as usize, Ordering::Relaxed);
                progress.total.store(4, Ordering::Relaxed);
            }
            Ok(Outcome::BackedUp(dir))
        }
        Job::SwitchSlot(slot) => {
            t.set_active_slot(slot)?;
            Ok(Outcome::Switched(slot))
        }
        Job::ReadApexSettings => Ok(Outcome::ApexSettings(
            t.read_apex4_settings()?,
            "Read controller settings".into(),
        )),
        Job::WriteApexSettings(s) => {
            t.write_apex4_settings(&s)?;
            Ok(Outcome::ApexSettings(
                t.read_apex4_settings()?,
                "Saved controller settings (verified by read-back)".into(),
            ))
        }
        Job::ReadGlobal => Ok(Outcome::GlobalSettings(
            t.read_global_settings()?,
            "Read controller settings".into(),
        )),
        Job::WriteGlobal(g) => {
            t.write_global_settings(&g)?;
            Ok(Outcome::GlobalSettings(
                t.read_global_settings()?,
                "Saved controller settings".into(),
            ))
        }
        Job::UploadScreen {
            frames,
            interval_ms,
        } => {
            let n = frames.len();
            t.upload_screen_frames(&frames, interval_ms, &mut |done, total| {
                progress.done.store(done, Ordering::Relaxed);
                progress.total.store(total, Ordering::Relaxed);
            })?;
            Ok(Outcome::Message(format!(
                "Uploaded {n} screen frame(s) to the controller"
            )))
        }
        Job::TriggerEffect { sides, effect } => {
            for (i, side) in sides.iter().enumerate() {
                if i > 0 {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                t.set_trigger_effect(*side, &effect)?;
            }
            Ok(Outcome::Message(
                "Trigger preview active (not saved) - press the trigger to feel it".into(),
            ))
        }
        Job::TriggerReset => {
            let slot = t.device_info()?.active_slot;
            t.set_active_slot(slot)?;
            Ok(Outcome::Message(format!(
                "Restored the stored trigger settings of {slot}"
            )))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vader4_core::protocol::codec::ProfileCodec;
    use vader4_core::transport::MockTransport;

    fn mock_with_slots() -> Transport {
        let mut mock = MockTransport::default();
        let blob = Vader4Codec.encode_profile(&Profile::default()).expect("encode");
        for n in 1..=4u8 {
            mock.write_raw_slot(Slot::try_from(n).expect("slot"), &blob).expect("seed");
        }
        Box::new(mock)
    }

    fn tmp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("vader4-gui-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn apply_backs_up_then_writes_the_profile() {
        let progress = Progress::default();
        let dir = tmp_dir("apply");
        let profile = Profile {
            name: "GuiTest".into(),
            ..Profile::default()
        };
        let (t, result) = run(
            Job::Apply {
                slot: Slot::Slot2,
                profile: Box::new(profile.clone()),
                backup_dir: dir.clone(),
                wireless: false,
            },
            Some(mock_with_slots()),
            &progress,
        );
        let Ok(Outcome::Applied { backup, .. }) = result else {
            panic!("apply failed");
        };
        assert!(backup.exists(), "backup written before the write");
        let mut t = t.expect("transport returned");
        let blob = t.read_raw_slot(Slot::Slot2).expect("read back");
        assert_eq!(Vader4Codec.decode_profile(&blob).expect("decode").name, "GuiTest");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn backup_all_writes_four_slots_and_reports_progress() {
        let progress = Progress::default();
        let dir = tmp_dir("backup");
        let (t, result) = run(Job::BackupAll(dir.clone()), Some(mock_with_slots()), &progress);
        assert!(matches!(result, Ok(Outcome::BackedUp(_))));
        assert!(t.is_some());
        for n in 1..=4 {
            assert!(dir.join(format!("slot-{n}.bin")).exists());
        }
        assert_eq!(progress.fraction(), Some(1.0));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn jobs_without_a_transport_fail_cleanly() {
        let progress = Progress::default();
        let (t, result) = run(Job::ReadSlot(Slot::Slot1), None, &progress);
        assert!(t.is_none());
        assert!(result.is_err());
    }
}

