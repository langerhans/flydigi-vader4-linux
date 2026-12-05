use serde::{Deserialize, Serialize};

use super::Slot;
use crate::{Error, Result};

/// Basic controller-wide or slot-level parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BasicConfig {
    pub active_slot: Slot,
    pub polling_rate_hz: u16,
    pub sleep_timeout_min: u8,
    pub swap_ab_xy: bool,
}

impl Default for BasicConfig {
    fn default() -> Self {
        Self {
            active_slot: Slot::Slot1,
            polling_rate_hz: 1000,
            sleep_timeout_min: 15,
            swap_ab_xy: false,
        }
    }
}

impl BasicConfig {
    pub fn validate(&self) -> Result<()> {
        if !matches!(self.polling_rate_hz, 125 | 250 | 500 | 1000) {
            return Err(Error::Validation(format!(
                "invalid polling_rate_hz {}; expected 125, 250, 500, or 1000",
                self.polling_rate_hz
            )));
        }
        if self.sleep_timeout_min > 120 {
            return Err(Error::Validation(format!(
                "sleep_timeout_min {} exceeds max 120 minutes",
                self.sleep_timeout_min
            )));
        }
        Ok(())
    }
}
