//! Desktop handoff never needs the private address: the workbench asks the Rust CLI for it itself.
use freehand::util;
use serde_json::json;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

#[test]
fn the_workbench_receives_the_exact_rust_executable_and_resolved_session() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let id = "20261212-152000-abc123";
    let folder = root.join("sessions").join(id);
    std::fs::create_dir_all(&folder).unwrap();
    util::write_json(&folder.join("session.json"), &json!({"cwd":root})).unwrap();
    let cli = env!("CARGO_BIN_EXE_freehand");
    let script = root.join("Workbench test");
    let args = root.join("args");
    std::fs::write(&script, "#!/bin/sh\nprintf '%s\\n' \"$FREEHAND_BIN\" \"$@\" > \"$ARGS\"\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut command = Command::new(cli);
    command
        .env_clear()
        .env("HOME", root)
        .env("ARGS", &args)
        .env("FREEHAND_HOME", root)
        .env("FREEHAND_WORKBENCH", &script)
        .current_dir(root);
    assert!(command.args(["--resume", "20261212", "app", "--workbench"]).status().unwrap().success());
    let bin = std::path::Path::new(cli).canonicalize().unwrap();
    assert_eq!(std::fs::read_to_string(&args).unwrap(), format!("{}\n--freehand-session={id}\n", bin.display()));
    assert!(!root.join("web.json").exists());
    std::fs::write(&args, "").unwrap();
    let output = command.env("FREEHAND_WORKBENCH", "./Workbench test").output().unwrap();
    assert!(!output.status.success());
    assert!(std::fs::read(&args).unwrap().is_empty());
    let output = command.env("FREEHAND_WORKBENCH", cli).output().unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("FREEHAND_WORKBENCH"));
}
