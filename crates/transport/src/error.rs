//! Error types for the transport crate.

use thiserror::Error;

/// Result type using this crate's [`Error`](enum@Error).
pub type Result<T> = std::result::Result<T, Error>;

/// All error variants produced by this crate.
#[derive(Debug, Error)]
pub enum Error {
    /// I/O error from the OS sockets layer.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// A DoIP message could not be parsed (truncated, bad version, etc.).
    #[error("malformed DoIP frame: {0}")]
    Doip(&'static str),

    /// A UDS response was not a positive acknowledgement of the request.
    #[error("UDS negative response: service 0x{service:02X}, NRC 0x{nrc:02X}")]
    UdsNegative {
        /// The original request service ID.
        service: u8,
        /// The Negative Response Code (per ISO 14229-1 Annex A).
        nrc: u8,
    },

    /// The DoIP entity refused routing activation.
    #[error("routing activation refused: code 0x{0:02X}")]
    RoutingActivationFailed(u8),

    /// A timeout occurred waiting for a response.
    #[error("timeout: {0}")]
    Timeout(&'static str),

    /// Something unexpected we don't yet model well.
    #[error("protocol error: {0}")]
    Protocol(&'static str),
}
