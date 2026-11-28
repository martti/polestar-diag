//! TCP connection to a DoIP entity, with routing activation and alive checks.
//!
//! Lifecycle:
//!
//! 1. [`Connection::open`] — establish TCP to the entity on port 13400.
//! 2. [`UnactivatedConnection::activate_routing`] — send 0x0005, expect
//!    0x0006 with response code 0x10.
//! 3. [`Connection::send`]/[`Connection::recv`] (from the
//!    [`DiagnosticTransport`] trait) — issue UDS requests and read
//!    responses, with ack/responsePending handling transparent.
//! 4. [`Connection::tester_present`] — call periodically to keep the
//!    session alive (typically every 2 seconds).
//!
//! All operations are blocking. Read/write timeouts are configurable.

use std::io::{Read, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::doip::{
    DiagnosticMessage, Header, Message, Payload, PayloadType, ProtocolVersion,
    RoutingActivationRequest, HEADER_LEN,
};
use crate::transport::DiagnosticTransport;
use crate::{Error, Result, DEFAULT_TESTER_ADDRESS, DOIP_PORT};

/// UDS service ID for TesterPresent.
const TESTER_PRESENT_SID: u8 = 0x3E;
/// Functional broadcast address used by tester-present keepalives.
const FUNCTIONAL_BROADCAST_ADDRESS: u16 = 0x1FFF;
/// NRC `0x78` — request correctly received, response pending.
const NRC_RESPONSE_PENDING: u8 = 0x78;
/// Longest wait for the ack, and then the response, to one request. Other
/// traffic (the keepalive's acks every 2 s) doesn't extend it, so a silent
/// ECU can't keep a read waiting forever.
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(3);
/// Longest wait after a responsePending (`0x78`); each one restarts it
/// (ISO 14229-2 P2* is 5 s).
const PENDING_TIMEOUT: Duration = Duration::from_secs(5);
/// How long to wait for the TCP handshake before giving up. Link-local
/// connects are near-instant when reachable, so a short timeout fails fast
/// on a wrong IP / unreachable adapter instead of hanging ~75s.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

/// Background thread that sends TesterPresent every 2 seconds to keep
/// the diagnostic session alive.
pub struct Keepalive {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

/// Keepalive interval (~2 seconds, matching observed diagnostic sessions).
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(2);
/// Sleep granularity for checking the stop flag inside the keepalive loop.
const KEEPALIVE_TICK: Duration = Duration::from_millis(200);

impl Keepalive {
    fn start(stream: &TcpStream, tester_address: u16) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);
        let mut writer = stream.try_clone().expect("TcpStream::try_clone failed");
        let handle = thread::spawn(move || {
            let msg = diagnostic_message(
                tester_address,
                FUNCTIONAL_BROADCAST_ADDRESS,
                vec![TESTER_PRESENT_SID, 0x80],
            );
            let bytes = msg.encode();
            loop {
                let mut waited = Duration::ZERO;
                while waited < KEEPALIVE_INTERVAL {
                    if stop_flag.load(Ordering::Relaxed) {
                        return;
                    }
                    thread::sleep(KEEPALIVE_TICK);
                    waited += KEEPALIVE_TICK;
                }
                if writer.write_all(&bytes).is_err() {
                    return;
                }
            }
        });
        Self {
            stop,
            handle: Some(handle),
        }
    }

    /// Signal the keepalive thread to stop and wait for it to exit.
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for Keepalive {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Closes a [`Connection`] from another thread: any read or write in
/// progress, and every later one, fails immediately.
pub struct AbortHandle(TcpStream);

impl AbortHandle {
    /// Shut the connection down in both directions.
    pub fn abort(&self) {
        let _ = self.0.shutdown(Shutdown::Both);
    }
}

/// An open, routing-activated DoIP connection to a vehicle.
pub struct Connection {
    stream: TcpStream,
    /// Our tester address used in routing activation.
    pub tester_address: u16,
    /// The vehicle's entity address learned from the routing activation response.
    pub entity_address: u16,
    keepalive: Option<Keepalive>,
}

impl Connection {
    /// Open a TCP connection to a DoIP entity. Does NOT activate routing yet.
    ///
    /// A link-local car address is reached from this machine's best
    /// link-local address ([`find_doip_interface`](crate::discovery::find_doip_interface)),
    /// as with [`open_from`](Self::open_from).
    pub fn open(addr: IpAddr) -> Result<UnactivatedConnection> {
        let local = match addr {
            IpAddr::V4(v4) if v4.is_link_local() => {
                crate::discovery::find_doip_interface().map(IpAddr::V4)
            }
            _ => None,
        };
        Self::open_from(addr, local)
    }

    /// Open a TCP connection to a DoIP entity from the local address
    /// `local`, when given. Does NOT activate routing yet.
    ///
    /// Binding to the cable's own address makes the connection leave
    /// through that interface. Without it the system picks the interface
    /// from its routing table, which on Windows can be another adapter that
    /// also claims `169.254.0.0/16` (a stopped VPN adapter), and the
    /// connection times out.
    pub fn open_from(addr: IpAddr, local: Option<IpAddr>) -> Result<UnactivatedConnection> {
        let stream = connect_from(SocketAddr::new(addr, DOIP_PORT), local)?;
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        Ok(UnactivatedConnection { stream })
    }

    /// Read one raw DoIP message from the wire.
    pub fn recv_raw(&mut self) -> Result<Message> {
        recv_message(&mut self.stream)
    }

    /// Write one raw DoIP message to the wire.
    pub fn send_raw(&mut self, msg: &Message) -> Result<()> {
        let bytes = msg.encode();
        self.stream.write_all(&bytes)?;
        Ok(())
    }

    /// A handle that can close this connection from another thread, so a
    /// read blocked on the car fails at once (used by the GUI's Disconnect).
    pub fn abort_handle(&self) -> Result<AbortHandle> {
        Ok(AbortHandle(self.stream.try_clone()?))
    }

    /// Send TesterPresent broadcast to the functional address `0x1FFF`
    /// with suppressPosRspMsg bit set. Used to keep the session alive.
    pub fn tester_present(&mut self) -> Result<()> {
        let msg = diagnostic_message(
            self.tester_address,
            FUNCTIONAL_BROADCAST_ADDRESS,
            vec![TESTER_PRESENT_SID, 0x80],
        );
        self.send_raw(&msg)
        // No response expected — suppressPosRspMsg bit is set, and
        // functional broadcast doesn't ack.
    }

    /// Start a background thread that sends TesterPresent every 2 seconds.
    pub fn start_keepalive(&mut self) {
        if self.keepalive.is_none() {
            self.keepalive = Some(Keepalive::start(&self.stream, self.tester_address));
        }
    }

    /// Stop the keepalive thread if running.
    pub fn stop_keepalive(&mut self) {
        if let Some(mut k) = self.keepalive.take() {
            k.stop();
        }
    }
}

impl DiagnosticTransport for Connection {
    fn send(&mut self, target: u16, uds_bytes: &[u8]) -> Result<()> {
        let msg = diagnostic_message(self.tester_address, target, uds_bytes.to_vec());
        self.send_raw(&msg)?;
        // Consume the 0x8002 ack from the target before returning.
        // The ECU should ack a diagnostic message quickly (typically <100ms).
        let deadline = Instant::now() + RESPONSE_TIMEOUT;
        loop {
            if Instant::now() >= deadline {
                return Err(Error::Timeout("no ack from the ECU"));
            }
            let response = self.recv_raw()?;
            match response.payload {
                Payload::DiagnosticMessageAck(ack) => {
                    // We expect an ack from `target` addressed to us.
                    // If it matches, we're done. If not (e.g. an ack
                    // from a stale earlier exchange), keep reading.
                    if ack.source_address == target && ack.target_address == self.tester_address {
                        return Ok(());
                    }
                    // Different ack — keep reading. This is rare but
                    // possible during concurrent multi-ECU traffic.
                }
                Payload::DiagnosticMessage(_) => {
                    // We received a response before the ack arrived.
                    // This shouldn't happen per spec but if it does we
                    // can't easily un-read it — for now, return error.
                    return Err(Error::Protocol("diagnostic response arrived before ack"));
                }
                _ => {
                    return Err(Error::Protocol("expected DiagnosticMessageAck"));
                }
            }
        }
    }

    fn recv(&mut self) -> Result<(u16, Vec<u8>)> {
        let mut deadline = Instant::now() + RESPONSE_TIMEOUT;
        loop {
            if Instant::now() >= deadline {
                return Err(Error::Timeout("no response from the ECU"));
            }
            let response = self.recv_raw()?;
            match response.payload {
                Payload::DiagnosticMessage(diag) => {
                    // Only accept messages addressed to our tester address.
                    if diag.target_address != self.tester_address {
                        continue;
                    }
                    // Check for responsePending (NRC 0x78).
                    if is_response_pending(&diag.user_data) {
                        // Keep waiting for the real response.
                        deadline = Instant::now() + PENDING_TIMEOUT;
                        continue;
                    }
                    return Ok((diag.source_address, diag.user_data));
                }
                Payload::DiagnosticMessageAck(_) => {
                    // Stray ack — ignore.
                    continue;
                }
                _ => {
                    return Err(Error::Protocol("unexpected message type"));
                }
            }
        }
    }
}

/// Check if a UDS payload is a responsePending negative response.
/// Format: `[0x7F, <original_sid>, 0x78, ...]`.
pub(crate) fn is_response_pending(uds: &[u8]) -> bool {
    uds.len() >= 3 && uds[0] == 0x7F && uds[2] == NRC_RESPONSE_PENDING
}

/// A TCP-connected DoIP entity that has not yet had routing activated.
pub struct UnactivatedConnection {
    stream: TcpStream,
}

impl UnactivatedConnection {
    /// Send routing activation and wait for the success response.
    pub fn activate_routing(self) -> Result<Connection> {
        self.activate_routing_as(DEFAULT_TESTER_ADDRESS)
    }

    /// Activate routing using a custom tester address.
    pub fn activate_routing_as(mut self, tester_address: u16) -> Result<Connection> {
        let req = RoutingActivationRequest::default_for(tester_address);
        let msg = Message {
            header: Header::new(
                ProtocolVersion::Iso13400_2012,
                PayloadType::ROUTING_ACTIVATION_REQUEST,
                0,
            ),
            payload: Payload::RoutingActivationRequest(req),
        };
        let bytes = msg.encode();
        self.stream.write_all(&bytes)?;

        let response = recv_message(&mut self.stream)?;
        match response.payload {
            Payload::RoutingActivationResponse(r) if r.is_success() => Ok(Connection {
                stream: self.stream,
                tester_address,
                entity_address: r.entity_address,
                keepalive: None,
            }),
            Payload::RoutingActivationResponse(r) => {
                Err(Error::RoutingActivationFailed(r.response_code))
            }
            _ => Err(Error::Protocol("expected RoutingActivationResponse")),
        }
    }
}

/// Blocking read of one complete DoIP message from a stream.
fn recv_message<R: Read>(stream: &mut R) -> Result<Message> {
    let mut header_buf = [0u8; HEADER_LEN];
    stream.read_exact(&mut header_buf)?;
    let header = Header::parse(&header_buf)?;
    let mut payload_buf = vec![0u8; header.payload_length as usize];
    stream.read_exact(&mut payload_buf)?;
    let mut full = Vec::with_capacity(HEADER_LEN + payload_buf.len());
    full.extend_from_slice(&header_buf);
    full.extend_from_slice(&payload_buf);
    Message::parse(&full)
}

/// Construct a DoIP `Message` wrapping a UDS payload (the 0x8001 envelope).
pub fn diagnostic_message(source: u16, target: u16, uds: Vec<u8>) -> Message {
    let payload_len = (4 + uds.len()) as u32;
    Message {
        header: Header::new(
            ProtocolVersion::Iso13400_2012,
            PayloadType::DIAGNOSTIC_MESSAGE,
            payload_len,
        ),
        payload: Payload::DiagnosticMessage(DiagnosticMessage::new(source, target, uds)),
    }
}

/// TCP connect to `target` within [`CONNECT_TIMEOUT`], from `local` when
/// given.
fn connect_from(target: SocketAddr, local: Option<IpAddr>) -> std::io::Result<TcpStream> {
    use socket2::{Domain, Protocol, Socket, Type};
    let Some(local) = local else {
        return TcpStream::connect_timeout(&target, CONNECT_TIMEOUT);
    };
    let socket = Socket::new(
        Domain::for_address(target),
        Type::STREAM,
        Some(Protocol::TCP),
    )?;
    socket.bind(&SocketAddr::new(local, 0).into())?;
    socket.connect_timeout(&target.into(), CONNECT_TIMEOUT)?;
    Ok(socket.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn connects_from_the_given_local_address() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let target = listener.local_addr().unwrap();
        let local: IpAddr = "127.0.0.1".parse().unwrap();
        let stream = connect_from(target, Some(local)).unwrap();
        assert_eq!(stream.local_addr().unwrap().ip(), local);
        let (_, peer) = listener.accept().unwrap();
        assert_eq!(peer.ip(), local);
        // Without a local address it connects as usual.
        assert!(connect_from(target, None).is_ok());
    }

    /// A connected pair: our `Connection` and the "gateway" end.
    fn pair() -> (Connection, TcpStream) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let (server, _) = listener.accept().unwrap();
        let conn = Connection {
            stream: client,
            tester_address: 0x0E80,
            entity_address: 0x1001,
            keepalive: None,
        };
        (conn, server)
    }

    /// Ack for a functional TesterPresent, as the keepalive gets every 2 s.
    fn stray_ack() -> Vec<u8> {
        let mut payload = vec![0x1F, 0xFF, 0x0E, 0x80, 0x00];
        let mut msg = vec![0x02, 0xFD, 0x80, 0x02, 0, 0, 0, payload.len() as u8];
        msg.append(&mut payload);
        msg
    }

    #[test]
    fn stray_acks_do_not_keep_a_read_waiting_forever() {
        let (mut conn, mut gw) = pair();
        let feeder = thread::spawn(move || {
            // Faster than the 2 s socket timeout, for longer than RESPONSE_TIMEOUT.
            for _ in 0..12 {
                if gw.write_all(&stray_ack()).is_err() {
                    return;
                }
                thread::sleep(Duration::from_millis(500));
            }
        });
        let started = Instant::now();
        let r = conn.recv();
        assert!(matches!(r, Err(Error::Timeout(_))), "{r:?}");
        assert!(started.elapsed() < RESPONSE_TIMEOUT + Duration::from_secs(1));
        drop(conn);
        feeder.join().unwrap();
    }

    #[test]
    fn abort_handle_unblocks_a_waiting_read() {
        let (mut conn, _gw) = pair();
        let handle = conn.abort_handle().unwrap();
        let aborter = thread::spawn(move || {
            thread::sleep(Duration::from_millis(100));
            handle.abort();
        });
        let started = Instant::now();
        assert!(conn.recv().is_err());
        assert!(started.elapsed() < Duration::from_secs(1));
        aborter.join().unwrap();
    }
    use crate::doip::fixtures::DIAGNOSTIC_MESSAGE_READ_VIN;

    #[test]
    fn diagnostic_message_helper_matches_fixture() {
        let msg = diagnostic_message(0x0E80, 0x1A01, vec![0x22, 0xF1, 0x90]);
        let bytes = msg.encode();
        assert_eq!(bytes, DIAGNOSTIC_MESSAGE_READ_VIN);
    }

    #[test]
    fn detects_response_pending() {
        assert!(is_response_pending(&[0x7F, 0x22, 0x78]));
        assert!(!is_response_pending(&[0x7F, 0x22, 0x11]));
        assert!(!is_response_pending(&[0x62, 0xF1, 0x90]));
        assert!(!is_response_pending(&[0x7F]));
    }
}
