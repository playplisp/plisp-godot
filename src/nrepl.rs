//! Live editing: an nREPL server in the running game, on the shared core `plisp-nrepl` (CADR-0231), and the
//! small client the editor uses to talk to it. Plan: `docs/nrepl.md`.
//!
//! The server binds to 127.0.0.1 only and uses `Auth::Loopback`, so Calva, CIDER and Godot's own editor on the
//! same machine connect with plain nREPL. `PlispNode` drives it once per frame, between script runs, never from
//! inside an eval.

use crate::rt;
use plisp_nrepl::bencode::{self, Dict, Value as B};
use plisp_nrepl::{
    Auth, Completion, Config, EvalHost, EvalOutcome, Evaluator, FileInfo, Incoming, NoAudit, PeerId, Server,
    SessionError, Stop, Transport, TransportError,
};
use std::cell::RefCell;
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

pub const DEFAULT_PORT: u16 = 7888;

/// How to run the project on this computer: Godot's shortcut is Cmd+B on macOS and F5 elsewhere.
pub fn run_hint() -> &'static str {
    if cfg!(target_os = "macos") { "click ▶ at the top right, or press Cmd+B" } else { "click ▶ at the top right, or press F5" }
}

/// The eval-at-cursor shortcut on this computer.
pub fn eval_hint() -> &'static str {
    if cfg!(target_os = "macos") { "Cmd+Enter" } else { "Ctrl+Enter" }
}

// ---- framing ---------------------------------------------------------------------------------------------------

/// The length of the one bencode value at the start of `b`, or None when it is not complete yet.
pub fn frame_len(b: &[u8]) -> Option<usize> {
    fn value(b: &[u8], at: usize, depth: usize) -> Option<usize> {
        if depth > bencode::MAX_DEPTH {
            return Some(b.len().max(at + 1)); // let the decoder refuse it
        }
        match *b.get(at)? {
            b'i' => Some(at + b[at..].iter().position(|&c| c == b'e')? + 1),
            b'l' | b'd' => {
                let mut p = at + 1;
                while *b.get(p)? != b'e' {
                    p = value(b, p, depth + 1)?;
                }
                Some(p + 1)
            }
            b'0'..=b'9' => {
                let colon = at + b[at..].iter().position(|&c| c == b':')?;
                let n: usize = std::str::from_utf8(&b[at..colon]).ok()?.parse().ok()?;
                let end = colon + 1 + n;
                (end <= b.len()).then_some(end)
            }
            _ => Some(at + 1), // a bad byte: hand it over and let the decoder refuse it
        }
    }
    value(b, 0, 0)
}

// ---- the game's transport --------------------------------------------------------------------------------------

struct Conn {
    peer: PeerId,
    stream: TcpStream,
    buf: Vec<u8>,
    closed: bool,
}

/// A non-blocking TCP listener on 127.0.0.1 and its connections, polled once per frame.
pub struct TcpTransport {
    listener: TcpListener,
    conns: Vec<Conn>,
    next: u64,
}

impl TcpTransport {
    pub fn bind(port: u16) -> std::io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", port))?;
        listener.set_nonblocking(true)?;
        Ok(TcpTransport { listener, conns: Vec::new(), next: 1 })
    }

    pub fn port(&self) -> u16 {
        self.listener.local_addr().map(|a| a.port()).unwrap_or(0)
    }

    fn pump(&mut self) {
        while let Ok((stream, addr)) = self.listener.accept() {
            if !addr.ip().is_loopback() || stream.set_nonblocking(true).is_err() {
                continue;
            }
            let _ = stream.set_nodelay(true);
            self.conns.push(Conn { peer: PeerId(format!("tcp-{}", self.next)), stream, buf: Vec::new(), closed: false });
            self.next += 1;
        }
        let mut chunk = [0u8; 8192];
        for c in &mut self.conns {
            loop {
                match c.stream.read(&mut chunk) {
                    Ok(0) => {
                        c.closed = true;
                        break;
                    }
                    Ok(n) => c.buf.extend_from_slice(&chunk[..n]),
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    Err(_) => {
                        c.closed = true;
                        break;
                    }
                }
                if c.buf.len() > Config::MAX_MESSAGE * 4 {
                    c.closed = true; // a client that floods is dropped
                    break;
                }
            }
        }
    }

    fn take(&mut self) -> Option<Incoming> {
        for c in &mut self.conns {
            if let Some(n) = frame_len(&c.buf) {
                let bytes: Vec<u8> = c.buf.drain(..n).collect();
                return Some(Incoming { peer: c.peer.clone(), bytes });
            }
        }
        self.conns.retain(|c| !(c.closed && c.buf.is_empty()));
        None
    }
}

impl Transport for TcpTransport {
    fn recv(&mut self, _wait_ms: u32) -> Option<Incoming> {
        // Never waits: the game's frame must not stall on the network.
        self.pump();
        self.take()
    }

    fn poll_interrupt(&mut self) -> Option<Incoming> {
        self.pump();
        self.take()
    }

    fn send(&mut self, to: &PeerId, bytes: &[u8]) -> Result<(), TransportError> {
        let Some(c) = self.conns.iter_mut().find(|c| &c.peer == to) else { return Err(TransportError::Gone) };
        let _ = c.stream.set_nonblocking(false);
        let r = c.stream.write_all(bytes).map_err(|_| TransportError::Gone);
        let _ = c.stream.set_nonblocking(true);
        r
    }

    fn is_loopback(&self, peer: &PeerId) -> bool {
        // Only loopback connections are accepted (see `pump`).
        self.conns.iter().any(|c| &c.peer == peer)
    }
}

// ---- the game's evaluator --------------------------------------------------------------------------------------

/// One nREPL session: its current namespace.
pub struct Session {
    ns: String,
}

pub struct GameEvaluator;

impl Evaluator for GameEvaluator {
    type Session = Session;

    fn open_session(&mut self) -> Result<Session, SessionError> {
        Ok(Session { ns: "user".into() })
    }

    fn clone_session(&mut self, from: &Session) -> Result<Session, SessionError> {
        Ok(Session { ns: from.ns.clone() })
    }

    fn eval(
        &mut self,
        session: &mut Session,
        code: &str,
        ns: Option<&str>,
        _file: Option<&FileInfo<'_>>,
        host: &mut dyn EvalHost,
    ) -> EvalOutcome {
        let rt = rt::runtime();
        let (values, after, err) = rt.eval_each(code, Some(ns.unwrap_or(&session.ns)));
        session.ns = after.clone();
        let stop = match err {
            None => Stop::Done,
            Some(e) if e.contains("step budget") => Stop::Steps,
            Some(e) => {
                host.print(plisp_nrepl::Stream::Err, &format!("{e}\n"));
                Stop::Error(e)
            }
        };
        EvalOutcome { values, ns: after, stop }
    }

    fn completions(&mut self, _s: &Session, _prefix: &str, _ns: Option<&str>) -> Vec<Completion> {
        Vec::new()
    }

    fn lookup(&mut self, _s: &Session, _sym: &str, _ns: Option<&str>) -> Option<Vec<(String, String)>> {
        None
    }

    fn versions(&self) -> Vec<(String, String)> {
        vec![("plisp-godot".into(), env!("CARGO_PKG_VERSION").into())]
    }
}

// ---- the per-frame driver --------------------------------------------------------------------------------------

struct Running {
    server: Server<GameEvaluator, NoAudit>,
    transport: TcpTransport,
    started: Instant,
}

thread_local! {
    static SERVER: RefCell<Option<Running>> = const { RefCell::new(None) };
    static FAILED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Start the server if it is not running. Returns the port, or an error message once.
pub fn ensure_started(port: u16) -> Result<Option<u16>, String> {
    if FAILED.with(|f| f.get()) {
        return Ok(None);
    }
    SERVER.with(|s| {
        if s.borrow().is_some() {
            return Ok(None);
        }
        let transport = TcpTransport::bind(port).map_err(|e| {
            FAILED.with(|f| f.set(true));
            format!("cannot listen on 127.0.0.1:{port}: {e}")
        })?;
        let mut config = Config::new(Auth::Loopback);
        config.enabled = true;
        let mut server = Server::new(config, GameEvaluator, NoAudit);
        server.enable(fresh_epoch());
        let port = transport.port();
        *s.borrow_mut() = Some(Running { server, transport, started: Instant::now() });
        Ok(Some(port))
    })
}

fn fresh_epoch() -> [u8; 16] {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    let mut e = [0u8; 16];
    e.copy_from_slice(&t.to_le_bytes());
    e
}

/// Close the listener and every connection.
pub fn stop() {
    SERVER.with(|s| *s.borrow_mut() = None);
    FAILED.with(|f| f.set(false));
}

/// Handle every waiting message, then tick. Call once per frame, outside any script run.
pub fn pump() {
    SERVER.with(|s| {
        let mut s = s.borrow_mut();
        let Some(r) = s.as_mut() else { return };
        let mut budget = 32; // messages per frame
        while budget > 0 {
            let Some(msg) = r.transport.recv(0) else { break };
            let now = r.started.elapsed().as_millis() as u64;
            r.server.handle(msg, &mut r.transport, now);
            budget -= 1;
        }
        r.server.tick(r.started.elapsed().as_millis() as u64);
    });
}

// ---- the editor's client ---------------------------------------------------------------------------------------

/// What one eval sent back.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Reply {
    pub values: Vec<String>,
    pub out: String,
    pub err: String,
    pub ns: Option<String>,
}

fn bytes(s: &str) -> B {
    B::Bytes(s.as_bytes().to_vec())
}

/// Send `code` to the game's server and wait (at most `timeout`) for the reply. Used by the editor's
/// eval-at-cursor and REPL panel; Calva and CIDER speak the same protocol.
pub fn eval_remote(port: u16, code: &str, ns: Option<&str>, timeout: Duration) -> Result<Reply, String> {
    let mut stream = TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(500))
        .map_err(|_| format!("no running game: run the project first ({})", run_hint()))?;
    stream.set_read_timeout(Some(Duration::from_millis(100))).ok();
    let mut msg = Dict::new();
    msg.insert(b"op".to_vec(), bytes("eval"));
    msg.insert(b"code".to_vec(), bytes(code));
    let id = format!(
        "godot-{}",
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)
    );
    msg.insert(b"id".to_vec(), bytes(&id));
    if let Some(ns) = ns {
        msg.insert(b"ns".to_vec(), bytes(ns));
    }
    stream.write_all(&bencode::encode(&msg)).map_err(|e| e.to_string())?;
    let deadline = Instant::now() + timeout;
    let mut buf = Vec::new();
    let mut reply = Reply::default();
    let mut chunk = [0u8; 8192];
    loop {
        while let Some(n) = frame_len(&buf) {
            let one: Vec<u8> = buf.drain(..n).collect();
            let d = bencode::decode_lenient(&one).map_err(|e| format!("bad reply: {e:?}"))?;
            if let Some(v) = bencode::text(&d, "value") {
                reply.values.push(v.to_string());
            }
            if let Some(o) = bencode::text(&d, "out") {
                reply.out.push_str(o);
            }
            if let Some(e) = bencode::text(&d, "err") {
                reply.err.push_str(e);
            }
            if let Some(e) = bencode::text(&d, "ex") {
                if reply.err.is_empty() {
                    reply.err.push_str(e);
                }
            }
            if let Some(n) = bencode::text(&d, "ns") {
                reply.ns = Some(n.to_string());
            }
            if let Some(B::List(st)) = d.get(b"status".as_slice()) {
                if st.iter().any(|s| s == &bytes("done")) {
                    return Ok(reply);
                }
            }
        }
        if Instant::now() > deadline {
            return Err("the game did not answer in time".into());
        }
        match stream.read(&mut chunk) {
            Ok(0) => return Err("the game closed the connection".into()),
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(e) => return Err(e.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_whole_messages_only() {
        let mut d = Dict::new();
        d.insert(b"op".to_vec(), bytes("eval"));
        d.insert(b"code".to_vec(), bytes("(+ 1 2)"));
        let one = bencode::encode(&d);
        assert_eq!(frame_len(&one), Some(one.len()));
        assert_eq!(frame_len(&one[..one.len() - 1]), None);
        let mut two = one.clone();
        two.extend_from_slice(&one);
        assert_eq!(frame_len(&two), Some(one.len()));
        assert_eq!(frame_len(b"d2:op4:ev"), None);
    }

    #[test]
    fn the_evaluator_keeps_the_session_namespace() {
        struct Quiet;
        impl EvalHost for Quiet {
            fn print(&mut self, _: plisp_nrepl::Stream, _: &str) {}
            fn interrupted(&mut self) -> bool {
                false
            }
        }
        let mut ev = GameEvaluator;
        let mut s = ev.open_session().unwrap();
        rt::runtime().load("t.plisp", "(ns t.repl) (def speed 400)").unwrap();
        let o = ev.eval(&mut s, "(def speed 900)", Some("t.repl"), None, &mut Quiet);
        assert_eq!(o.stop, Stop::Done);
        assert_eq!(o.values, vec!["#'t.repl/speed".to_string()]);
        let o = ev.eval(&mut s, "speed", None, None, &mut Quiet);
        assert_eq!(o.values, vec!["900".to_string()]);
        assert_eq!(o.ns, "t.repl");
    }
}

#[cfg(test)]
mod end_to_end {
    use super::*;

    /// The whole path the editor and Calva take: TCP, framing, the core's server, the evaluator.
    #[test]
    fn eval_over_tcp() {
        rt::runtime().load("t.plisp", "(ns t.e2e) (def speed 400)").unwrap();
        let port = 17888;
        ensure_started(port).unwrap();
        let client = std::thread::spawn(move || eval_remote(port, "(def speed 900) speed", Some("t.e2e"), Duration::from_secs(5)));
        let deadline = Instant::now() + Duration::from_secs(5);
        while !client.is_finished() && Instant::now() < deadline {
            pump();
            std::thread::sleep(Duration::from_millis(5));
        }
        let reply = client.join().unwrap().unwrap();
        assert_eq!(reply.values, vec!["#'t.e2e/speed".to_string(), "900".to_string()]);
    }
}
