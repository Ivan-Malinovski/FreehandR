//! Unix operations shared by the command runner, terminals and protocol transports.
use nix::poll::{poll, PollFd, PollFlags};
use nix::sys::termios::{tcgetattr, tcsetattr, LocalFlags, SetArg, Termios};
use rustix::fs::{fcntl_getfl, fcntl_setfl, OFlags};
use rustix::process::{kill_process_group, Pid, Signal};
use std::io;
use std::os::fd::{AsFd, BorrowedFd};
use std::process::Child;
use std::sync::{atomic::AtomicBool, Arc};

mod session;
pub use session::{new_session, terminal_session};

/// Only for a group we created, before reaping the leader so the ID cannot be reused.
pub fn signal_group(leader: &Child, signal: Signal) {
    let _ = kill_process_group(Pid::from_child(leader), signal);
}

pub fn stop_on_signal(stop: &Arc<AtomicBool>) -> io::Result<()> {
    for signal in [libc::SIGTERM, libc::SIGINT] {
        signal_hook::flag::register(signal, stop.clone())?;
    }
    Ok(())
}

pub fn nonblocking(fd: &impl AsFd) -> io::Result<()> {
    fcntl_setfl(fd, fcntl_getfl(fd)? | OFlags::NONBLOCK)?;
    Ok(())
}

/// Wake periodically so callers can check shutdown flags and deadlines.
pub fn ready(fd: &impl AsFd, events: PollFlags) -> io::Result<bool> {
    match poll(&mut [PollFd::new(fd.as_fd(), events)], 100u16) {
        Ok(n) => Ok(n > 0),
        Err(nix::errno::Errno::EINTR) => Ok(false),
        Err(e) => Err(e.into()),
    }
}

pub struct TerminalSettings<'a> {
    fd: BorrowedFd<'a>,
    original: Option<Termios>,
}

impl<'a> TerminalSettings<'a> {
    pub fn change(fd: BorrowedFd<'a>, edit: impl FnOnce(&mut Termios)) -> io::Result<Self> {
        let original = tcgetattr(fd)?;
        let mut current = original.clone();
        edit(&mut current);
        let guard = Self { fd, original: Some(original) };
        tcsetattr(fd, SetArg::TCSANOW, &current)?;
        Ok(guard)
    }

    fn restore(&mut self) -> io::Result<()> {
        if let Some(original) = &self.original {
            tcsetattr(self.fd, SetArg::TCSANOW, original)?;
            self.original = None;
        }
        Ok(())
    }
}

impl Drop for TerminalSettings<'_> {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

pub fn without_echo<T>(fd: &impl AsFd, read: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    let mut guard = TerminalSettings::change(fd.as_fd(), |t| t.local_flags.remove(LocalFlags::ECHO))?;
    // A terminal may accept only some settings. Check before even displaying the prompt.
    if tcgetattr(fd)?.local_flags.contains(LocalFlags::ECHO) {
        return Err(io::Error::other("Could not disable terminal echo"));
    }
    let result = read();
    guard.restore()?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use nix::sys::termios::{tcgetattr, LocalFlags};
    use std::os::unix::process::CommandExt;
    use std::process::Command;

    #[test]
    fn failed_session_setup_prevents_exec() {
        // A process group leader cannot start a new session.
        let mut cmd = Command::new("/usr/bin/true");
        cmd.process_group(0);
        new_session(&mut cmd);
        assert_eq!(cmd.status().unwrap_err().raw_os_error(), Some(libc::EPERM));
    }

    #[test]
    fn unreadable_terminal_settings_prevent_secret_input() {
        let (pipe, _writer) = io::pipe().unwrap();
        let result: io::Result<()> = without_echo(&pipe, || panic!("must not prompt or read"));
        assert!(result.is_err());
    }

    #[test]
    fn echo_is_off_during_input_and_restored_after_an_error_or_panic() {
        let pair = nix::pty::openpty(None, None).unwrap();
        let echo = || tcgetattr(&pair.slave).unwrap().local_flags.contains(LocalFlags::ECHO);
        assert!(echo());
        let result: io::Result<()> = without_echo(&pair.slave, || {
            assert!(!echo());
            Err(io::ErrorKind::Interrupted.into())
        });
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Interrupted);
        assert!(echo());
        let panic = std::panic::catch_unwind(|| {
            let _: io::Result<()> = without_echo(&pair.slave, || panic!("interrupted prompt"));
        });
        assert!(panic.is_err());
        assert!(echo());
    }
}
