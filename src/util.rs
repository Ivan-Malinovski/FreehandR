//! Small helpers shared by the runtime and the interface: hashes, atomic JSON files, advisory locks, time.

use crate::pyjson;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub type Obj = Map<String, Value>;

/// Text from the model or a command with terminal control sequences removed: written raw, they act on the terminal
/// (clear the screen, move the cursor, set the clipboard) instead of being read. Newlines and tabs stay.
/// Unlike the Python `clean`, it also removes the 8-bit controls (U+0080 to U+009F), which some terminals act on.
pub fn clean(text: &str) -> String {
    use regex::Regex;
    use std::sync::OnceLock;
    static ESCAPES: OnceLock<Regex> = OnceLock::new();
    let re = ESCAPES.get_or_init(|| {
        Regex::new(concat!(
            r"(?:\x1b\[|\x{9b})[0-9;?<>=]*[ -/]*[@-~]",
            r"|(?:\x1b\]|\x{9d})[^\x07\x1b\x{9c}]*(?:\x07|\x1b\\|\x{9c})",
            r"|\x1b[()][A-Z0-9]|[\x00-\x08\x0b-\x1f\x7f-\x{9f}]"
        ))
        .unwrap()
    });
    re.replace_all(text, "").into_owned()
}

pub fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

pub fn sha_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    let mut s = String::with_capacity(64);
    for b in digest {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

/// `round(x, n)` as Python does it for the values written to logs (half to even is close enough for display).
pub fn round(x: f64, n: i32) -> f64 {
    let p = 10f64.powi(n);
    (x * p).round() / p
}

/// A JSON number that Python would write as a float (`3.0`), not an int.
pub fn float(x: f64) -> Value {
    serde_json::Number::from_f64(x).map(Value::Number).unwrap_or(Value::Null)
}

pub fn read_json(path: &Path) -> io::Result<Value> {
    let text = fs::read_to_string(path)?;
    serde_json::from_str(&text).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// `read_json(path, default)`: the default only when the file is missing.
pub fn read_json_or(path: &Path, default: Value) -> io::Result<Value> {
    match read_json(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(default),
        other => other,
    }
}

fn tmp_path(path: &Path, tag: &str) -> PathBuf {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    path.with_file_name(format!(".{name}.{}.{tag}.tmp", std::process::id()))
}

/// Write through a temporary file and rename, so a crash leaves the old file whole. Returns the bytes written.
pub fn write_atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = tmp_path(path, &uuid::Uuid::new_v4().simple().to_string()[..6]);
    {
        let mut f = File::create(&tmp)?;
        f.write_all(data)?;
    }
    fs::rename(&tmp, path)
}

/// `write_json` of the runtime: indent 1, non-ASCII kept, a trailing newline.
pub fn write_json(path: &Path, data: &Value) -> io::Result<Vec<u8>> {
    let raw = (pyjson::to_string(data, pyjson::FILE) + "\n").into_bytes();
    write_atomic(path, &raw)?;
    Ok(raw)
}

/// Python's `json.dumps(data, indent=1) + "\n"` (ASCII escapes), as session.json and auth.json are written.
pub fn write_json_ascii(path: &Path, data: &Value) -> io::Result<()> {
    write_atomic(path, (pyjson::to_string(data, pyjson::FILE_ASCII) + "\n").as_bytes())
}

pub fn append_line(path: &Path, line: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut f = OpenOptions::new().create(true).append(true).open(path)?;
    f.write_all(line.as_bytes())?;
    f.write_all(b"\n")
}

/// An advisory `flock` held until dropped.
pub struct FileLock {
    file: File,
}

impl FileLock {
    fn open(path: &Path) -> io::Result<File> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        OpenOptions::new().create(true).append(true).read(true).open(path)
    }

    /// Shared probes from two readers must not mistake each other for an active writer.
    pub(crate) fn held(path: &Path) -> bool {
        let Ok(file) = File::open(path) else { return false };
        flock(&file, libc::LOCK_SH | libc::LOCK_NB).is_err()
    }

    /// Lock an existing directory for short metadata updates. A late background result must never
    /// recreate a session that the person has moved to Trash.
    pub(crate) fn directory(path: &Path) -> io::Result<FileLock> {
        let file = File::open(path)?;
        flock(&file, libc::LOCK_EX)?;
        Ok(FileLock { file })
    }

    /// Wait for the lock.
    pub fn exclusive(path: &Path) -> io::Result<FileLock> {
        let file = Self::open(path)?;
        flock(&file, libc::LOCK_EX)?;
        Ok(FileLock { file })
    }

    /// The lock now, or None when another process holds it.
    pub fn try_exclusive(path: &Path) -> io::Result<Option<FileLock>> {
        let file = Self::open(path)?;
        match flock(&file, libc::LOCK_EX | libc::LOCK_NB) {
            Ok(()) => Ok(Some(FileLock { file })),
            Err(e) if e.raw_os_error() == Some(libc::EWOULDBLOCK) => Ok(None),
            Err(e) => Err(e),
        }
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        let _ = flock(&self.file, libc::LOCK_UN);
    }
}

fn flock(file: &File, op: libc::c_int) -> io::Result<()> {
    use std::os::unix::io::AsRawFd;
    // SAFETY: flock on a file descriptor this File owns.
    let rc = unsafe { libc::flock(file.as_raw_fd(), op) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

pub fn strftime_local(fmt: &str) -> String {
    chrono::Local::now().format(fmt).to_string()
}

pub fn strftime_utc(fmt: &str) -> String {
    chrono::Utc::now().format(fmt).to_string()
}

/// The text of `$HOME`, or "/" when unset.
pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

/// Count regular files without following links. The workbench caps the walk for very large workspaces.
pub(crate) fn inventory(path: &Path, limit: usize) -> (u64, usize) {
    let mut stack = vec![path.to_owned()];
    let (mut bytes, mut count) = (0u64, 0);
    while let Some(path) = stack.pop() {
        let Ok(meta) = path.symlink_metadata() else { continue };
        if meta.is_dir() {
            stack.extend(std::fs::read_dir(path).into_iter().flatten().flatten().map(|d| d.path()));
        } else if meta.is_file() {
            bytes = bytes.saturating_add(meta.len());
            count += 1;
            if count >= limit {
                break;
            }
        }
    }
    (bytes, count)
}

/// Look up a program on PATH, like `shutil.which`.
pub fn which(name: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let p = dir.join(name);
        if let Ok(meta) = fs::metadata(&p) {
            if meta.is_file() && meta.permissions().mode() & 0o111 != 0 {
                return Some(p);
            }
        }
    }
    None
}

/// Truncate a string to at most `n` characters (not bytes).
pub fn clip(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// Shorthand for building a JSON object from pairs in order.
#[macro_export]
macro_rules! obj {
    ($($k:expr => $v:expr),* $(,)?) => {{
        #[allow(unused_mut)]
        let mut m = serde_json::Map::new();
        $( m.insert(($k).to_string(), serde_json::Value::from($v)); )*
        serde_json::Value::Object(m)
    }};
}

/// `d.get(k)` as a string slice, "" when absent or not a string.
pub fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

/// Python truthiness of a JSON value.
pub fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().map(|f| f != 0.0).unwrap_or(false),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

/// Python's `str.splitlines()`: besides `\n` and `\r\n`, a lone `\r`, `\x0b`, `\x0c`, `\x1c` to `\x1e`, U+0085,
/// U+2028 and U+2029 end a line too. Use it where the Python code calls `splitlines()`, so that both programs see
/// the same lines.
pub fn splitlines(text: &str) -> SplitLines<'_> {
    SplitLines(text)
}

/// The iterator of `splitlines`.
pub struct SplitLines<'a>(&'a str);

impl<'a> Iterator for SplitLines<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<&'a str> {
        if self.0.is_empty() {
            return None;
        }
        let ends =
            |c: char| matches!(c, '\n' | '\r' | '\x0b' | '\x0c' | '\x1c'..='\x1e' | '\u{85}' | '\u{2028}' | '\u{2029}');
        let Some((i, c)) = self.0.char_indices().find(|&(_, c)| ends(c)) else {
            return Some(std::mem::take(&mut self.0));
        };
        let line = &self.0[..i];
        let rest = &self.0[i + c.len_utf8()..];
        self.0 = if c == '\r' { rest.strip_prefix('\n').unwrap_or(rest) } else { rest };
        Some(line)
    }
}

/// The separator used for token and character counts in Freehand's interface.
pub fn commas(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.char_indices() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',')
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splitlines_ends_lines_where_python_does() {
        // Each expected list is what Python 3.12 returned for the same text.
        let cases: [(&str, &[&str]); 13] = [
            ("", &[]),
            ("a", &["a"]),
            ("a\n", &["a"]),
            ("a\n\n", &["a", ""]),
            ("\n", &[""]),
            ("a\r\nb", &["a", "b"]),
            ("a\rb", &["a", "b"]),
            ("a\n\rb", &["a", "", "b"]),
            ("a\r", &["a"]),
            ("\r\n", &[""]),
            ("a\r\r\nb", &["a", "", "b"]),
            ("1\x0b2\x0c3\x1c4\x1d5\x1e6\u{85}7\u{2028}8\u{2029}9", &["1", "2", "3", "4", "5", "6", "7", "8", "9"]),
            ("x\x1fy\x1b z", &["x\x1fy\x1b z"]),
        ];
        for (text, want) in cases {
            assert_eq!(splitlines(text).collect::<Vec<_>>(), want, "{text:?}");
        }
    }

    #[test]
    fn sha_matches_known_digest() {
        assert_eq!(sha_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn write_json_is_python_layout() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("x.json");
        let raw = write_json(&p, &serde_json::json!({"a": "é", "b": [1]})).unwrap();
        assert_eq!(String::from_utf8(raw).unwrap(), "{\n \"a\": \"é\",\n \"b\": [\n  1\n ]\n}\n");
    }

    #[test]
    fn try_lock_reports_a_held_lock() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("l.lock");
        let first = FileLock::try_exclusive(&p).unwrap();
        assert!(first.is_some());
        // flock locks are per open file description: a second open in this process is refused while held.
        assert!(FileLock::try_exclusive(&p).unwrap().is_none());
        drop(first);
        assert!(FileLock::try_exclusive(&p).unwrap().is_some());
    }
}
