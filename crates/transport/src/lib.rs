//! DoIP transport and minimal UDS client.
//!
//! This crate implements just enough of ISO 13400 (DoIP) and ISO 14229 (UDS)
//! to read DTCs and DIDs from a Polestar 2 / Volvo CMA vehicle. It is
//! deliberately synchronous and blocking — async can be wrapped on top later
//! if needed.
//!
//! # Layers
//!
//! - [`doip`]: ISO 13400 message framing. Pure encode/decode against byte
//!   buffers. No networking. Tested against captured pcap fixtures.
//! - [`discovery`]: UDP-based vehicle discovery. Listens for vehicle
//!   announcements; can also actively send identification requests.
//!   Parsers done; socket I/O stubbed pending real-car validation.
//! - [`transport`]: `DiagnosticTransport` trait — the send-request /
//!   receive-response abstraction every UDS service is built on.
//! - [`connection`]: TCP-based [`DiagnosticTransport`] implementation
//!   with routing activation, `0x8002` ack consumption, and
//!   transparent `NRC 0x78` responsePending handling.
//! - [`mock`]: Replay-test [`DiagnosticTransport`] backed by a binary
//!   corpus of captured `(request, response)` pairs.
//! - [`uds`]: Read-only UDS service helpers built on
//!   [`DiagnosticTransport`]: DiagnosticSessionControl (`0x10`),
//!   ReadDataByIdentifier (`0x22`), ReadDTCInformation (`0x19`),
//!   TesterPresent (`0x3E`).

pub mod doip;
pub mod error;

pub mod connection;
pub mod discovery;
pub mod mock;
pub mod transport;
pub mod uds;

pub use error::{Error, Result};
pub use transport::DiagnosticTransport;

/// The well-known DoIP port (TCP and UDP) per ISO 13400-2.
pub const DOIP_PORT: u16 = 13400;

/// Default tester source address (first valid in the external test equipment
/// range 0x0E80–0x0EFF per ISO 13400-2 Table 13).
pub const DEFAULT_TESTER_ADDRESS: u16 = 0x0E80;
