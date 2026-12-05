//! Native file dialogs through the desktop's own tool (`kdialog` on KDE, otherwise `zenity`),
//! run on a thread so the UI keeps drawing. Falls back to the path text field if neither exists.

use std::path::PathBuf;
use std::process::Command;
use std::sync::mpsc::{self, Receiver};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    OpenProfile,
    SaveProfile,
    OpenImage,
}

pub struct Pending {
    pub purpose: Purpose,
    rx: Receiver<Option<PathBuf>>,
}

impl Pending {
    /// `Some(result)` once the dialog closed; the inner `None` means cancelled.
    pub fn poll(&self) -> Option<Option<PathBuf>> {
        self.rx.try_recv().ok()
    }
}

fn has(tool: &str) -> bool {
    Command::new("which")
        .arg(tool)
        .output()
        .is_ok_and(|o| o.status.success())
}

pub fn available() -> bool {
    has("kdialog") || has("zenity")
}

pub fn open(purpose: Purpose, start: &str, ctx: eframe::egui::Context) -> Pending {
    let (tx, rx) = mpsc::channel();
    let start = start.to_string();
    std::thread::spawn(move || {
        let result = run_dialog(purpose, &start);
        let _ = tx.send(result);
        ctx.request_repaint();
    });
    Pending { purpose, rx }
}

fn run_dialog(purpose: Purpose, start: &str) -> Option<PathBuf> {
    let start = if start.is_empty() { "." } else { start };
    let (kd_filter, zen_filter, title) = match purpose {
        Purpose::OpenProfile | Purpose::SaveProfile => (
            "Profiles (*.toml *.json)",
            "Profiles | *.toml *.json",
            "Controller profile",
        ),
        Purpose::OpenImage => (
            "Images (*.png *.jpg *.jpeg *.gif *.bin)",
            "Images | *.png *.jpg *.jpeg *.gif *.bin",
            "Screen image",
        ),
    };
    let output = if has("kdialog") {
        let mode = if purpose == Purpose::SaveProfile {
            "--getsavefilename"
        } else {
            "--getopenfilename"
        };
        Command::new("kdialog")
            .args(["--title", title, mode, start, kd_filter])
            .output()
            .ok()?
    } else {
        let mut cmd = Command::new("zenity");
        cmd.args(["--file-selection", "--title", title])
            .arg(format!("--file-filter={zen_filter}"))
            .arg(format!("--filename={start}"));
        if purpose == Purpose::SaveProfile {
            cmd.args(["--save", "--confirm-overwrite"]);
        }
        cmd.output().ok()?
    };
    if !output.status.success() {
        return None;
    }
    let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (!path.is_empty()).then(|| PathBuf::from(path))
}
