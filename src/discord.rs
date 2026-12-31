//! `vega discord-ipc <app-id> <state-file>`: the helper behind the bundled
//! `discord` plugin.
//!
//! mpv scripts cannot open Unix sockets, and Discord drops a presence as soon
//! as the IPC connection that set it closes, so the connection has to live in
//! a long-running process. mpv's `subprocess` command cannot stream to a
//! child's stdin, so the plugin writes the activity JSON to `<state-file>`
//! instead and this helper sends it whenever it changes. It exits (closing the
//! connection, which clears the presence) when the player that started it
//! goes away.
//!
//! Exit status 3 means Discord rejected the handshake (usually a wrong
//! application id), so the plugin can say so instead of retrying.

use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::process::parent_id;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const OP_HANDSHAKE: u32 = 0;
const OP_FRAME: u32 = 1;
const OP_CLOSE: u32 = 2;
const OP_PING: u32 = 3;
const OP_PONG: u32 = 4;

const POLL: Duration = Duration::from_millis(500);
/// Discord throttles SET_ACTIVITY (about five per 20 s); seeking can change
/// the state faster than that, and only the latest one matters.
const MIN_SEND_INTERVAL: Duration = Duration::from_secs(2);
const RETRY: Duration = Duration::from_secs(15);

pub fn run(app_id: &str, state_file: &Path) -> ExitCode {
    if app_id.is_empty() || !app_id.bytes().all(|b| b.is_ascii_digit()) {
        eprintln!("vega discord-ipc: the application id must be a number");
        return ExitCode::from(3);
    }
    let parent = parent_id();
    let mut conn: Option<Connection> = None;
    let mut next_try = Instant::now();
    let mut sent: Option<String> = None;
    let mut last_send = Instant::now() - MIN_SEND_INTERVAL;

    while parent_id() == parent {
        if conn.as_ref().is_some_and(|c| !c.alive()) {
            conn = None;
            next_try = Instant::now() + RETRY;
        }
        if conn.is_none() && Instant::now() >= next_try {
            match Connection::open(app_id, &socket_candidates()) {
                Ok(c) => {
                    conn = Some(c);
                    sent = None;
                }
                Err(ConnectError::Rejected(msg)) => {
                    eprintln!("vega discord-ipc: Discord rejected the connection: {msg}");
                    return ExitCode::from(3);
                }
                Err(ConnectError::Io) => next_try = Instant::now() + RETRY,
            }
        }
        if let Some(c) = &conn {
            let state = activity_from(&fs::read_to_string(state_file).unwrap_or_default());
            if sent.as_deref() != Some(state.as_str()) && last_send.elapsed() >= MIN_SEND_INTERVAL {
                if c.set_activity(parent, &state).is_ok() {
                    sent = Some(state);
                    last_send = Instant::now();
                } else {
                    conn = None;
                    next_try = Instant::now() + RETRY;
                }
            }
        }
        thread::sleep(POLL);
    }
    if let Some(c) = conn {
        let _ = c.set_activity(parent, "null");
    }
    ExitCode::SUCCESS
}

/// The activity object to send: the state file's JSON object, or `null`.
fn activity_from(text: &str) -> String {
    let t = text.trim();
    if t.starts_with('{') && t.ends_with('}') {
        t.to_owned()
    } else {
        "null".to_owned()
    }
}

/// Where Discord (and its Canary/PTB builds) listen, in the order the official
/// SDK tries them.
fn socket_candidates() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> =
        ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"].iter().filter_map(std::env::var_os).map(PathBuf::from).collect();
    dirs.push(PathBuf::from("/tmp"));
    dirs.iter().flat_map(|d| (0..10).map(move |i| d.join(format!("discord-ipc-{i}")))).collect()
}

fn encode(op: u32, payload: &str) -> Vec<u8> {
    let mut buf = Vec::with_capacity(8 + payload.len());
    buf.extend_from_slice(&op.to_le_bytes());
    buf.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    buf.extend_from_slice(payload.as_bytes());
    buf
}

fn read_frame(r: &mut impl Read) -> io::Result<(u32, String)> {
    let mut head = [0u8; 8];
    r.read_exact(&mut head)?;
    let op = u32::from_le_bytes(head[..4].try_into().unwrap());
    let len = u32::from_le_bytes(head[4..].try_into().unwrap()) as usize;
    if len > 1 << 20 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "frame too large"));
    }
    let mut body = vec![0u8; len];
    r.read_exact(&mut body)?;
    Ok((op, String::from_utf8_lossy(&body).into_owned()))
}

#[derive(Debug)]
enum ConnectError {
    /// Discord is not running, or the connection failed: try again later.
    Io,
    Rejected(String),
}

struct Connection {
    writer: Arc<Mutex<UnixStream>>,
    alive: Arc<AtomicBool>,
    nonce: std::cell::Cell<u64>,
}

impl Connection {
    fn open(app_id: &str, candidates: &[PathBuf]) -> Result<Self, ConnectError> {
        for path in candidates {
            if let Ok(stream) = UnixStream::connect(path) {
                return Self::handshake(stream, app_id);
            }
        }
        Err(ConnectError::Io)
    }

    fn handshake(mut stream: UnixStream, app_id: &str) -> Result<Self, ConnectError> {
        let hello = format!(r#"{{"v":1,"client_id":"{app_id}"}}"#);
        // Set this before writing: Discord may reject and close right away, and
        // macOS fails setsockopt with EINVAL once the peer has closed.
        stream.set_read_timeout(Some(Duration::from_secs(10))).map_err(|_| ConnectError::Io)?;
        stream.write_all(&encode(OP_HANDSHAKE, &hello)).map_err(|_| ConnectError::Io)?;
        match read_frame(&mut stream) {
            Ok((OP_FRAME, body)) if body.contains("\"READY\"") => {}
            Ok((OP_CLOSE, body)) => return Err(ConnectError::Rejected(body)),
            Ok((_, body)) => return Err(ConnectError::Rejected(body)),
            // Discord closes the socket without a reply for an unknown id.
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
                return Err(ConnectError::Rejected("connection closed during handshake".into()))
            }
            Err(_) => return Err(ConnectError::Io),
        }
        stream.set_read_timeout(None).map_err(|_| ConnectError::Io)?;
        let mut reader = stream.try_clone().map_err(|_| ConnectError::Io)?;
        let writer = Arc::new(Mutex::new(stream));
        let alive = Arc::new(AtomicBool::new(true));
        {
            let (writer, alive) = (writer.clone(), alive.clone());
            thread::spawn(move || {
                // Answer pings and drain replies so Discord's writes never block.
                while let Ok((op, body)) = read_frame(&mut reader) {
                    match op {
                        OP_PING => {
                            let _ = writer.lock().unwrap().write_all(&encode(OP_PONG, &body));
                        }
                        OP_CLOSE => break,
                        _ if body.contains("\"evt\":\"ERROR\"") => eprintln!("vega discord-ipc: {body}"),
                        _ => {}
                    }
                }
                alive.store(false, Ordering::SeqCst);
            });
        }
        Ok(Connection { writer, alive, nonce: std::cell::Cell::new(0) })
    }

    fn alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    fn set_activity(&self, pid: u32, activity: &str) -> io::Result<()> {
        let n = self.nonce.get() + 1;
        self.nonce.set(n);
        let payload = format!(r#"{{"cmd":"SET_ACTIVITY","args":{{"pid":{pid},"activity":{activity}}},"nonce":"{n}"}}"#);
        self.writer.lock().unwrap().write_all(&encode(OP_FRAME, &payload))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    #[test]
    fn frames_round_trip() {
        let bytes = encode(OP_FRAME, r#"{"a":1}"#);
        assert_eq!(&bytes[..8], &[1, 0, 0, 0, 7, 0, 0, 0]);
        assert_eq!(read_frame(&mut &bytes[..]).unwrap(), (OP_FRAME, r#"{"a":1}"#.to_owned()));
    }

    #[test]
    fn activity_is_object_or_null() {
        assert_eq!(activity_from(" {\"details\":\"x\"}\n"), "{\"details\":\"x\"}");
        assert_eq!(activity_from(""), "null");
        assert_eq!(activity_from("garbage"), "null");
    }

    fn temp_socket(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("vega-test-{}-{name}", std::process::id()));
        let _ = fs::remove_file(&p);
        p
    }

    #[test]
    fn handshake_then_activity() {
        let path = temp_socket("ok");
        let listener = UnixListener::bind(&path).unwrap();
        let server = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let (op, hello) = read_frame(&mut s).unwrap();
            assert_eq!(op, OP_HANDSHAKE);
            assert_eq!(hello, r#"{"v":1,"client_id":"123"}"#);
            s.write_all(&encode(OP_FRAME, r#"{"cmd":"DISPATCH","evt":"READY"}"#)).unwrap();
            s.write_all(&encode(OP_PING, "p")).unwrap();
            let mut got = Vec::new();
            for _ in 0..2 {
                got.push(read_frame(&mut s).unwrap());
            }
            got
        });
        let missing = temp_socket("missing");
        let conn = Connection::open("123", &[missing, path.clone()]).unwrap();
        conn.set_activity(42, r#"{"details":"Show"}"#).unwrap();
        let mut got = server.join().unwrap();
        got.sort();
        assert_eq!(got[0].0, OP_FRAME);
        assert_eq!(got[0].1, r#"{"cmd":"SET_ACTIVITY","args":{"pid":42,"activity":{"details":"Show"}},"nonce":"1"}"#);
        assert_eq!(got[1], (OP_PONG, "p".to_owned()));
        let _ = fs::remove_file(path);
    }

    #[test]
    fn rejected_handshake() {
        let path = temp_socket("bad");
        let listener = UnixListener::bind(&path).unwrap();
        thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            read_frame(&mut s).unwrap();
            s.write_all(&encode(OP_CLOSE, r#"{"code":4000,"message":"Invalid Client ID"}"#)).unwrap();
        });
        match Connection::open("1", std::slice::from_ref(&path)) {
            Err(ConnectError::Rejected(m)) => assert!(m.contains("Invalid Client ID")),
            other => panic!("unexpected {:?}", other.err()),
        }
        let _ = fs::remove_file(path);
    }
}
