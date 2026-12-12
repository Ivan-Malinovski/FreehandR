//! Prompt Toolkit's append-only history. Keep the legacy Rust file as an older, read-only source.
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;

pub fn history(home: &Path, cwd: &Path) -> Vec<String> {
    let mut other = crate::tui::load_history(&fs::read_to_string(home.join("history.txt")).unwrap_or_default());
    let mut here = vec![];
    let file = fs::read(home.join("history")).unwrap_or_default();
    let mut local = false;
    let mut lines = vec![];
    let input = String::from_utf8_lossy(&file);
    for line in input.lines().chain([""]) {
        if let Some(part) = line.strip_prefix('+') {
            lines.push(part);
        } else {
            if !lines.is_empty() {
                let entries = if local { &mut here } else { &mut other };
                entries.push(lines.join("\n"));
                lines.clear();
            }
            if line.starts_with("# ") {
                local = line.split_once(" · ").is_some_and(|(_, dir)| Path::new(dir.trim()) == cwd);
            }
        }
    }
    other.extend(here);
    other
}

pub fn append_history(home: &Path, cwd: &Path, text: &str) -> io::Result<()> {
    let mut f = OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(home.join("history"))?;
    if !f.metadata()?.is_file() {
        return Err(io::Error::other("history is not a regular file"));
    }
    f.set_permissions(fs::Permissions::from_mode(0o600))?;
    let folder = cwd.to_string_lossy().replace(['\n', '\r'], " ");
    let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.6f");
    let entry = format!("\n# {now} · {folder}\n+{}\n", text.replace('\n', "\n+"));
    f.write_all(entry.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn this_folders_messages_first_from_both_programs() {
        let d = tempfile::tempdir().unwrap();
        let home = d.path();
        let here = Path::new("/a project");
        fs::write(home.join("history.txt"), "#V2\nold\\nline\n").unwrap();
        fs::write(home.join("history"), "\n# 2026-01-01 · /a project\n+one\n+\n+two\n").unwrap();
        append_history(home, here, "new\n").unwrap();
        append_history(home, Path::new("/second"), "elsewhere").unwrap();
        assert_eq!(history(home, here), ["old\nline", "elsewhere", "one\n\ntwo", "new\n"]);
        assert_eq!(fs::metadata(home.join("history")).unwrap().permissions().mode() & 0o777, 0o600);
    }
}
