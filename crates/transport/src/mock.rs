//! Replay-based [`DiagnosticTransport`] for testing without a real car.
//!
//! [`MockTransport`] is fed a corpus of `(request_bytes, response_bytes)`
//! pairs captured from real wire traffic. When a UDS service calls
//! `send` followed by `recv`, the mock looks up the request bytes in
//! its corpus, verifies they match what was actually captured, and
//! returns the captured response. This lets every UDS service helper
//! be tested end-to-end against ~hundreds of real protocol exchanges
//! without any networking.
//!
//! The corpus is loaded from a binary fixture file produced by
//! `tools/build_replay_corpus.py` (run against the project's tshark
//! JSON pcaps).
//!
//! # Format
//!
//! ```text
//! for each entry:
//!   u16 LE  request_length
//!   u16 LE  response_length
//!   request_bytes      (full DoIP frame)
//!   response_bytes     (full DoIP frame)
//! ```

use std::collections::HashMap;

use crate::doip::{Message, Payload};
use crate::transport::DiagnosticTransport;
use crate::{Error, Result, DEFAULT_TESTER_ADDRESS};

/// One captured request-response pair from the pcap corpus.
#[derive(Debug, Clone)]
pub struct CorpusEntry {
    /// Full DoIP frame of the request as it appeared on the wire.
    pub request: Vec<u8>,
    /// Full DoIP frame of the response as it appeared on the wire.
    pub response: Vec<u8>,
}

/// In-memory replay corpus loaded from the binary fixture.
#[derive(Debug, Clone, Default)]
pub struct Corpus {
    /// All entries in source order.
    pub entries: Vec<CorpusEntry>,
    /// Index: request bytes → response bytes, for fast lookup during replay.
    by_request: HashMap<Vec<u8>, Vec<u8>>,
}

impl Corpus {
    /// Parse a corpus from the binary fixture format.
    pub fn from_bytes(mut data: &[u8]) -> Result<Self> {
        let mut entries = Vec::new();
        let mut by_request = HashMap::new();
        while !data.is_empty() {
            if data.len() < 4 {
                return Err(Error::Protocol("truncated corpus entry header"));
            }
            let req_len = u16::from_le_bytes([data[0], data[1]]) as usize;
            let resp_len = u16::from_le_bytes([data[2], data[3]]) as usize;
            data = &data[4..];
            if data.len() < req_len + resp_len {
                return Err(Error::Protocol("truncated corpus entry body"));
            }
            let request = data[..req_len].to_vec();
            let response = data[req_len..req_len + resp_len].to_vec();
            data = &data[req_len + resp_len..];
            by_request.insert(request.clone(), response.clone());
            entries.push(CorpusEntry { request, response });
        }
        Ok(Corpus {
            entries,
            by_request,
        })
    }

    /// Number of entries in the corpus.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the corpus is empty.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Look up the canned response for a given full-DoIP-frame request.
    pub fn response_for(&self, request: &[u8]) -> Option<&[u8]> {
        self.by_request.get(request).map(|v| v.as_slice())
    }
}

/// A [`DiagnosticTransport`] backed by a [`Corpus`] of captured exchanges.
///
/// On `send`, the mock encodes the request as a DoIP frame (using the
/// configured tester address as source) and verifies it exists in the
/// corpus. On `recv`, it returns the captured response.
///
/// Tester address defaults to [`crate::DEFAULT_TESTER_ADDRESS`] (0x0E80).
pub struct MockTransport {
    corpus: Corpus,
    /// Pending response from the last `send` call.
    pending_response: Option<Vec<u8>>,
    /// Our tester address — used when building requests to match against
    /// the corpus.
    tester_address: u16,
    /// How many send/recv cycles have completed. Useful for tests.
    pub exchanges_completed: usize,
}

impl MockTransport {
    /// Build a new mock from a corpus, using the default tester address.
    pub fn new(corpus: Corpus) -> Self {
        Self {
            corpus,
            pending_response: None,
            tester_address: DEFAULT_TESTER_ADDRESS,
            exchanges_completed: 0,
        }
    }

    /// Load a corpus from the bundled binary fixture and build a mock
    /// transport ready for replay.
    pub fn from_fixture(bytes: &[u8]) -> Result<Self> {
        Ok(Self::new(Corpus::from_bytes(bytes)?))
    }

    /// Borrow the underlying corpus, for tests that want to iterate it.
    pub fn corpus(&self) -> &Corpus {
        &self.corpus
    }
}

impl DiagnosticTransport for MockTransport {
    fn send(&mut self, target: u16, uds_bytes: &[u8]) -> Result<()> {
        // Build the full DoIP frame the same way Connection would.
        let frame = build_diagnostic_frame(self.tester_address, target, uds_bytes);
        let response = self
            .corpus
            .response_for(&frame)
            .ok_or(Error::Protocol("request not in replay corpus"))?
            .to_vec();
        self.pending_response = Some(response);
        Ok(())
    }

    fn recv(&mut self) -> Result<(u16, Vec<u8>)> {
        let response_frame = self
            .pending_response
            .take()
            .ok_or(Error::Protocol("recv without prior send"))?;
        // Parse the response frame to extract source address and UDS payload.
        let msg = Message::parse(&response_frame)?;
        self.exchanges_completed += 1;
        match msg.payload {
            Payload::DiagnosticMessage(diag) => {
                // Honour the trait's responsePending contract: if the
                // canned response is itself a 0x78 pending, we'd loop.
                // The corpus is built from final paired responses, so
                // 0x78s shouldn't appear here — return them transparently
                // if they do, so the test can catch the inconsistency.
                Ok((diag.source_address, diag.user_data))
            }
            _ => Err(Error::Protocol("corpus response is not DiagnosticMessage")),
        }
    }
}

/// Build a DoIP `0x8001` diagnostic-message frame as raw bytes — matches
/// what [`Connection`](crate::connection::Connection) puts on the wire.
fn build_diagnostic_frame(source: u16, target: u16, uds: &[u8]) -> Vec<u8> {
    let payload_len = 4 + uds.len() as u32;
    let mut out = Vec::with_capacity(8 + payload_len as usize);
    out.extend_from_slice(&[0x02, 0xFD, 0x80, 0x01]);
    out.extend_from_slice(&payload_len.to_be_bytes());
    out.extend_from_slice(&source.to_be_bytes());
    out.extend_from_slice(&target.to_be_bytes());
    out.extend_from_slice(uds);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tiny corpus inline-built: one CEM-VIN exchange.
    fn one_entry_corpus() -> Corpus {
        // Request: DoIP header + tester (0x0E80) + CEM (0x1A01) + 0x22 0xF1 0x90
        let request = vec![
            0x02, 0xFD, 0x80, 0x01, 0x00, 0x00, 0x00, 0x07, 0x0E, 0x80, 0x1A, 0x01, 0x22, 0xF1,
            0x90,
        ];
        // Response: positive 0x62 0xF1 0x90 followed by VIN-shaped payload.
        // (Source = CEM, target = tester.)
        let response = vec![
            0x02, 0xFD, 0x80, 0x01, 0x00, 0x00, 0x00, 0x0A, 0x1A, 0x01, 0x0E, 0x80, 0x62, 0xF1,
            0x90, 0x41, 0x42, 0x43,
        ];
        let mut by_request = HashMap::new();
        by_request.insert(request.clone(), response.clone());
        Corpus {
            entries: vec![CorpusEntry { request, response }],
            by_request,
        }
    }

    #[test]
    fn replays_a_single_exchange() {
        let mut mock = MockTransport::new(one_entry_corpus());
        mock.send(0x1A01, &[0x22, 0xF1, 0x90]).unwrap();
        let (source, uds) = mock.recv().unwrap();
        assert_eq!(source, 0x1A01);
        assert_eq!(uds, vec![0x62, 0xF1, 0x90, 0x41, 0x42, 0x43]);
        assert_eq!(mock.exchanges_completed, 1);
    }

    #[test]
    fn rejects_request_not_in_corpus() {
        let mut mock = MockTransport::new(one_entry_corpus());
        let err = mock.send(0x1A01, &[0x22, 0xFF, 0xFF]).unwrap_err();
        assert!(matches!(err, Error::Protocol(_)));
    }

    #[test]
    fn rejects_recv_without_send() {
        let mut mock = MockTransport::new(one_entry_corpus());
        let err = mock.recv().unwrap_err();
        assert!(matches!(err, Error::Protocol(_)));
    }

    #[test]
    fn parses_corpus_binary_format() {
        // Build a tiny corpus blob manually.
        // Entry 1: req=0102, resp=0304
        let mut blob = Vec::new();
        blob.extend_from_slice(&2u16.to_le_bytes()); // req_len
        blob.extend_from_slice(&2u16.to_le_bytes()); // resp_len
        blob.extend_from_slice(&[0x01, 0x02]);
        blob.extend_from_slice(&[0x03, 0x04]);
        let corpus = Corpus::from_bytes(&blob).unwrap();
        assert_eq!(corpus.len(), 1);
        assert_eq!(corpus.entries[0].request, vec![0x01, 0x02]);
        assert_eq!(corpus.entries[0].response, vec![0x03, 0x04]);
    }

    /// Serialise `(request, response)` pairs into the corpus binary format.
    fn blob(pairs: &[(&[u8], &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        for (req, resp) in pairs {
            out.extend_from_slice(&(req.len() as u16).to_le_bytes());
            out.extend_from_slice(&(resp.len() as u16).to_le_bytes());
            out.extend_from_slice(req);
            out.extend_from_slice(resp);
        }
        out
    }

    #[test]
    fn response_for_hits_and_misses() {
        // Exact request bytes find their response; anything else is None.
        let corpus = Corpus::from_bytes(&blob(&[(&[1, 2], &[3, 4]), (&[5], &[6, 7, 8])])).unwrap();
        assert_eq!(corpus.response_for(&[1, 2]), Some(&[3u8, 4][..]));
        assert_eq!(corpus.response_for(&[5]), Some(&[6u8, 7, 8][..]));
        assert_eq!(corpus.response_for(&[1]), None);
        assert!(!corpus.is_empty());
        assert!(Corpus::default().is_empty());
    }

    #[test]
    fn corpus_rejects_truncated_blobs() {
        // A short header or a body shorter than declared is a protocol error.
        assert!(matches!(
            Corpus::from_bytes(&[0x01, 0x00]),
            Err(Error::Protocol(_))
        ));
        assert!(matches!(
            Corpus::from_bytes(&[0x02, 0x00, 0x02, 0x00, 0x01]),
            Err(Error::Protocol(_))
        ));
    }

    #[test]
    fn from_fixture_builds_a_working_mock() {
        // The CEM VIN exchange, serialised and reloaded, replays through from_fixture.
        let c = one_entry_corpus();
        let e = &c.entries[0];
        let mut mock = MockTransport::from_fixture(&blob(&[(&e.request, &e.response)])).unwrap();
        assert_eq!(mock.corpus().len(), 1);
        mock.send(0x1A01, &[0x22, 0xF1, 0x90]).unwrap();
        assert_eq!(
            mock.recv().unwrap().1,
            vec![0x62, 0xF1, 0x90, 0x41, 0x42, 0x43]
        );
        assert!(MockTransport::from_fixture(&[0xFF]).is_err());
    }
}
