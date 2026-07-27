//! Transport abstraction for UDS service implementations.
//!
//! UDS services need to send a diagnostic request and receive the
//! corresponding response. This trait abstracts that pair of operations
//! so service implementations can be tested against either a real
//! [`Connection`](crate::connection::Connection) or a
//! [`MockTransport`](crate::mock::MockTransport) fed from captured pcap data.
//!
//! The trait is deliberately minimal: just two methods, one to send a
//! UDS request to a target ECU, one to receive the next response
//! addressed to us. All the DoIP framing, ack handling, and
//! responsePending logic is hidden behind these methods.

use crate::Result;

/// Abstract transport for issuing UDS requests and reading responses.
///
/// Implemented by [`Connection`](crate::connection::Connection) for real
/// I/O and by [`MockTransport`](crate::mock::MockTransport) for replay
/// testing.
pub trait DiagnosticTransport {
    /// Send a UDS request to the given target ECU address. Implementations
    /// must handle DoIP framing and consume any `0x8002` ack from the
    /// target before returning.
    fn send(&mut self, target: u16, uds_bytes: &[u8]) -> Result<()>;

    /// Wait for the next UDS response. Implementations must:
    ///
    /// 1. Skip any `0x8002` acks targeted at us.
    /// 2. Skip any `0x8001` diagnostic messages not targeted at our
    ///    tester address.
    /// 3. Transparently retry on `0x7F XX 0x78` (responsePending)
    ///    negative responses, waiting for the actual final response.
    ///
    /// Returns `(source_ecu_address, uds_payload)` for the matched
    /// response.
    fn recv(&mut self) -> Result<(u16, Vec<u8>)>;
}
