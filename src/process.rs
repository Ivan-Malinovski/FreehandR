//! Short-lived helpers (Git, clipboard tools, hooks). Drain both pipes while the child is running and bound the
//! wait even if a descendant inherits a pipe. Never hand the interactive terminal to one of these commands.

use std::io::{self, Read, Write};
use std::os::unix::process::CommandExt;
use std::process::{Command, Output, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub fn capture(cmd: &mut Command, input: &[u8], timeout: Duration, limit: usize) -> io::Result<Output> {
    let mut child = cmd
        .process_group(0)
        .stdin(if input.is_empty() { Stdio::null() } else { Stdio::piped() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    fn reader(mut stream: impl Read + Send + 'static, limit: usize) -> mpsc::Receiver<io::Result<Vec<u8>>> {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let read = stream.by_ref().take(limit as u64).read_to_end(&mut buf);
            // Continue draining instead of blocking the process once we have all the output we will use.
            if buf.len() == limit {
                let _ = io::copy(&mut stream, &mut io::sink());
            }
            let _ = tx.send(read.map(|_| buf));
        });
        rx
    }
    let stdout = reader(child.stdout.take().unwrap(), limit);
    let stderr = reader(child.stderr.take().unwrap(), limit.min(1024 * 1024));
    if let Some(mut pipe) = child.stdin.take() {
        let bytes = input.to_vec();
        std::thread::spawn(move || {
            let _ = pipe.write_all(&bytes);
        });
    }
    let end = Instant::now() + timeout;
    let timed_out = || io::Error::new(io::ErrorKind::TimedOut, "command timed out");
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= end {
            // SAFETY: the child is a new process group leader and has not been reaped.
            unsafe {
                libc::killpg(child.id() as _, libc::SIGKILL);
            }
            let _ = child.wait();
            return Err(timed_out());
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let read = |rx: mpsc::Receiver<io::Result<Vec<u8>>>| {
        rx.recv_timeout(end.saturating_duration_since(Instant::now())).map_err(|_| timed_out())?
    };
    Ok(Output { status, stdout: read(stdout)?, stderr: read(stderr)? })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pipes_are_bounded_and_a_stalled_helper_exits() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "cat; echo error >&2"]);
        let out = capture(&mut cmd, &[b'x'; 100_000], Duration::from_secs(3), 7).unwrap();
        assert!(out.status.success());
        assert_eq!(out.stdout, b"xxxxxxx");
        assert_eq!(out.stderr, b"error\n");
        let err = capture(Command::new("sleep").arg("30"), b"", Duration::from_millis(100), 10).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
    }
}
