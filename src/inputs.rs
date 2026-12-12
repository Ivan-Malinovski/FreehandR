//! Project file completion and the contents behind the input box's paste and image placeholders.

use crate::process::capture;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

const MAX_FILES: usize = 20_000;
const SKIP: &[&str] = &["node_modules", "venv", "__pycache__", "dist", "build", "target"];

pub struct FileIndex {
    root: PathBuf,
    loaded: Option<Instant>,
    paths: Vec<String>,
}

fn generated(path: &str) -> bool {
    path.ends_with(".pyc")
        || path.ends_with(".pyo")
        || path.ends_with(".DS_Store")
        || path
            .split('/')
            .any(|p| matches!(p, "__pycache__" | ".pytest_cache" | ".mypy_cache" | ".ruff_cache" | "node_modules"))
}

impl FileIndex {
    pub fn new(root: &Path) -> Self {
        Self { root: root.to_owned(), loaded: None, paths: Vec::new() }
    }

    pub(crate) fn scan(&self) -> Vec<String> {
        let mut cmd = Command::new("git");
        cmd.current_dir(&self.root).args(["-c", "core.fsmonitor=false", "ls-files", "-z", "-co", "--exclude-standard"]);
        if let Ok(output) = capture(&mut cmd, &[], Duration::from_secs(5), 32 * 1024 * 1024) {
            if output.status.success() {
                return output
                    .stdout
                    .split_inclusive(|&c| c == 0)
                    .filter_map(|part| std::str::from_utf8(part.strip_suffix(&[0])?).ok())
                    .filter(|s| !s.is_empty() && !generated(s))
                    .take(MAX_FILES)
                    .map(String::from)
                    .collect();
            }
        }
        let mut dirs = vec![self.root.clone()];
        let mut files = vec![];
        while let Some(dir) = dirs.pop() {
            let Ok(entries) = dir.read_dir() else { continue };
            for entry in entries.flatten() {
                let Ok(kind) = entry.file_type() else { continue };
                let path = entry.path();
                if kind.is_dir() {
                    let name = entry.file_name();
                    let name = name.to_string_lossy();
                    if !name.starts_with('.') && !SKIP.contains(&name.as_ref()) {
                        dirs.push(path);
                    }
                } else if let Ok(rel) = path.strip_prefix(&self.root) {
                    let name = rel.to_string_lossy();
                    if !generated(&name) {
                        files.push(name.into_owned());
                        if files.len() >= MAX_FILES {
                            return files;
                        }
                    }
                }
            }
        }
        files
    }

    /// File and directory paths ranked by path prefix, basename prefix, basename, path and finally subsequence.
    pub fn matches(&mut self, query: &str) -> Vec<(String, String)> {
        if self.loaded.is_none_or(|t| t.elapsed() > Duration::from_secs(15)) {
            self.paths = self.scan();
            let dirs: BTreeSet<_> =
                self.paths.iter().flat_map(|p| p.match_indices('/').map(|(i, _)| p[..=i].to_owned())).collect();
            self.paths.extend(dirs);
            self.loaded = Some(Instant::now());
        }
        let q = query.to_lowercase();
        let mut scored: Vec<_> = self
            .paths
            .iter()
            .filter_map(|path| {
                let p = path.trim_end_matches('/').to_lowercase();
                let base = p.rsplit('/').next().unwrap_or_default();
                let rank = if p.starts_with(&q) {
                    0
                } else if base.starts_with(&q) {
                    1
                } else if base.contains(&q) {
                    2
                } else if p.contains(&q) {
                    3
                } else {
                    let mut chars = p.chars();
                    if !q.chars().all(|ch| chars.any(|c| c == ch)) {
                        return None;
                    }
                    4
                };
                Some((rank, path.chars().count(), path))
            })
            .collect();
        scored.sort_unstable();
        scored
            .into_iter()
            .take(30)
            .map(|(_, _, p)| {
                let about = if p.ends_with('/') { "folder" } else { "" };
                (p.clone(), about.into())
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn git_completion_respects_ignores_and_ranks_the_basename_before_a_substring() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        assert!(Command::new("git").args(["init", "-q"]).arg(root).status().unwrap().success());
        fs::write(root.join(".gitignore"), "out/\n").unwrap();
        for sub in ["out", "src", "src/nested"] {
            fs::create_dir(root.join(sub)).unwrap();
        }
        for file in ["src/main.rs", "src/domain.rs", "out/main.bin", "src/nested/世界.txt", "src/skip.pyc"] {
            fs::write(root.join(file), "").unwrap();
        }
        let mut idx = FileIndex::new(root);
        let names = |v: Vec<(String, String)>| v.into_iter().map(|p| p.0).collect::<Vec<_>>();
        assert_eq!(names(idx.matches("main")), ["src/main.rs", "src/domain.rs"]);
        assert_eq!(names(idx.matches("srcmn"))[0], "src/main.rs");
        assert_eq!(names(idx.matches("世")), ["src/nested/世界.txt"]);
        assert!(idx.matches("skip").is_empty());
        assert_eq!(idx.matches("nested")[0], ("src/nested/".into(), "folder".into()));
    }

    #[test]
    fn a_plain_directory_skips_dependencies_hidden_subtrees_and_symlink_loops() {
        let d = tempfile::tempdir().unwrap();
        for sub in ["node_modules", "target", ".config"] {
            let path = d.path().join(sub);
            fs::create_dir(&path).unwrap();
            fs::write(path.join("hidden"), "").unwrap();
        }
        fs::write(d.path().join("visible"), "").unwrap();
        std::os::unix::fs::symlink(d.path(), d.path().join("loop")).unwrap();
        let mut idx = FileIndex::new(d.path());
        assert!(idx.matches("hidden").is_empty());
        assert_eq!(idx.matches("vis").len(), 1);
    }
}

pub(crate) mod attachments;
mod history;
mod shell;
pub use attachments::{find_images, image_limit, size_text, span, store_image, Drafts, Message};
pub use history::{append_history, history};
pub use shell::Shell;

impl FileIndex {
    pub fn root(&self) -> &Path {
        &self.root
    }
}
