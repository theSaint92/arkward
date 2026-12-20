//! Live connection to nineveh, LOA Logs' capture process.
//!
//! A background thread connects to `127.0.0.1:<port>`, sends Arkward's read-only handshake
//! (copies of all packets, hold none), and feeds every packet copy to the login collector. It
//! reconnects on its own whenever LOA Logs restarts.
//!
//! The thread only reads after the handshake. It reads continuously and does little work per
//! message, so nineveh never waits on us.

use std::io::{ErrorKind, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::thread;
use std::time::{Duration, Instant};

use arkward_core::ipc::{handshake_frame, FrameReader, ServerMessage};
use arkward_core::session::{LoginCollector, LoginSnapshot};

/// How long to wait between connection attempts while LOA Logs isn't running.
const RETRY_DELAY: Duration = Duration::from_secs(3);
/// After nineveh refuses the handshake, wait longer before trying again.
const REFUSED_RETRY_DELAY: Duration = Duration::from_secs(15);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
/// LOA Logs waits 5 seconds for the handshake reply too.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
/// Read timeout while connected, so idle logins are still finished on time.
const POLL_INTERVAL: Duration = Duration::from_millis(500);

/// What the connection thread reports.
#[derive(Debug)]
pub enum Event {
    /// Not connected; LOA Logs (nineveh) isn't reachable.
    Disconnected,
    /// nineveh closed the connection or didn't answer the handshake.
    Refused(String),
    /// Handshake accepted. `game_connections` is how many game connections nineveh sees.
    Connected {
        game_connections: usize,
    },
    GameConnections(usize),
    /// A character login's achievement list arrived.
    Login(Box<LoginSnapshot>),
}

/// Starts the connection thread. `on_event` is called from that thread.
pub fn spawn(port: u16, on_event: impl Fn(Event) + Send + 'static) {
    thread::Builder::new()
        .name("nineveh".into())
        .spawn(move || run(port, &on_event))
        .expect("failed to start the nineveh thread");
}

fn run(port: u16, on_event: &dyn Fn(Event)) {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let started = Instant::now();
    let mut was_connected = true; // report the first Disconnected
    loop {
        let delay = match TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT) {
            Err(_) => {
                if was_connected {
                    on_event(Event::Disconnected);
                    was_connected = false;
                }
                RETRY_DELAY
            }
            Ok(stream) => match session(stream, started, on_event) {
                // Ended after a working connection, e.g. LOA Logs closed: retry soon.
                Ok(()) => {
                    on_event(Event::Disconnected);
                    was_connected = false;
                    RETRY_DELAY
                }
                Err(reason) => {
                    on_event(Event::Refused(reason));
                    was_connected = true; // report Disconnected once it's really gone
                    REFUSED_RETRY_DELAY
                }
            },
        };
        thread::sleep(delay);
    }
}

/// One connection. `Err` means the handshake failed; `Ok` means it worked and the connection
/// ended later.
fn session(
    mut stream: TcpStream,
    started: Instant,
    on_event: &dyn Fn(Event),
) -> Result<(), String> {
    let now_ms = || started.elapsed().as_millis() as u64;
    let _ = stream.set_nodelay(true);
    stream
        .write_all(&handshake_frame())
        .map_err(|e| format!("couldn't send the handshake: {e}"))?;

    let mut reader = FrameReader::new();
    let mut buf = vec![0u8; 256 * 1024];

    // Handshake reply.
    stream
        .set_read_timeout(Some(HANDSHAKE_TIMEOUT))
        .map_err(|e| e.to_string())?;
    let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
    let first = loop {
        if let Some(frame) = reader.next_frame().map_err(|e| e.to_string())? {
            break frame;
        }
        if Instant::now() >= deadline {
            return Err("no answer to the handshake".into());
        }
        match stream.read(&mut buf) {
            Ok(0) => return Err("nineveh closed the connection after the handshake".into()),
            Ok(n) => reader.push(&buf[..n]),
            Err(e) if is_timeout(&e) => return Err("no answer to the handshake".into()),
            Err(e) => return Err(format!("connection error during the handshake: {e}")),
        }
    };
    if ServerMessage::of(&first) != Some(ServerMessage::HandshakeAck) {
        return Err(format!(
            "unexpected handshake answer (message type {:?})",
            first.first()
        ));
    }
    let mut game_connections = 0usize;
    on_event(Event::Connected { game_connections });

    // Connected: read everything, hand logins over.
    stream
        .set_read_timeout(Some(POLL_INTERVAL))
        .map_err(|e| e.to_string())?;
    let mut collector = LoginCollector::new();
    loop {
        loop {
            match reader.next_frame() {
                Ok(Some(payload)) => {
                    match ServerMessage::of(&payload) {
                        Some(ServerMessage::PacketReceived) => {
                            if let Some(s) = collector.push(now_ms(), &payload) {
                                on_event(Event::Login(Box::new(s)));
                            }
                        }
                        // `01 <count> ...`: the count is a single byte for fewer than 128.
                        Some(ServerMessage::Connected) => {
                            game_connections = payload.get(1).map_or(0, |&n| n as usize);
                            on_event(Event::GameConnections(game_connections));
                        }
                        Some(ServerMessage::NewConnection) => {
                            game_connections += 1;
                            on_event(Event::GameConnections(game_connections));
                        }
                        Some(ServerMessage::ConnectionClosed) => {
                            game_connections = game_connections.saturating_sub(1);
                            on_event(Event::GameConnections(game_connections));
                        }
                        _ => {}
                    }
                }
                Ok(None) => break,
                // Lost sync with the stream: reconnect.
                Err(_) => return Ok(()),
            }
        }
        if let Some(s) = collector.poll(now_ms()) {
            on_event(Event::Login(Box::new(s)));
        }
        match stream.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => reader.push(&buf[..n]),
            Err(e) if is_timeout(&e) => {}
            Err(_) => return Ok(()),
        }
    }
}

fn is_timeout(e: &std::io::Error) -> bool {
    matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::mpsc;

    fn frame(payload: &[u8]) -> Vec<u8> {
        let mut f = (payload.len() as u32).to_le_bytes().to_vec();
        f.extend_from_slice(payload);
        f
    }

    /// A fake nineveh: checks our handshake, acks, reports one game connection, then closes.
    #[test]
    fn handshake_and_events_against_fake_nineveh() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut got = [0u8; 10];
            s.read_exact(&mut got).unwrap();
            assert_eq!(got.to_vec(), handshake_frame());
            s.write_all(&frame(&[0x00])).unwrap();
            s.write_all(&frame(&[0x01, 0x00])).unwrap();
            s.write_all(&frame(&[0x02, 0x04, 0x17, 0, 0, 0, 0, 0, 0]))
                .unwrap();
        });
        let (tx, rx) = mpsc::channel();
        let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let result = session(stream, Instant::now(), &|e| {
            tx.send(format!("{e:?}")).unwrap()
        });
        server.join().unwrap();
        assert_eq!(result, Ok(()));
        let events: Vec<String> = rx.try_iter().collect();
        assert_eq!(
            events,
            [
                "Connected { game_connections: 0 }",
                "GameConnections(0)",
                "GameConnections(1)"
            ]
        );
    }

    #[test]
    fn closed_after_handshake_is_refused() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut got = [0u8; 10];
            s.read_exact(&mut got).unwrap();
        });
        let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let result = session(stream, Instant::now(), &|_| {});
        server.join().unwrap();
        assert!(result.unwrap_err().contains("closed"));
    }
}
