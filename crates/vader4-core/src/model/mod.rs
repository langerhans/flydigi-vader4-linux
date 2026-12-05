pub mod basic;
pub mod buttons;
pub mod gyro;
pub mod lighting;
pub mod macros;
pub mod sticks;
pub mod triggers;

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::{Error, Result};

pub use basic::BasicConfig;
pub use buttons::{
    ButtonAction, ButtonMapping, ButtonsConfig, MouseButton, PhysicalButton, TurboConfig, TurboMode,
};
pub use gyro::{GyroActivation, GyroConfig, GyroOutputMode};
pub use lighting::{LedMode, LightingConfig, RgbColor, RumbleConfig};
pub use macros::{MacroDefinition, MacroStep, MacroTriggerMode, MacrosConfig};
pub use sticks::{CircularityMode, CurvePoint, StickConfig, SticksConfig};
pub use triggers::{ForceFeedback, LiveTriggerEffect, TriggerConfig, TriggerSide, TriggersConfig};

/// Supported onboard profile slots (1..=4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "u8", into = "u8")]
pub enum Slot {
    Slot1 = 1,
    Slot2 = 2,
    Slot3 = 3,
    Slot4 = 4,
}

impl Slot {
    /// Returns the 1-based hardware slot index (1..=4).
    pub fn as_u8(self) -> u8 {
        self as u8
    }
}

impl TryFrom<u8> for Slot {
    type Error = String;

    fn try_from(value: u8) -> std::result::Result<Self, Self::Error> {
        match value {
            1 => Ok(Self::Slot1),
            2 => Ok(Self::Slot2),
            3 => Ok(Self::Slot3),
            4 => Ok(Self::Slot4),
            other => Err(format!("invalid slot {other}; expected 1..=4")),
        }
    }
}

impl From<Slot> for u8 {
    fn from(slot: Slot) -> Self {
        slot.as_u8()
    }
}

impl fmt::Display for Slot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Slot {}", self.as_u8())
    }
}

/// Supported wired connection modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionMode {
    WiredXInput,
    WiredDInput,
    /// Through Flydigi's 2.4 GHz receiver, which relays the wired XInput protocol.
    WirelessDongle,
}

impl fmt::Display for ConnectionMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WiredXInput => f.write_str("Wired XInput"),
            Self::WiredDInput => f.write_str("Wired DInput"),
            Self::WirelessDongle => f.write_str("Wireless (2.4 GHz dongle)"),
        }
    }
}

/// Metadata queried from a connected Vader 4 Pro controller.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub model: String,
    pub firmware_version: String,
    pub active_slot: Slot,
    pub mode: ConnectionMode,
    pub serial: Option<String>,
    pub vid: u16,
    pub pid: u16,
}

/// Complete representation of one Flydigi Vader 4 Pro onboard memory profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub schema_version: u32,
    pub name: String,
    #[serde(default)]
    pub basic: BasicConfig,
    #[serde(default)]
    pub buttons: ButtonsConfig,
    #[serde(default)]
    pub sticks: SticksConfig,
    #[serde(default)]
    pub triggers: TriggersConfig,
    #[serde(default)]
    pub macros: MacrosConfig,
    #[serde(default)]
    pub gyro: GyroConfig,
    #[serde(default)]
    pub lighting: LightingConfig,
    #[serde(default)]
    pub rumble: RumbleConfig,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            schema_version: 1,
            name: "Default".to_string(),
            basic: BasicConfig::default(),
            buttons: ButtonsConfig::default(),
            sticks: SticksConfig::default(),
            triggers: TriggersConfig::default(),
            macros: MacrosConfig::default(),
            gyro: GyroConfig::default(),
            lighting: LightingConfig::default(),
            rumble: RumbleConfig::default(),
        }
    }
}

impl Profile {
    /// Validates all fields against known hardware bounds and cross-references.
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != 1 {
            return Err(Error::Validation(format!(
                "unsupported schema_version {}; expected 1",
                self.schema_version
            )));
        }
        if self.name.trim().is_empty() {
            return Err(Error::Validation("profile name cannot be empty".into()));
        }
        self.basic.validate()?;
        self.buttons.validate(&self.macros)?;
        self.sticks.validate()?;
        self.triggers.validate()?;
        self.macros.validate()?;
        self.gyro.validate()?;
        self.lighting.validate()?;
        self.rumble.validate()?;
        Ok(())
    }
}

/// Shared validator for percentage response curves (`0..=100`, non-decreasing X).
pub(crate) fn validate_curve(label: &str, points: &[CurvePoint]) -> Result<()> {
    if points.len() < 2 {
        return Err(Error::Validation(format!(
            "{label} curve must have at least 2 points"
        )));
    }
    let mut prev_x = 0u8;
    for (idx, pt) in points.iter().enumerate() {
        if pt.x > 100 || pt.y > 100 {
            return Err(Error::Validation(format!(
                "{label} curve point {idx} ({}, {}) exceeds 100%",
                pt.x, pt.y
            )));
        }
        if idx > 0 && pt.x < prev_x {
            return Err(Error::Validation(format!(
                "{label} curve X coordinates must be non-decreasing at index {idx}"
            )));
        }
        prev_x = pt.x;
    }
    Ok(())
}
