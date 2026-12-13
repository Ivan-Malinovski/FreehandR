//! Browser and desktop API. The public static files are bundled with the API that serves them. Session data
//! needs a bearer token or a short-lived, read-only asset ticket. Nothing listens off loopback.
mod access;
mod daemon;
mod files;
#[cfg(feature = "gui")]
pub(crate) use {files::local_image, live::saved_context, storage::update_seen, workbench::activity_row};
mod http;
mod live;
mod native;
pub(crate) use native::DesktopSession;
mod preview;
mod routes;
mod settings;
mod sidebar;
mod storage;
mod terminals;
mod workbench;

use crate::{
    pyjson,
    runtime::{agent::VERSION, auth},
};
use http::{Reply, Request};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{self, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    Arc, Mutex,
};
use std::thread;
use std::time::{Duration, Instant};

type Result<T> = std::result::Result<T, Error>;
#[derive(Debug)]
struct Error {
    status: u16,
    data: Value,
}
impl Error {
    fn new(status: u16, msg: &str) -> Self {
        Self { status, data: json!({"error":msg,"code":"error"}) }
    }
    fn code(mut self, code: &str) -> Self {
        self.data["code"] = json!(code);
        self
    }
    fn bad(msg: &str) -> Self {
        Self::new(400, msg)
    }
    fn missing() -> Self {
        Self::new(404, "Not found.")
    }
    fn refused(msg: impl AsRef<str>) -> Self {
        let mut e = Self::new(409, msg.as_ref()).code("refused");
        e.data["detail"] = json!("");
        e
    }
}
impl From<io::Error> for Error {
    fn from(_: io::Error) -> Self {
        Self::new(500, "Could not access Freehand's local files.")
    }
}

struct Hub {
    cwd: PathBuf,
    port: u16,
    token: String,
    tickets: Mutex<access::Tickets>,
    previews: preview::Previews,
    sessions: Mutex<HashMap<String, Arc<live::Conversation>>>,
    started: f64,
    workbench_lock: Mutex<()>,
    signin: Mutex<settings::SignIn>,
    limits: workbench::limits::Cache,
    terminals: terminals::Terminals,
    pull_requests: workbench::git::PullRequests,
    build: String,
    closing: AtomicBool,
    connections: AtomicUsize,
    last: Mutex<Instant>,
    idle: f64,
}

impl Hub {
    fn new(port: u16, background: bool) -> io::Result<Self> {
        Ok(Self {
            cwd: std::env::current_dir()?.canonicalize()?,
            port,
            token: access::token(),
            tickets: Mutex::default(),
            previews: preview::Previews::default(),
            sessions: Mutex::default(),
            started: crate::util::now(),
            workbench_lock: Mutex::default(),
            signin: Mutex::default(),
            limits: workbench::limits::Cache::default(),
            terminals: terminals::Terminals::default(),
            pull_requests: workbench::git::PullRequests::default(),
            build: if background { daemon::build()? } else { String::new() },
            closing: false.into(),
            connections: 0.into(),
            last: Mutex::new(Instant::now()),
            idle: std::env::var("FREEHAND_WEB_IDLE_S")
                .ok()
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|s| s.is_finite() && *s >= 0.)
                .unwrap_or(600.),
        })
    }
    fn address(&self) -> String {
        format!("http://127.0.0.1:{}/?token={}", self.port, self.token)
    }
    fn busy(&self) -> bool {
        self.terminals.active() || self.sessions.lock().unwrap().values().any(|c| c.busy())
    }
    fn request(&self, sock: &TcpStream) -> Result<Option<Reply>> {
        // BSD accepts inherit O_NONBLOCK from the listener. Partial headers, bodies and SSE writes
        // must wait for the peer up to the per-connection deadline.
        sock.set_nonblocking(false)?;
        sock.set_read_timeout(Some(Duration::from_secs(10)))?;
        sock.set_write_timeout(Some(Duration::from_secs(15)))?;
        let mut reader = BufReader::new(sock);
        let req = Request::read(&mut reader)?;
        if let Some(reply) = self.authorize(&req)? {
            return Ok(Some(reply));
        }
        *self.last.lock().unwrap() = Instant::now();
        let parts = req.path.split('/').filter(|s| !s.is_empty()).collect::<Vec<_>>();
        if req.post {
            let data = req.body(&mut reader)?;
            return self.post(&parts, &data).map(|v| Some(Reply::json(&v)));
        }
        if let ["api", "sessions", sid, "events"] = parts.as_slice() {
            let after = req
                .headers
                .get("last-event-id")
                .map(String::as_str)
                .or_else(|| req.query["after"].as_str())
                .and_then(|s| s.parse().ok());
            let session = self.controller(sid)?;
            // A closed page is detected by a failed write, sometimes only on the second ping.
            // Don't let a disconnected listener outlive a short idle interval.
            let seconds = if self.build.is_empty() { 15. } else { (self.idle / 4.).clamp(0.5, 15.) };
            let _ = session.events(sock, after, &self.closing, Duration::from_secs_f64(seconds));
            return Ok(None);
        }
        self.get(&parts, &req.query).map(Some)
    }
    fn handle(&self, sock: TcpStream) {
        match self.request(&sock) {
            Ok(Some(reply)) => {
                let _ = reply.send(&sock);
            }
            Ok(None) => {}
            Err(err) => {
                let _ = Reply::json(&err.data).status(err.status).send(&sock);
            }
        }
    }
    fn serve(self: Arc<Self>, listener: TcpListener) -> io::Result<()> {
        listener.set_nonblocking(true)?;
        let idle = self.idle;
        let mut sweep = Instant::now();
        let mut fail = None;
        while !STOP.load(Ordering::Acquire) && !self.closing.load(Ordering::Acquire) {
            match listener.accept() {
                Ok((stream, peer)) => {
                    if !peer.ip().is_loopback() || self.connections.load(Ordering::Acquire) >= 256 {
                        continue;
                    }
                    let hub = self.clone();
                    self.connections.fetch_add(1, Ordering::AcqRel);
                    if thread::Builder::new()
                        .name("freehand-http".into())
                        .spawn(move || {
                            let _connection = Connection(&hub);
                            hub.handle(stream);
                        })
                        .is_err()
                    {
                        self.connections.fetch_sub(1, Ordering::AcqRel);
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(8)),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    fail = Some(e);
                    break;
                }
            }
            if !self.build.is_empty() && sweep.elapsed().as_secs_f64() >= (idle / 4.).clamp(0.05, 30.) {
                sweep = Instant::now();
                let occupied = self.busy() || self.sessions.lock().unwrap().values().any(|c| c.watched());
                let mut last = self.last.lock().unwrap();
                if occupied {
                    *last = Instant::now()
                } else if last.elapsed().as_secs_f64() >= idle {
                    break;
                }
            }
        }
        self.closing.store(true, Ordering::Release);
        drop(listener);
        self.signin.lock().unwrap().cancel();
        self.terminals.close();
        let sessions = self.sessions.lock().unwrap().values().cloned().collect::<Vec<_>>();
        for c in &sessions {
            c.close();
        }
        for c in &sessions {
            c.join();
        }
        if let Some(e) = fail {
            return Err(e);
        }
        Ok(())
    }
}

struct Connection<'a>(&'a Hub);
impl Drop for Connection<'_> {
    fn drop(&mut self) {
        self.0.connections.fetch_sub(1, Ordering::AcqRel);
    }
}

static STOP: AtomicBool = AtomicBool::new(false);
extern "C" fn stop(_: libc::c_int) {
    STOP.store(true, Ordering::Release);
}

fn launch(port: u16, no_open: bool, background: bool, daemon: bool, as_json: bool) -> io::Result<()> {
    if background && !daemon {
        println!("{}", pyjson::dumps(&daemon::ensure()?));
        return Ok(());
    }
    let listener = TcpListener::bind(("127.0.0.1", if daemon { 0 } else { port }))
        .map_err(|e| io::Error::other(format!("Could not listen on 127.0.0.1:{port} ({e}).")))?;
    let hub = Arc::new(Hub::new(listener.local_addr()?.port(), daemon)?);
    // SAFETY: this subcommand owns the process. The handlers only store to a static atomic.
    unsafe {
        libc::signal(libc::SIGTERM, stop as *const () as libc::sighandler_t);
        libc::signal(libc::SIGINT, stop as *const () as libc::sighandler_t);
    }
    let _published = if daemon {
        Some(daemon::Published::open(&hub)?)
    } else {
        let url = hub.address();
        if as_json {
            println!("{}", pyjson::dumps(&json!({"url":url,"version":VERSION})))
        } else {
            println!(
                "Freehand {VERSION} is at {url}\n\
                It answers this machine only, and only someone with this address. Ctrl-C stops it."
            );
            if !no_open {
                auth::open_browser(&url)
            }
        }
        io::stdout().flush()?;
        None
    };
    hub.serve(listener)
}
pub(crate) fn run(port: u16, no_open: bool, background: bool, daemon: bool, as_json: bool) -> i32 {
    match launch(port, no_open, background, daemon, as_json) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}
