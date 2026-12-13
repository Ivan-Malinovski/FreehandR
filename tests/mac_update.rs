//! Exercise the installed command using a disposable app, private home, and local Git remote only.
#![cfg(target_os = "macos")]
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output};

struct Install {
    _tmp: tempfile::TempDir,
    home: PathBuf,
    repo: PathBuf,
    exe: PathBuf,
    revision: PathBuf,
}

impl Install {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap();
        let repo = home.join("origin");
        let contents = home.join("Applications/FreehandR.app/Contents");
        let exe = contents.join("MacOS/freehand");
        let revision = contents.join("Resources/FreehandR.revision");
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fs::create_dir_all(revision.parent().unwrap()).unwrap();
        fs::copy(env!("CARGO_BIN_EXE_freehand"), &exe).unwrap();
        fs::create_dir_all(repo.join("scripts")).unwrap();
        let install = Self { _tmp: tmp, home, repo, exe, revision };
        install.git(&["init", "-q", "-b", "main"]);
        install.git(&[
            "config",
            "--global",
            &format!("url.file://{}.insteadOf", install.repo.display()),
            "https://github.com/Xanawer/FreehandR.git",
        ]);
        let base = install.commit("exit 1");
        fs::write(&install.revision, format!("{base}-local\n")).unwrap();
        install
    }
    fn command(&self, program: &std::path::Path, args: &[&str]) -> Output {
        Command::new(program)
            .env_clear()
            .env("HOME", &self.home)
            .env("PATH", "/usr/bin:/bin")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_ALLOW_PROTOCOL", "file")
            .current_dir(&self.repo)
            .args(args)
            .output()
            .unwrap()
    }
    fn git(&self, args: &[&str]) -> String {
        let out = self.command("git".as_ref(), args);
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }
    fn commit(&self, script: &str) -> String {
        let path = self.repo.join("scripts/build-update.sh");
        fs::write(&path, format!("#!/bin/bash\nset -eu\n{script}\n")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        self.git(&["add", "scripts"]);
        self.git(&["-c", "user.name=test", "-c", "user.email=test@example.org", "commit", "-qm", "fix"]);
        self.git(&["rev-parse", "HEAD"])
    }
    fn run(&self, args: &[&str], success: bool) -> String {
        let out = self.command(&self.exe, args);
        assert_eq!(out.status.success(), success, "{out:?}");
        format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
    }
}

const BUILD: &str = r#"
mkdir build
cp -R "$HOME/Applications/FreehandR.app" build/
git rev-parse HEAD > build/FreehandR.app/Contents/Resources/FreehandR.revision
echo built >> "$HOME/log"
"#;

#[test]
fn checks_pushes_without_building_then_installs_once_and_rejects_downgrades() {
    let app = Install::new();
    let base = app.git(&["rev-parse", "HEAD"]);
    assert!(app.run(&["update"], true).contains("No new pushes"));
    let head = app.commit(BUILD);
    let local = app.repo.join("scripts/build-update.sh");
    fs::write(&local, "uncommitted edits").unwrap();
    assert!(app.run(&["update", "--check"], true).contains(&head));
    assert!(!app.home.join("log").exists());
    app.run(&["update"], true);
    assert_eq!(fs::read_to_string(local).unwrap(), "uncommitted edits");
    assert!(app.run(&["update"], true).contains("No new pushes"));
    assert_eq!(fs::read_to_string(app.home.join("log")).unwrap(), "built\n");
    app.git(&["update-ref", "refs/heads/main", &base]);
    assert!(app.run(&["update"], false).contains("not downgrading"));
    assert_eq!(fs::read_to_string(app.revision).unwrap().trim(), head);
}

#[test]
fn all_stages_companions_before_install_and_restores_them_on_failure() {
    let app = Install::new();
    let original = fs::read_to_string(&app.revision).unwrap();
    let bin = app.home.join(".local/share/freehandr-t3/bin");
    fs::create_dir_all(&bin).unwrap();
    fs::write(bin.join("freehandr-acp"), "launcher").unwrap();
    fs::write(bin.join("freehand"), "old").unwrap();
    let wb = app.home.join("Applications/Freehand Workbench.app/Contents");
    fs::create_dir_all(&wb).unwrap();
    fs::write(
        wb.join("Info.plist"),
        "<plist><dict><key>CFBundleIdentifier</key>\
         <string>io.github.xanawer.freehandr.workbench</string></dict></plist>",
    )
    .unwrap();
    let build = format!(
        r#"{BUILD}
[[ "$*" == 'workbench t3' ]]
cp -R "$HOME/Applications/Freehand Workbench.app" build/
touch 'build/Freehand Workbench.app/Contents/new'"#
    );
    app.commit(&format!("{build}\nexit 1"));
    assert!(app.run(&["update", "--all"], false).contains("nothing installed"));
    app.commit(&build); // Missing T3 artifact: the previous exchange must roll back.
    assert!(app.run(&["update", "--all"], false).contains("could not replace"));
    assert!(!wb.join("new").exists());
    assert_eq!(fs::read_to_string(&app.revision).unwrap(), original);
    assert_eq!(fs::read_to_string(bin.join("freehand")).unwrap(), "old");
    let head = app.commit(&format!("{build}\necho new > build/freehand-t3"));
    app.run(&["update", "--all"], true);
    assert!(wb.join("new").is_file());
    assert_eq!(fs::read_to_string(&app.revision).unwrap().trim(), head);
    assert_eq!(fs::read_to_string(bin.join("freehand")).unwrap(), "new\n");
    assert_eq!(fs::read_to_string(bin.join("freehandr-acp")).unwrap(), "launcher");
}
