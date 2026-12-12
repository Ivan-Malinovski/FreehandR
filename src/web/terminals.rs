//! Private, user-operated terminals. Output stays in a bounded in-memory scrollback, separate from the agent.
use super::{workbench::problem, Error, Result};
use crate::util::{self, s};
use nix::pty::{openpty, Winsize};
use rustix::{
    fs::{fcntl_getfl, fcntl_setfl, OFlags},
    io::{fcntl_setfd, FdFlags},
};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Terminals(Mutex<Vec<Terminal>>);

struct Terminal {
    id: String,
    name: String,
    owner: String,
    cwd: PathBuf,
    started: f64,
    child: Child,
    master: File,
    scroll: Arc<Mutex<Scroll>>,
    stop: Arc<AtomicBool>,
    reader: Option<thread::JoinHandle<()>>,
}

#[derive(Default)]
struct Scroll {
    output: VecDeque<char>,
    offset: usize,
    pending: Vec<u8>,
}

impl Scroll {
    fn push(&mut self, bytes: &[u8], eof: bool) {
        self.pending.extend_from_slice(bytes);
        let mut rest = &self.pending[..];
        while !rest.is_empty() {
            match std::str::from_utf8(rest) {
                Ok(s) => {
                    self.output.extend(s.chars());
                    rest = &[];
                }
                Err(e) => {
                    let good = e.valid_up_to();
                    self.output.extend(std::str::from_utf8(&rest[..good]).unwrap().chars());
                    rest = &rest[good..];
                    if e.error_len().is_none() && !eof {
                        break;
                    }
                    self.output.push_back(char::REPLACEMENT_CHARACTER);
                    rest = &rest[e.error_len().unwrap_or(rest.len())..];
                }
            }
        }
        self.pending.drain(..self.pending.len() - rest.len());
        let cut = self.output.len().saturating_sub(1_000_000);
        self.output.drain(..cut);
        self.offset += cut;
    }
}

fn read_output(mut file: File, buffer: Arc<Mutex<Scroll>>, stop: Arc<AtomicBool>) {
    let mut bytes = [0; 16384];
    while !stop.load(Ordering::Acquire) {
        match file.read(&mut bytes) {
            Ok(0) => break,
            Ok(n) => buffer.lock().unwrap().push(&bytes[..n], false),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                let mut poll = libc::pollfd { fd: file.as_raw_fd(), events: libc::POLLIN, revents: 0 };
                // SAFETY: the reader owns the descriptor for the call and supplies exactly one pollfd.
                unsafe {
                    libc::poll(&mut poll, 1, 100);
                }
            }
            Err(_) => break,
        }
    }
    buffer.lock().unwrap().push(&[], true);
}

fn size(d: &Value) -> Winsize {
    let number = |key: &str, default| d[key].as_i64().or_else(|| s(d, key).parse().ok()).unwrap_or(default);
    Winsize {
        ws_row: number("rows", 30).clamp(2, 200) as u16,
        ws_col: number("cols", 100).clamp(10, 500) as u16,
        ws_xpixel: 0,
        ws_ypixel: 0,
    }
}

impl Terminal {
    fn start(cwd: &Path, owner: &str, name: &str) -> io::Result<Self> {
        let pair = openpty(&size(&Value::Null), None)?;
        fcntl_setfd(&pair.master, FdFlags::CLOEXEC)?;
        fcntl_setfd(&pair.slave, FdFlags::CLOEXEC)?;
        fcntl_setfl(&pair.master, fcntl_getfl(&pair.master)? | OFlags::NONBLOCK)?;
        let master = File::from(pair.master);
        let slave = File::from(pair.slave);
        let file = master.try_clone()?;
        let shell = std::env::var_os("SHELL").filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/bash".into());
        let mut cmd = Command::new(shell);
        // Desktop launchers can supply no locale. In the C locale Bash treats multibyte input as
        // readline meta keys. Respect any locale the person chose.
        if std::env::var_os("LANG").is_none() {
            cmd.env("LANG", if cfg!(target_os = "macos") { "en_US.UTF-8" } else { "C.UTF-8" });
        }
        cmd.arg("-i")
            .current_dir(cwd)
            .env("TERM", "xterm-256color")
            .env("COLORTERM", "truecolor")
            .stdin(slave.try_clone()?)
            .stdout(slave.try_clone()?)
            .stderr(slave);
        // SAFETY: the child has the slave on fd 0. Only raw session/terminal syscalls run before exec.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut term = Self {
            id: uuid::Uuid::new_v4().simple().to_string(),
            name: util::clip(name, 60),
            owner: owner.into(),
            cwd: cwd.to_path_buf(),
            started: util::now(),
            child: cmd.spawn()?,
            master,
            scroll: Arc::default(),
            stop: Arc::default(),
            reader: None,
        };
        let (scroll, stop) = (term.scroll.clone(), term.stop.clone());
        term.reader =
            Some(thread::Builder::new().name("freehand-pty".into()).spawn(move || read_output(file, scroll, stop))?);
        Ok(term)
    }

    fn running(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    fn read(&mut self, after: usize) -> Value {
        let exit = self.child.try_wait().ok().flatten().map(|s| s.code().unwrap_or_else(|| -s.signal().unwrap_or(1)));
        let buf = self.scroll.lock().unwrap();
        let text = buf.output.iter().skip(after.saturating_sub(buf.offset)).collect::<String>();
        json!({"id":self.id,"cwd":self.cwd,"owner":self.owner,"started":self.started,"name":self.name,
            "output":text,"reset":after<buf.offset,"cursor":buf.offset+buf.output.len(),"exit":exit})
    }

    fn write(&mut self, text: &str) -> Result<()> {
        if !self.running() {
            return Err(problem(400, "This terminal has exited. Start a new terminal."));
        }
        let mut data = text.as_bytes();
        if data.len() > 65536 {
            return Err(problem(400, "Terminal input is limited to 64 KB."));
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        while !data.is_empty() {
            if Instant::now() >= deadline {
                return Err(problem(400, "Terminal input is blocked; only part of the paste may have been accepted."));
            }
            match self.master.write(data) {
                Ok(n) if n > 0 => data = &data[n..],
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(10)),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                _ => return Err(problem(400, "This terminal has closed.")),
            }
        }
        Ok(())
    }

    fn resize(&mut self, d: &Value) -> Result<()> {
        if self.running() {
            let size = size(d);
            // SAFETY: the kernel copies one initialized winsize from the supplied pointer.
            if unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ as _, &size) } < 0 {
                return Err(io::Error::last_os_error().into());
            }
        }
        Ok(())
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        if self.running() {
            let pid = self.child.id() as i32;
            // SAFETY: the shell is the leader of a private session, and hasn't been reaped.
            unsafe {
                libc::killpg(pid, libc::SIGHUP);
            }
            let deadline = Instant::now() + Duration::from_secs(2);
            while self.running() {
                if Instant::now() >= deadline {
                    // SAFETY: the same process group is still owned by this live child.
                    unsafe {
                        libc::killpg(pid, libc::SIGKILL);
                    }
                    let _ = self.child.wait();
                    break;
                }
                thread::sleep(Duration::from_millis(15));
            }
        }
        self.stop.store(true, Ordering::Release);
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

impl Terminals {
    pub fn active(&self) -> bool {
        self.0.lock().unwrap().iter_mut().any(Terminal::running)
    }
    pub fn owns(&self, sid: &str) -> bool {
        self.0.lock().unwrap().iter_mut().any(|t| t.owner == sid && t.running())
    }
    pub fn count(&self) -> usize {
        self.0.lock().unwrap().len()
    }
    pub fn close(&self) {
        self.0.lock().unwrap().clear();
    }
    pub fn movable(&self, cwd: &Path) -> Result<()> {
        if self.0.lock().unwrap().iter_mut().any(|t| t.cwd == cwd && t.running()) {
            return Err(problem(409, "Close terminals in this working folder before moving or removing it."));
        }
        Ok(())
    }
    pub fn list(&self, sid: &str, d: &Value) -> Value {
        let id = s(d, "id");
        let after = s(d, "after").parse().unwrap_or(0);
        let items = self
            .0
            .lock()
            .unwrap()
            .iter_mut()
            .filter(|t| t.owner == sid && (id.is_empty() || id == t.id))
            .map(|t| t.read(after))
            .collect::<Vec<_>>();
        json!({"items":items})
    }

    pub fn action(&self, cwd: &Path, sid: &str, d: &Value) -> Result<Value> {
        let mut terminals = self.0.lock().unwrap();
        let op = s(d, "action");
        if op == "start" {
            if terminals.len() >= 12 {
                return Err(problem(409, "Close a terminal before opening another (maximum 12)."));
            }
            if !d["command"].is_null() && !d["command"].as_str().is_some_and(|s| s.chars().count() <= 4000) {
                return Err(problem(400, "A script is one command line of up to 4000 characters."));
            }
            let mut term = Terminal::start(cwd, sid, s(d, "name"))
                .map_err(|_| Error::new(409, "Could not start the interactive shell."))?;
            let command = s(d, "command");
            if !command.is_empty() {
                term.write(&format!("{}\r", command.trim()))?;
            }
            let result = term.read(0);
            terminals.push(term);
            return Ok(result);
        }
        let index = terminals
            .iter()
            .position(|t| t.id == s(d, "id") && t.owner == sid)
            .ok_or_else(|| problem(404, "No such terminal in this session."))?;
        match op {
            "input" => terminals[index]
                .write(d["text"].as_str().ok_or_else(|| problem(400, "Terminal input must be text."))?)?,
            "resize" => terminals[index].resize(d)?,
            "close" => {
                terminals.remove(index);
            }
            _ => return Err(problem(400, "Unknown terminal operation.")),
        }
        Ok(json!({"ok":true}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn terminal_cursors_count_unicode_scalars_across_reads() {
        let mut buf = Scroll::default();
        buf.push(&[0xf0, 0x9f], false);
        buf.push(&[0xa6, 0x80, b'!', 0xff], false);
        assert_eq!(buf.output.iter().collect::<String>(), "🦀!�");
        buf.push(&vec![b'x'; 1_000_001], false);
        assert_eq!((buf.offset, buf.output.len()), (4, 1_000_000));
    }
}
