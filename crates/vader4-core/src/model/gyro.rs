use serde::{Deserialize, Serialize};

use super::buttons::PhysicalButton;
use super::sticks::CurvePoint;
use super::validate_curve;
use crate::{Error, Result};

/// Target output for the controller's built-in 6-axis gyro.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GyroOutputMode {
    Off,
    RightStick,
    LeftStick,
    Mouse,
}

/// When gyro emulation is active.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum GyroActivation {
    AlwaysOn,
    HoldButton { button: PhysicalButton },
    ToggleButton { button: PhysicalButton },
}

/// Gyro / motion mapping configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GyroConfig {
    pub output_mode: GyroOutputMode,
    pub activation: GyroActivation,
    pub sensitivity_x: u8,
    pub sensitivity_y: u8,
    pub deadzone: u8,
    pub invert_x: bool,
    pub invert_y: bool,
    pub curve: Vec<CurvePoint>,
    /// `MotionMapping.UseMode`: `false` = FPS (0), `true` = racing (1).
    #[serde(default)]
    pub racing_mode: bool,
}

impl Default for GyroConfig {
    fn default() -> Self {
        Self {
            output_mode: GyroOutputMode::Off,
            activation: GyroActivation::HoldButton {
                button: PhysicalButton::Lt,
            },
            sensitivity_x: 100,
            sensitivity_y: 100,
            deadzone: 2,
            invert_x: false,
            invert_y: false,
            curve: vec![
                CurvePoint { x: 0, y: 0 },
                CurvePoint { x: 50, y: 50 },
                CurvePoint { x: 100, y: 100 },
            ],
            racing_mode: false,
        }
    }
}

impl GyroConfig {
    pub fn validate(&self) -> Result<()> {
        if !(1..=200).contains(&self.sensitivity_x) || !(1..=200).contains(&self.sensitivity_y) {
            return Err(Error::Validation(format!(
                "gyro sensitivity ({}, {}) must be 1..=200",
                self.sensitivity_x, self.sensitivity_y
            )));
        }
        if self.deadzone > 50 {
            return Err(Error::Validation(format!(
                "gyro deadzone {} exceeds 50",
                self.deadzone
            )));
        }
        validate_curve("gyro", &self.curve)
    }
}
