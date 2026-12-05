use thiserror::Error;

/// Unified result type for `vader4-core`.
pub type Result<T> = std::result::Result<T, Error>;

/// Errors produced by profile parsing, validation, protocol framing, or USB transport.
#[derive(Debug, Error)]
pub enum Error {
    #[error("No Flydigi controller found (USB cable or 2.4 GHz dongle)")]
    DeviceNotFound,

    #[error("USB/HID transport error: {0}")]
    Transport(String),

    #[error("Protocol error: {0}")]
    Protocol(String),

    #[error("Checksum mismatch: expected 0x{expected:04x}, got 0x{actual:04x}")]
    ChecksumMismatch { expected: u32, actual: u32 },

    #[error("Profile validation failed: {0}")]
    Validation(String),

    #[error("Unsupported operation: {0}")]
    UnsupportedOperation(String),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("TOML serialization/deserialization error: {0}")]
    Toml(String),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("Not yet implemented: {0}")]
    NotImplemented(&'static str),
}
