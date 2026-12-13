//! Track pushes to FreehandR, independently of numbered releases and the user's source checkouts.
use crate::util::{self, FileLock};
use rustix::fs::{renameat_with, RenameFlags, CWD};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::{fs, io};

const UPSTREAM: &str = "https://github.com/Xanawer/FreehandR.git";
const NATIVE: &str = "FreehandR.app";
const WORKBENCH: &str = "Freehand Workbench.app";
const REVISION: &str = "Contents/Resources/FreehandR.revision";

pub(super) fn run(exe: &Path, check: bool, all: bool) -> Option<i32> {
    let home = util::home_dir();
    let native = home.join("Applications").join(NATIVE);
    if !native.join(REVISION).is_file() || native.join("Contents/MacOS/freehand").canonicalize().ok()? != exe {
        return None;
    }
    Some(match update(&home, &native, check, all) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("FreehandR update failed: {e}");
            1
        }
    })
}

// Do not inherit the current project's remote, URL rewrites or build configuration.
fn command(program: &str, dir: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.current_dir(dir).env_remove("CARGO_TARGET_DIR");
    for name in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR", "GIT_OBJECT_DIRECTORY"] {
        cmd.env_remove(name);
    }
    cmd
}

fn git_revision(dir: &Path, args: &[&str]) -> io::Result<String> {
    let out = command("git", dir).args(args).stderr(Stdio::inherit()).output()?;
    if !out.status.success() {
        return Err(io::Error::other("cannot read FreehandR main. Check Git access to Xanawer/FreehandR."));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let rev = text.split_whitespace().next().unwrap_or_default();
    validate(rev)?;
    Ok(rev.to_owned())
}

fn validate(rev: &str) -> io::Result<()> {
    if rev.len() != 40 || !rev.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(io::Error::other("invalid FreehandR Git revision"));
    }
    Ok(())
}

fn update(home: &Path, native: &Path, check: bool, all: bool) -> io::Result<()> {
    let cache = home.join("Library/Caches/FreehandR");
    let _lock = if check {
        None
    } else {
        Some(
            FileLock::try_exclusive(&cache.join("update.lock"))?
                .ok_or_else(|| io::Error::other("another update is in progress"))?,
        )
    };
    let installed = fs::read_to_string(native.join(REVISION))?;
    let installed = installed.trim();
    let base = installed.strip_suffix("-local").unwrap_or(installed);
    validate(base)?;
    let head = git_revision(Path::new("/"), &["ls-remote", "--exit-code", UPSTREAM, "refs/heads/main"])?;
    println!("FreehandR: installed {installed}, main {head}");
    if base == head {
        println!("No new pushes to main.");
        if !all {
            return Ok(());
        }
    } else if check {
        println!("Run `freehandr update` to build and install main.");
        return Ok(());
    }

    let mut components = Vec::new();
    let mut replacements = Vec::new();
    if all {
        let workbench = home.join("Applications").join(WORKBENCH);
        if workbench.exists() {
            let id = Command::new("/usr/bin/plutil")
                .args(["-extract", "CFBundleIdentifier", "raw", "-o", "-"])
                .arg(workbench.join("Contents/Info.plist"))
                .output()?;
            if !id.status.success()
                || String::from_utf8_lossy(&id.stdout).trim() != "io.github.xanawer.freehandr.workbench"
            {
                return Err(io::Error::other("the installed Workbench is not a FreehandR build"));
            }
            components.push("workbench");
            replacements.push((WORKBENCH, workbench));
        }
        let bin = home.join(".local/share/freehandr-t3/bin");
        if bin.join("freehandr-acp").is_file() && bin.join("freehand").is_file() {
            components.push("t3");
            replacements.push(("freehand-t3", bin.join("freehand")));
        }
    }
    if base != head {
        replacements.push((NATIVE, native.to_owned()));
    }
    if replacements.is_empty() {
        return Ok(());
    }
    if replacements.iter().any(|(_, path)| path.is_symlink()) {
        return Err(io::Error::other("refusing to replace a symlinked installation"));
    }

    // A clean clone excludes unpushed edits and stale build scripts. Reuse only Cargo's build cache.
    let stage = tempfile::Builder::new().prefix("update-").tempdir_in(&cache)?;
    let dir = stage.path();
    println!("Fetching Xanawer/FreehandR main…");
    let fetched = command("git", dir)
        .args(["clone", "-q", "--single-branch", "--no-tags", "--branch", "main", UPSTREAM, "."])
        .status()?;
    if !fetched.success() || git_revision(dir, &["rev-parse", "HEAD"])? != head {
        return Err(io::Error::other("could not fetch the checked revision of main; retry the update"));
    }
    if !command("git", dir).args(["merge-base", "--is-ancestor", base, &head]).status()?.success() {
        return Err(io::Error::other("main is behind or diverged from the installed build; not downgrading"));
    }
    if !dir.join("scripts/build-update.sh").is_file() {
        return Err(io::Error::other("main does not yet include the FreehandR updater"));
    }
    fs::create_dir_all(cache.join("target"))?;
    symlink(cache.join("target"), dir.join("target"))?;
    let status = command("./scripts/build-update.sh", dir).args(components).status()?;
    let build = dir.join("build");
    if !status.success() || fs::read_to_string(build.join(NATIVE).join(REVISION))?.trim() != head {
        return Err(io::Error::other("build or verification failed; nothing installed"));
    }
    install(&build, &replacements, stage)?;
    for (_, path) in replacements {
        println!("Updated {}", path.display());
    }
    println!("Restart any open FreehandR apps or provider sessions to use the new build.");
    Ok(())
}

// Exchange whole bundles on the same volume. Keep the old copies until every exchange has succeeded.
fn install(build: &Path, replacements: &[(&str, PathBuf)], stage: tempfile::TempDir) -> io::Result<()> {
    let swap = |(name, dest): &(&str, PathBuf)| renameat_with(CWD, build.join(name), CWD, dest, RenameFlags::EXCHANGE);
    for (i, item) in replacements.iter().enumerate() {
        if let Err(err) = swap(item) {
            let mut restored = true;
            for previous in replacements[..i].iter().rev() {
                restored &= swap(previous).is_ok();
            }
            if !restored {
                let path = stage.keep();
                return Err(io::Error::other(format!("restore failed; saved copies in {}", path.display())));
            }
            return Err(io::Error::other(format!("could not replace {}: {err}", item.1.display())));
        }
    }
    Ok(())
}
