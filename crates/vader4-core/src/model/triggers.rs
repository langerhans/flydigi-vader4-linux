use serde::{Deserialize, Serialize};

use super::sticks::CurvePoint;
use super::validate_curve;
use crate::{Error, Result};

/// Force-feedback trigger effect stored in the profile (`AutoTrigger` / adapter block,
/// bytes `185..205` left and `205..225` right).
///
/// Mirrors Flydigi Space Station's `AdapterTriggerType` and the parameter layout written by
/// `ControllerRepository.SaveTriggerAdapterConfig`. Parameter values are the raw bytes the
/// vendor app stores (`0..=255`); their UI units are not known. Only controllers with force
/// triggers (Apex 4) act on this block.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum ForceFeedback {
    /// No resistance (`AdapterTriggerType.Normal` = 0).
    #[default]
    Normal,
    /// Constant resistance from `start` (`Race` = 1).
    Race { start: u8, resistance: u8 },
    /// Resistance with a vibrating click point (`Sniper` = 2).
    Sniper {
        start: u8,
        press_level: u8,
        vibration_level: u8,
        vibration_frequency: u8,
        match_start: u8,
    },
    /// Resistance section between `start` and `end` (`Recoil` = 3).
    Recoil {
        start: u8,
        end: u8,
        resistance: u8,
        match_start: u8,
    },
    /// Trigger locks at `start` (`Lock` = 4).
    Lock { start: u8 },
    /// Continuous trigger vibration (`Vibration` = 5).
    Vibration { stroke: u8, frequency: u8 },
}

impl ForceFeedback {
    /// Wire value of `AdapterTriggerType`.
    pub fn wire_mode(&self) -> u8 {
        match self {
            Self::Normal => 0,
            Self::Race { .. } => 1,
            Self::Sniper { .. } => 2,
            Self::Recoil { .. } => 3,
            Self::Lock { .. } => 4,
            Self::Vibration { .. } => 5,
        }
    }
}

/// Tuning parameters for one analog trigger (LT or RT).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TriggerConfig {
    pub inner_deadzone: u8,
    pub outer_deadzone: u8,
    pub curve: Vec<CurvePoint>,
    #[serde(default)]
    pub force_feedback: ForceFeedback,
}

impl Default for TriggerConfig {
    fn default() -> Self {
        Self {
            inner_deadzone: 0,
            outer_deadzone: 100,
            curve: vec![
                CurvePoint { x: 0, y: 0 },
                CurvePoint { x: 50, y: 50 },
                CurvePoint { x: 100, y: 100 },
            ],
            force_feedback: ForceFeedback::Normal,
        }
    }
}

impl TriggerConfig {
    pub fn validate(&self, side: &str) -> Result<()> {
        if self.inner_deadzone >= self.outer_deadzone || self.outer_deadzone > 100 {
            return Err(Error::Validation(format!(
                "{side} trigger deadzone range ({}..={}) is invalid",
                self.inner_deadzone, self.outer_deadzone
            )));
        }
        validate_curve(&format!("{side} trigger"), &self.curve)
    }
}

/// Left & right trigger configurations.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TriggersConfig {
    pub left: TriggerConfig,
    pub right: TriggerConfig,
}

impl TriggersConfig {
    pub fn validate(&self) -> Result<()> {
        self.left.validate("left")?;
        self.right.validate("right")?;
        Ok(())
    }
}

/// Which trigger a live effect targets (`ForceTriggerConfig*.side`: left = 1, right = 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TriggerSide {
    Left,
    Right,
}

impl TriggerSide {
    pub fn wire(self) -> u8 {
        match self {
            Self::Left => 1,
            Self::Right => 2,
        }
    }
}

/// A force-trigger effect applied live (not stored in a profile), as sent by Flydigi Space
/// Station's `ForceTriggerControllerCommandXInput` (`A5 30 06`). Values are raw bytes; the
/// vendor app raises resistance / pressure / strength / frequency to at least 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum LiveTriggerEffect {
    Off,
    Race {
        stroke: u8,
        resistance: u8,
        match_stroke: bool,
    },
    Sniper {
        stroke: u8,
        pressure: u8,
        strength: u8,
        frequency: u8,
        match_stroke: bool,
    },
    Recoil {
        stroke: u8,
        recoil_stroke: u8,
        strength: u8,
        match_stroke: bool,
    },
    Lock {
        stroke: u8,
        strength: u8,
        match_stroke: bool,
    },
    Vibration {
        stroke: u8,
        pressure: u8,
        strength: u8,
        frequency: u8,
        match_stroke: bool,
    },
}

impl LiveTriggerEffect {
    /// Parameter bytes after the apply flag: `[side, mode, ...]`
    /// (`ForceTriggerConfig*.CreateParams`).
    pub fn params(&self, side: TriggerSide) -> Vec<u8> {
        let s = side.wire();
        let min1 = |v: u8| v.max(1);
        let m = u8::from;
        match *self {
            Self::Off => vec![s, 0],
            Self::Race {
                stroke,
                resistance,
                match_stroke,
            } => vec![s, 1, stroke, min1(resistance), m(match_stroke)],
            Self::Sniper {
                stroke,
                pressure,
                strength,
                frequency,
                match_stroke,
            } => vec![
                s,
                2,
                stroke,
                min1(pressure),
                min1(strength),
                min1(frequency),
                m(match_stroke),
            ],
            Self::Recoil {
                stroke,
                recoil_stroke,
                strength,
                match_stroke,
            } => vec![s, 3, stroke, recoil_stroke, min1(strength), 0, m(match_stroke)],
            Self::Lock {
                stroke,
                strength,
                match_stroke,
            } => vec![s, 4, stroke, strength, m(match_stroke)],
            Self::Vibration {
                stroke,
                pressure,
                strength,
                frequency,
                match_stroke,
            } => vec![
                s,
                5,
                stroke,
                min1(pressure),
                min1(strength),
                min1(frequency),
                m(match_stroke),
            ],
        }
    }
}
