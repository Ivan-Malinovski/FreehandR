//! Locate the optional desktop workbench relative to this build. A project may contain arbitrary
//! executables, so the current directory and PATH are never searched for an application to launch.
use crate::mcp;
use std::{
    env,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};

const MAC_APP: &str = "Freehand Workbench.app/Contents/MacOS/Freehand Workbench";
const LINUX_APP: &str = "freehand-rust-workbench";

fn unpacked(build: &Path) -> PathBuf {
    let (platform, app) = match (cfg!(target_os = "macos"), cfg!(target_arch = "aarch64")) {
        (true, true) => ("mac-arm64", MAC_APP),
        (true, false) => ("mac", MAC_APP),
        (false, true) => ("linux-arm64-unpacked", LINUX_APP),
        (false, false) => ("linux-unpacked", LINUX_APP),
    };
    build.join("workbench").join(platform).join(app)
}

fn candidates(exe: &Path) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(bin) = exe.parent() {
        if bin.ends_with("Contents/MacOS") {
            if let Some(parent) = bin.ancestors().nth(3) {
                paths.push(parent.join(MAC_APP));
                if parent.ends_with("build") {
                    paths.push(unpacked(parent));
                }
            }
        } else if bin.ends_with("Contents/Resources/freehand") {
            if let Some(contents) = bin.ancestors().nth(2) {
                paths.push(contents.join("MacOS/Freehand Workbench"));
            }
        } else if bin.ends_with("resources/freehand") {
            if let Some(folder) = bin.ancestors().nth(2) {
                paths.push(folder.join(LINUX_APP));
            }
        } else {
            paths.push(bin.join(LINUX_APP));
        }
        if let Some(target) = bin.parent().filter(|p| p.ends_with("target")) {
            if let Some(project) = target.parent() {
                paths.push(unpacked(&project.join("build")));
            }
        }
    }
    paths
}

fn launcher(exe: &Path, override_path: Option<PathBuf>) -> Result<PathBuf, String> {
    if let Some(path) = override_path {
        if !path.is_absolute() || !path.is_file() {
            return Err("FREEHAND_WORKBENCH must point to an absolute executable path.".into());
        }
        if path.canonicalize().is_ok_and(|p| p == exe) {
            return Err("FREEHAND_WORKBENCH must identify the workbench, not the command-line program.".into());
        }
        return Ok(path);
    }
    candidates(exe).into_iter().find(|path| path.is_file()).ok_or_else(|| {
        "The optional workbench was not found. Build it with `cd desktop && npm ci && npm run app` \
         or use `freehand web`."
            .into()
    })
}

pub(crate) fn launch(dir: Option<&Path>) -> Result<Child, String> {
    let exe = env::current_exe().map_err(|e| e.to_string())?;
    let program = launcher(&exe, env::var_os("FREEHAND_WORKBENCH").map(PathBuf::from))?;
    let mut cmd = Command::new(program);
    if let Some(dir) = dir {
        let id = dir.file_name().and_then(|s| s.to_str()).filter(|id| mcp::valid_name(id));
        let id = id.ok_or("This conversation has no valid session ID.")?;
        cmd.arg(format!("--freehand-session={id}"));
    }
    cmd.env("FREEHAND_BIN", exe)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Could not open the workbench: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locate_beside_the_app_or_in_the_build_and_never_search_the_project() {
        let app = Path::new("/Apps/Freehand Rust.app/Contents/MacOS/freehand");
        let workbench = Path::new("/Apps").join(MAC_APP);
        assert_eq!(candidates(app), std::slice::from_ref(&workbench));
        let bundled = Path::new("/Apps/Freehand Workbench.app/Contents/Resources/freehand/freehand");
        assert_eq!(candidates(bundled), [workbench]);
        let built_app = Path::new("/repo/build/Freehand Rust.app/Contents/MacOS/freehand");
        assert!(candidates(built_app).iter().any(|p| p.starts_with("/repo/build/workbench")));
        let linux = Path::new("/opt/Freehand/resources/freehand/freehand");
        assert_eq!(candidates(linux), [Path::new("/opt/Freehand").join(LINUX_APP)]);
        let built = Path::new("/repo/target/release/freehand");
        assert!(candidates(built).iter().any(|p| p.starts_with("/repo/build/workbench")));
        assert!(launcher(built, Some(PathBuf::from("./untrusted"))).is_err());
    }
}
