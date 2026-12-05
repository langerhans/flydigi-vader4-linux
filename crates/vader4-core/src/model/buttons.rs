use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use super::macros::MacrosConfig;
use crate::{Error, Result};

/// Physical inputs on the Flydigi Vader 4 Pro.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PhysicalButton {
    A,
    B,
    X,
    Y,
    Lb,
    Rb,
    Lt,
    Rt,
    Ls,
    Rs,
    Start,
    Select,
    Home,
    DpadUp,
    DpadDown,
    DpadLeft,
    DpadRight,
    C,
    Z,
    M1,
    M2,
    M3,
    M4,
    Menu,
}

impl PhysicalButton {
    /// Parses a button name case-insensitively (for CLI shorthand `map M1=A`).
    pub fn from_cli_str(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "a" => Ok(Self::A),
            "b" => Ok(Self::B),
            "x" => Ok(Self::X),
            "y" => Ok(Self::Y),
            "lb" | "l1" => Ok(Self::Lb),
            "rb" | "r1" => Ok(Self::Rb),
            "lt" | "l2" => Ok(Self::Lt),
            "rt" | "r2" => Ok(Self::Rt),
            "ls" | "l3" => Ok(Self::Ls),
            "rs" | "r3" => Ok(Self::Rs),
            "start" => Ok(Self::Start),
            "select" | "back" => Ok(Self::Select),
            "home" | "guide" => Ok(Self::Home),
            "dpad_up" | "up" => Ok(Self::DpadUp),
            "dpad_down" | "down" => Ok(Self::DpadDown),
            "dpad_left" | "left" => Ok(Self::DpadLeft),
            "dpad_right" | "right" => Ok(Self::DpadRight),
            "c" => Ok(Self::C),
            "z" => Ok(Self::Z),
            "m1" => Ok(Self::M1),
            "m2" => Ok(Self::M2),
            "m3" => Ok(Self::M3),
            "m4" => Ok(Self::M4),
            "menu" => Ok(Self::Menu),
            other => Err(Error::Validation(format!("unknown physical button '{other}'"))),
        }
    }
}

/// Mouse targets available in onboard button remapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

/// Action assigned to a physical button.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ButtonAction {
    Default,
    Disabled,
    GamepadButton { button: PhysicalButton },
    KeyboardKey { key: String },
    MouseButton { button: MouseButton },
    Macro { id: u8 },
    Combo { buttons: Vec<PhysicalButton> },
}

/// When turbo fires (`KeyMapTypeContinuous.EnableType`: Press = 1, Click = 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurboMode {
    /// Repeats while the button is held.
    #[default]
    Hold,
    /// A press toggles repeating on or off.
    Toggle,
}

/// Optional turbo/rapid-fire configuration per button mapping.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurboConfig {
    pub enabled: bool,
    /// Raw turbo frequency byte as stored by the controller (`1..=254`).
    pub rate_hz: u8,
    #[serde(default)]
    pub mode: TurboMode,
}

/// Single button remap entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ButtonMapping {
    pub physical: PhysicalButton,
    pub action: ButtonAction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turbo: Option<TurboConfig>,
}

/// All button remappings for a profile.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ButtonsConfig {
    #[serde(default)]
    pub mappings: Vec<ButtonMapping>,
}

impl ButtonsConfig {
    pub fn validate(&self, macros: &MacrosConfig) -> Result<()> {
        let mut seen = HashSet::new();
        for mapping in &self.mappings {
            if !seen.insert(mapping.physical) {
                return Err(Error::Validation(format!(
                    "duplicate button mapping for {:?}",
                    mapping.physical
                )));
            }
            match &mapping.action {
                ButtonAction::KeyboardKey { key } if key.trim().is_empty() => {
                    return Err(Error::Validation(format!(
                        "keyboard_key for {:?} cannot be empty",
                        mapping.physical
                    )));
                }
                ButtonAction::Macro { id } if !macros.definitions.iter().any(|m| m.id == *id) => {
                    return Err(Error::Validation(format!(
                        "button {:?} references undefined macro id {id}",
                        mapping.physical
                    )));
                }
                ButtonAction::Combo { buttons } if buttons.len() < 2 => {
                    return Err(Error::Validation(format!(
                        "combo on {:?} must include at least 2 buttons",
                        mapping.physical
                    )));
                }
                _ => {}
            }
            if let Some(turbo) = &mapping.turbo {
                if turbo.enabled && !(1..=254).contains(&turbo.rate_hz) {
                    return Err(Error::Validation(format!(
                        "turbo rate_hz {} on {:?} must be 1..=254",
                        turbo.rate_hz, mapping.physical
                    )));
                }
            }
        }
        Ok(())
    }
}
