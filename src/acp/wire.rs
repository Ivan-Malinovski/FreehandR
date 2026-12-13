//! Only protocol frames go to stdout. A slow reader applies backpressure to replay, and when it disappears
//! even a sender waiting on a full channel is released when the writer drops its receiver.
use super::{codex::Catalog, Server, MAX_BYTES};
use crate::{pyjson, util::Obj};
use serde_json::Value;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc,
};
use std::time::{Duration, Instant};
use std::{io, thread};

static INTERRUPTED: AtomicBool = AtomicBool::new(false);
extern "C" fn stop(_: libc::c_int) {
    INTERRUPTED.store(true, Ordering::Release);
}

#[derive(Clone)]
pub(super) struct Output {
    messages: mpsc::SyncSender<String>,
    gone: Arc<AtomicBool>,
}

impl Output {
    pub(super) fn send(&self, msg: &Value) {
        if !self.gone.load(Ordering::Acquire) {
            let _ = self.messages.send(pyjson::to_string(msg, pyjson::UNICODE) + "\n");
        }
    }
}

fn ready(fd: i32, events: i16) -> io::Result<bool> {
    let mut p = libc::pollfd { fd, events, revents: 0 };
    // SAFETY: one pollfd is valid for the duration of this call.
    let n = unsafe { libc::poll(&mut p, 1, 100) };
    if n < 0 {
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
    Ok(n > 0)
}

fn write_all(messages: mpsc::Receiver<String>) -> io::Result<()> {
    // SAFETY: stdout belongs exclusively to the protocol writer for the lifetime of this process.
    unsafe {
        let flags = libc::fcntl(1, libc::F_GETFL);
        if flags < 0 || libc::fcntl(1, libc::F_SETFL, flags | libc::O_NONBLOCK) < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    for message in messages {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut bytes = message.as_bytes();
        while !bytes.is_empty() {
            if Instant::now() >= deadline || INTERRUPTED.load(Ordering::Acquire) {
                return Err(io::ErrorKind::TimedOut.into());
            }
            if !ready(1, libc::POLLOUT)? {
                continue;
            }
            // SAFETY: bytes remains alive for this system call and the length is the slice's own length.
            let n = unsafe { libc::write(1, bytes.as_ptr().cast(), bytes.len()) };
            if n <= 0 {
                let e = io::Error::last_os_error();
                if n < 0 && matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted) {
                    continue;
                }
                return Err(e);
            }
            bytes = &bytes[n as usize..];
        }
    }
    Ok(())
}

fn read(server: &mut Server, gone: &AtomicBool) {
    let mut buf = vec![0u8; 65536];
    let mut frame = vec![];
    while !gone.load(Ordering::Acquire) && !INTERRUPTED.load(Ordering::Acquire) {
        let Ok(input) = ready(0, libc::POLLIN) else { break };
        if !input {
            continue;
        }
        // SAFETY: buf has room for every requested byte and there is just one reader of stdin.
        let n = unsafe { libc::read(0, buf.as_mut_ptr().cast(), buf.len()) };
        if n <= 0 {
            break;
        }
        for part in buf[..n as usize].split_inclusive(|c| *c == b'\n') {
            if gone.load(Ordering::Acquire) {
                return;
            }
            let body = part.strip_suffix(b"\n").unwrap_or(part);
            if frame.len() + body.len() > MAX_BYTES {
                server.error(-32600, "ACP message exceeds 16 MiB.");
                return;
            }
            frame.extend_from_slice(body);
            if body.len() < part.len() {
                server.receive(&frame);
                frame.clear();
            }
        }
    }
}

pub(crate) fn run(mut overrides: Obj, catalog: Option<&std::path::Path>) -> i32 {
    let catalog = if crate::runtime::cliproxy::active(&overrides) {
        Catalog::proxy(&overrides).map(Some)
    } else {
        catalog.map(|path| Catalog::load(path, &mut overrides)).transpose().map_err(str::to_owned)
    };
    let catalog = match catalog {
        Ok(catalog) => catalog,
        Err(message) => {
            eprintln!("freehand acp: {message}");
            return 2;
        }
    };
    // SAFETY: the signal handler only sets a static atomic flag. This subcommand owns the process.
    unsafe {
        libc::signal(libc::SIGTERM, stop as *const () as libc::sighandler_t);
        libc::signal(libc::SIGINT, stop as *const () as libc::sighandler_t);
    }
    let (messages, rx) = mpsc::sync_channel(128);
    let gone = Arc::new(AtomicBool::new(false));
    let ended = gone.clone();
    let writer = thread::spawn(move || {
        let _ = write_all(rx);
        ended.store(true, Ordering::Release);
    });
    {
        let mut server = Server::new(Output { messages, gone: gone.clone() }, overrides, catalog);
        read(&mut server, &gone);
        server.close();
    }
    let _ = writer.join();
    0
}
