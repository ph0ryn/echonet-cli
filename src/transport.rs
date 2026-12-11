//! UDP transport layer: `UdpTransport` trait, `MockTransport` (tests) and
//! `RealSocket` (real IPv4 UDP socket via socket2).
//!
//! OS differences (bind addresses, `SO_REUSEPORT`, lock file path) are closed
//! in this module; `commands.rs` only depends on the trait. See docs/spec.md
//! for the UDP 3610 coexistence contract (one-shot / listen / file lock).

use std::collections::VecDeque;
use std::env;
use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::mem::MaybeUninit;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use socket2::{Domain, Protocol, SockAddr, Socket, Type};

use crate::codec::Frame;
use crate::error::{AppError, AppResult};

pub const ECHONET_PORT: u16 = 3610;
pub const MULTICAST_ADDR: Ipv4Addr = Ipv4Addr::new(224, 0, 23, 0);

const RECV_BUF_SIZE: usize = 4096;
const LOCK_RETRY_INTERVAL: Duration = Duration::from_millis(10);

// ---------------------------------------------------------------------------
// UdpTransport trait
// ---------------------------------------------------------------------------

pub trait UdpTransport {
    fn send_to(&mut self, dest: Ipv4Addr, port: u16, bytes: &[u8]) -> AppResult<()>;
    fn recv(&mut self, timeout: Duration) -> AppResult<Option<(Ipv4Addr, u16, Vec<u8>)>>;

    fn set_multicast_interface(&mut self, iface: Option<Ipv4Addr>) -> AppResult<()> {
        let _ = iface;
        Ok(())
    }

    fn is_done(&self) -> bool {
        false
    }
}

// ---------------------------------------------------------------------------
// MockTransport
// ---------------------------------------------------------------------------

/// In-memory transport for tests: `send_to` only records, `recv` returns the
/// queued packets immediately (the timeout argument is ignored) and returns
/// `Ok(None)` as soon as the queue is empty.
///
/// Sent packets are exposed through the [`MockTransport::sent_packets`]
/// accessor (the `sent` field itself is private).
#[derive(Debug, Default)]
pub struct MockTransport {
    recv_queue: VecDeque<(Ipv4Addr, u16, Vec<u8>)>,
    sent: Vec<(Ipv4Addr, u16, Vec<u8>)>,
    last_interface: Option<Ipv4Addr>,
}

impl MockTransport {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_packets(packets: Vec<(Ipv4Addr, u16, Vec<u8>)>) -> Self {
        Self {
            recv_queue: VecDeque::from(packets),
            ..Self::default()
        }
    }

    pub fn push_recv(&mut self, src: Ipv4Addr, port: u16, bytes: Vec<u8>) {
        self.recv_queue.push_back((src, port, bytes));
    }

    pub fn queue_frame(&mut self, src: Ipv4Addr, frame: &Frame) {
        self.push_recv(src, ECHONET_PORT, frame.build());
    }

    pub fn sent_packets(&self) -> &[(Ipv4Addr, u16, Vec<u8>)] {
        &self.sent
    }

    pub fn pending(&self) -> usize {
        self.recv_queue.len()
    }

    pub fn last_interface(&self) -> Option<Ipv4Addr> {
        self.last_interface
    }
}

impl UdpTransport for MockTransport {
    fn send_to(&mut self, dest: Ipv4Addr, port: u16, bytes: &[u8]) -> AppResult<()> {
        self.sent.push((dest, port, bytes.to_vec()));
        Ok(())
    }

    fn recv(&mut self, _timeout: Duration) -> AppResult<Option<(Ipv4Addr, u16, Vec<u8>)>> {
        Ok(self.recv_queue.pop_front())
    }

    fn set_multicast_interface(&mut self, iface: Option<Ipv4Addr>) -> AppResult<()> {
        self.last_interface = iface;
        Ok(())
    }

    fn is_done(&self) -> bool {
        self.recv_queue.is_empty()
    }
}

// ---------------------------------------------------------------------------
// RealSocket
// ---------------------------------------------------------------------------

/// Real IPv4 UDP socket.
///
/// Field declaration order is significant: `socket` is declared before
/// `lock_file`, so on drop the socket is closed first and the file lock is
/// released afterwards (docs/architecture.md).
pub struct RealSocket {
    socket: Socket,
    // Held only for its flock side effect; released when the File is dropped.
    #[allow(dead_code)]
    lock_file: Option<File>,
    mcast_iface: Option<Ipv4Addr>,
}

impl RealSocket {
    /// One-shot socket bound to `0.0.0.0:3610` (ECHONET Lite devices reply to
    /// port 3610), serialized across processes with a file lock. The lock is
    /// retried every 10 ms until `lock_timeout` elapses; giving up (or any
    /// I/O error) is a network error.
    pub fn one_shot(lock_timeout: Duration) -> AppResult<Self> {
        // Acquire the lock first (into a local): if socket creation/bind then
        // fails, the local File is dropped and the lock is released, so a
        // failed bind never keeps the lock.
        let lock_file = acquire_lock(&Self::lock_path(), lock_timeout)?;
        let socket = udp_socket()?;
        set_reuse(&socket)?;
        bind(&socket, Ipv4Addr::UNSPECIFIED, ECHONET_PORT)?;
        Ok(Self {
            socket,
            lock_file: Some(lock_file),
            mcast_iface: None,
        })
    }

    /// Ephemeral-port socket (`0.0.0.0:0`), no file lock. Used for `--nowait`
    /// sends, which do not wait for a reply on port 3610.
    pub fn ephemeral() -> AppResult<Self> {
        let socket = udp_socket()?;
        bind(&socket, Ipv4Addr::UNSPECIFIED, 0)?;
        Ok(Self {
            socket,
            lock_file: None,
            mcast_iface: None,
        })
    }

    /// Multicast listener socket. On non-Windows it binds directly to
    /// `224.0.23.0:3610`; on Windows binding to a multicast address is not
    /// allowed, so it binds `0.0.0.0:3610` and joins the group instead
    /// (docs/spec.md). No file lock.
    pub fn listener(interface: Option<Ipv4Addr>) -> AppResult<Self> {
        let socket = udp_socket()?;
        set_reuse(&socket)?;
        #[cfg(windows)]
        let bind_ip = Ipv4Addr::UNSPECIFIED;
        #[cfg(not(windows))]
        let bind_ip = MULTICAST_ADDR;
        bind(&socket, bind_ip, ECHONET_PORT)?;
        let join_iface = interface.unwrap_or(Ipv4Addr::UNSPECIFIED);
        socket
            .join_multicast_v4(&MULTICAST_ADDR, &join_iface)
            .map_err(|e| {
                network_error(
                    &format!("join multicast group {MULTICAST_ADDR} via {join_iface} failed"),
                    e,
                )
            })?;
        Ok(Self {
            socket,
            lock_file: None,
            mcast_iface: interface,
        })
    }

    /// Lock file path for one-shot serialization.
    ///
    /// `ENL_LOCK_PATH` overrides the default. Otherwise Unix uses a fixed
    /// `/tmp/enl.lock` and deliberately ignores `TMPDIR`: TMPDIR may be set
    /// in an interactive shell but not under cron (or vice versa), which
    /// would silently break cross-process serialization (docs/spec.md).
    /// Non-Unix falls back to the system temp directory.
    pub fn lock_path() -> PathBuf {
        if let Ok(path) = env::var("ENL_LOCK_PATH") {
            if !path.is_empty() {
                return PathBuf::from(path);
            }
        }
        #[cfg(unix)]
        {
            PathBuf::from("/tmp/enl.lock")
        }
        #[cfg(not(unix))]
        {
            env::temp_dir().join("enl.lock")
        }
    }
}

impl UdpTransport for RealSocket {
    fn send_to(&mut self, dest: Ipv4Addr, port: u16, bytes: &[u8]) -> AppResult<()> {
        if dest.is_multicast() {
            if let Some(iface) = self.mcast_iface {
                self.socket.set_multicast_if_v4(&iface).map_err(|e| {
                    network_error(&format!("set multicast interface {iface} failed"), e)
                })?;
            }
        }
        let addr = SockAddr::from(SocketAddrV4::new(dest, port));
        self.socket
            .send_to(bytes, &addr)
            .map_err(|e| network_error(&format!("send_to {dest}:{port} failed"), e))?;
        Ok(())
    }

    fn recv(&mut self, timeout: Duration) -> AppResult<Option<(Ipv4Addr, u16, Vec<u8>)>> {
        // A zero timeout must not reach SO_RCVTIMEO: a zero timeval means
        // "wait forever" on some platforms, not "return immediately".
        if timeout.is_zero() {
            return Ok(None);
        }
        self.socket
            .set_read_timeout(Some(timeout))
            .map_err(|e| network_error("set read timeout failed", e))?;
        let mut buf = [MaybeUninit::<u8>::uninit(); RECV_BUF_SIZE];
        let (n, addr) = match self.socket.recv_from(&mut buf) {
            Ok(result) => result,
            Err(e)
                if e.kind() == io::ErrorKind::WouldBlock || e.kind() == io::ErrorKind::TimedOut =>
            {
                return Ok(None);
            }
            Err(e) => return Err(network_error("recv_from failed", e)),
        };
        let src = match addr.as_socket_ipv4() {
            Some(socket_addr) => socket_addr,
            None => {
                return Err(AppError::network(format!(
                    "recv_from returned a non-IPv4 source address: {addr:?}"
                )));
            }
        };
        // SAFETY: recv_from initialized the first `n` bytes of `buf`.
        let bytes: Vec<u8> =
            unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), n) }.to_vec();
        Ok(Some((*src.ip(), src.port(), bytes)))
    }

    fn set_multicast_interface(&mut self, iface: Option<Ipv4Addr>) -> AppResult<()> {
        self.mcast_iface = iface;
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// helpers
// ---------------------------------------------------------------------------

fn network_error(context: &str, source: io::Error) -> AppError {
    AppError::network(format!("{context}: {source}"))
}

fn udp_socket() -> AppResult<Socket> {
    Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))
        .map_err(|e| network_error("create IPv4 UDP socket failed", e))
}

/// `SO_REUSEADDR` everywhere, plus `SO_REUSEPORT` on macOS so multiple
/// processes can listen on 3610 at the same time (docs/spec.md).
///
/// Note: in socket2 0.6 `set_reuse_port` is gated behind the crate's `all`
/// feature, so Cargo.toml must enable `features = ["all"]` on socket2 for
/// the macOS call below to be available.
fn set_reuse(socket: &Socket) -> AppResult<()> {
    socket
        .set_reuse_address(true)
        .map_err(|e| network_error("set SO_REUSEADDR failed", e))?;
    #[cfg(target_os = "macos")]
    socket
        .set_reuse_port(true)
        .map_err(|e| network_error("set SO_REUSEPORT failed", e))?;
    Ok(())
}

fn bind(socket: &Socket, ip: Ipv4Addr, port: u16) -> AppResult<()> {
    let addr = SockAddr::from(SocketAddrV4::new(ip, port));
    socket
        .bind(&addr)
        .map_err(|e| network_error(&format!("bind {ip}:{port} failed"), e))
}

/// Open `path` and take an exclusive flock with `File::try_lock`, retrying
/// every 10 ms until `timeout` elapses. The lock is held by the returned
/// `File` and released when it is dropped.
fn acquire_lock(path: &PathBuf, timeout: Duration) -> AppResult<File> {
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(|e| network_error(&format!("open lock file {} failed", path.display()), e))?;
    let started = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) => {
                let elapsed = started.elapsed();
                if elapsed >= timeout {
                    return Err(AppError::network(format!(
                        "lock file {} is busy: timed out after {timeout:?} waiting for the lock",
                        path.display()
                    )));
                }
                let remaining = timeout - elapsed;
                thread::sleep(LOCK_RETRY_INTERVAL.min(remaining));
            }
            Err(TryLockError::Error(e)) => {
                return Err(network_error(
                    &format!("lock lock file {} failed", path.display()),
                    e,
                ));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// tests (MockTransport and lock-file tests; never bind the real port 3610)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::{Esv, Property, CONTROLLER_EOJ};
    use crate::error::ErrKind;

    fn ip() -> Ipv4Addr {
        Ipv4Addr::new(192, 0, 2, 1)
    }

    #[test]
    fn send_to_records_packets() {
        let mut mock = MockTransport::new();
        mock.send_to(ip(), ECHONET_PORT, &[0x10, 0x81])
            .expect("mock send_to should succeed");
        mock.send_to(MULTICAST_ADDR, ECHONET_PORT, &[0x01])
            .expect("mock send_to should succeed");
        assert_eq!(
            mock.sent_packets(),
            &[
                (ip(), ECHONET_PORT, vec![0x10, 0x81]),
                (MULTICAST_ADDR, ECHONET_PORT, vec![0x01]),
            ]
        );
        assert_eq!(mock.pending(), 0);
    }

    #[test]
    fn recv_returns_packets_in_fifo_order() {
        let mut mock = MockTransport::with_packets(vec![
            (ip(), 3610, vec![0xAA]),
            (Ipv4Addr::new(192, 0, 2, 2), 3610, vec![0xBB, 0xCC]),
        ]);
        mock.push_recv(Ipv4Addr::new(192, 0, 2, 3), 3610, vec![0xDD]);
        assert_eq!(mock.pending(), 3);

        // The timeout argument is ignored: queued packets come back at once.
        assert_eq!(
            mock.recv(Duration::from_secs(60))
                .expect("mock recv should succeed"),
            Some((ip(), 3610, vec![0xAA]))
        );
        assert_eq!(
            mock.recv(Duration::ZERO).expect("mock recv should succeed"),
            Some((Ipv4Addr::new(192, 0, 2, 2), 3610, vec![0xBB, 0xCC]))
        );
        assert_eq!(
            mock.recv(Duration::ZERO).expect("mock recv should succeed"),
            Some((Ipv4Addr::new(192, 0, 2, 3), 3610, vec![0xDD]))
        );
        assert_eq!(mock.pending(), 0);
    }

    #[test]
    fn recv_on_empty_queue_returns_none() {
        let mut mock = MockTransport::default();
        assert_eq!(
            mock.recv(Duration::from_millis(1))
                .expect("mock recv should succeed"),
            None
        );
    }

    #[test]
    fn is_done_tracks_queue_emptiness() {
        let mut mock = MockTransport::new();
        assert!(mock.is_done());
        mock.push_recv(ip(), ECHONET_PORT, vec![0x01]);
        assert!(!mock.is_done());
        mock.recv(Duration::ZERO).expect("mock recv should succeed");
        assert!(mock.is_done());
    }

    #[test]
    fn queue_frame_enqueues_build_bytes_on_echonet_port() {
        let frame = Frame::standard(
            0x1234,
            [0x01, 0x30, 0x01],
            CONTROLLER_EOJ,
            Esv::GET_RES,
            vec![Property {
                epc: 0x80,
                edt: vec![0x30],
            }],
        );
        let mut mock = MockTransport::new();
        mock.queue_frame(ip(), &frame);
        let (src, port, bytes) = mock
            .recv(Duration::ZERO)
            .expect("mock recv should succeed")
            .expect("queued frame should be returned");
        assert_eq!(src, ip());
        assert_eq!(port, ECHONET_PORT);
        assert_eq!(bytes, frame.build());
    }

    #[test]
    fn set_multicast_interface_is_stored() {
        let mut mock = MockTransport::new();
        assert_eq!(mock.last_interface(), None);
        let iface = Ipv4Addr::new(192, 0, 2, 254);
        mock.set_multicast_interface(Some(iface))
            .expect("mock set_multicast_interface should succeed");
        assert_eq!(mock.last_interface(), Some(iface));
        mock.set_multicast_interface(None)
            .expect("mock set_multicast_interface should succeed");
        assert_eq!(mock.last_interface(), None);
    }

    #[test]
    fn lock_path_honours_enl_lock_path_override() {
        // The only test that touches the process environment. The variable is
        // removed before asserting so a failure cannot leak it to other tests.
        env::set_var("ENL_LOCK_PATH", "/tmp/enl-test-override.lock");
        let overridden = RealSocket::lock_path();
        env::remove_var("ENL_LOCK_PATH");
        assert_eq!(overridden, PathBuf::from("/tmp/enl-test-override.lock"));
    }

    fn unique_lock_path(tag: &str) -> PathBuf {
        env::temp_dir().join(format!(
            "enl-transport-test-{}-{tag}.lock",
            std::process::id()
        ))
    }

    fn open_and_lock(path: &PathBuf) -> File {
        let holder = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
            .expect("test holder should open the lock file");
        holder.try_lock().expect("test holder should take the lock");
        holder
    }

    #[test]
    fn acquire_lock_times_out_when_lock_is_held() {
        let path = unique_lock_path("busy");
        let _ = std::fs::remove_file(&path);
        let holder = open_and_lock(&path);

        let result = acquire_lock(&path, Duration::from_millis(50));
        drop(holder);
        let _ = std::fs::remove_file(&path);

        let err = match result {
            Ok(_) => panic!("acquire_lock should fail while the lock is held"),
            Err(e) => e,
        };
        assert_eq!(err.kind(), ErrKind::Network);
        assert_eq!(err.exit_code(), 5);
    }

    #[test]
    fn acquire_lock_succeeds_after_holder_releases() {
        let path = unique_lock_path("released");
        let _ = std::fs::remove_file(&path);
        let holder = open_and_lock(&path);
        let releaser = thread::spawn(move || {
            thread::sleep(Duration::from_millis(75));
            drop(holder);
        });

        let result = acquire_lock(&path, Duration::from_secs(2));
        let acquired = match result {
            Ok(file) => file,
            Err(e) => {
                let _ = releaser.join();
                let _ = std::fs::remove_file(&path);
                panic!("acquire_lock should succeed after release: {e}");
            }
        };
        drop(acquired);
        releaser.join().expect("releaser thread should finish");
        let _ = std::fs::remove_file(&path);
    }
}
