// Package the Rust release and the upstream desktop shell as a local directory build.
"use strict";
const { spawnSync } = require("node:child_process");
const path = require("node:path");
const root = path.resolve(__dirname, "../..");
const shell = path.join(root, "desktop");
const builder = require.resolve("electron-builder/cli.js");
const out = path.join(root, "build", "workbench");

function run(cwd, program, args) {
  const result = spawnSync(program, args, { cwd, stdio: "inherit",
    env: { ...process.env, CSC_IDENTITY_AUTO_DISCOVERY: "false" } });
  if (result.error) throw result.error;
  if (result.status !== 0) process.exit(result.status || 1);
}

// Electron downloads its platform archive on first use. The builder consumes the directory directly.
run(shell, process.execPath, [require.resolve("electron/install.js")]);
run(root, "cargo", ["build", "--release", "--locked", "--target-dir", path.join(root, "target")]);
run(shell, process.execPath, [builder, "--dir", "--publish", "never", "--config.directories.output=" + out,
  "--config.electronDist=" + path.join(shell, "node_modules", "electron", "dist")]);
