use std::io;
use std::os::unix::process::CommandExt;
use std::process::Command;

pub fn new_session(command: &mut Command) {
    session_before_exec(command, false);
}

/// The caller has connected the slave PTY to the child's stdin.
pub fn terminal_session(command: &mut Command) {
    session_before_exec(command, true);
}

#[allow(unsafe_code)]
fn session_before_exec(command: &mut Command, terminal: bool) {
    // SAFETY: between fork and exec, use only setsid and the controlling-terminal ioctl on the
    // child's stdin. Capture only a bool. No locks, allocation or formatting, even on failure.
    unsafe {
        command.pre_exec(move || {
            if libc::setsid() < 0 || (terminal && libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0) {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
}
