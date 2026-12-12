// Exercise the real shell, bridge and CLI with a disposable profile and no provider credentials.
"use strict";
const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { spawnSync } = require("node:child_process");

async function smoke() {
  const temp = fs.mkdtempSync(path.join(os.tmpdir(), "freehand-workbench-test-"));
  const home = path.join(temp, "home");
  const address = path.join(home, "web.json");
  fs.mkdirSync(home, { mode: 0o700 });
  const config = { auth: "none", model: "offline", api_base: "http://127.0.0.1:1/v1",
    session_titles: "off", next_question: false };
  const id = "20261212-152000-abc123";
  const session = path.join(home, "sessions", id);
  fs.mkdirSync(session, { recursive: true });
  fs.writeFileSync(path.join(home, "config.json"), JSON.stringify(config) + "\n");
  fs.writeFileSync(path.join(session, "session.json"), JSON.stringify({ id, cwd: temp, interactive: true }) + "\n");
  fs.writeFileSync(path.join(session, "config.json"), JSON.stringify({ ...config, workdir: temp }) + "\n");
  const program = process.argv[2];
  const env = { HOME: temp, TMPDIR: temp, FREEHAND_HOME: home, FREEHAND_WEB_IDLE_S: "6",
    FREEHAND_DESKTOP_SMOKE: "1", PATH: process.env.PATH, LANG: "en_US.UTF-8" };
  for (const key of ["DISPLAY", "WAYLAND_DISPLAY", "XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS"]) {
    if (process.env[key]) env[key] = process.env[key];
  }
  if (!program && process.env.FREEHAND_BIN) env.FREEHAND_BIN = process.env.FREEHAND_BIN;
  try {
    const args = program ? [] : [path.resolve(__dirname, "..")];
    args.push("--freehand-session=" + id);
    const result = spawnSync(program || require("electron"), args,
      { env, cwd: temp, timeout: 60000, killSignal: "SIGKILL", encoding: "utf8" });
    if (result.error) throw result.error;
    const line = result.stdout.split("\n").find((line) => line.startsWith('{"title"'));
    assert.ok(line, "The workbench exited before reporting on the Rust service");
    const report = JSON.parse(line);
    assert.ok(report.page && report.bridge === "function", "Desktop bridge unavailable");
    assert.ok(report.signedIn && report.ready, "The page could not load its authenticated overview");
    assert.ok(report.opened, "The requested conversation did not load");
    assert.equal(result.status, 0, "The workbench exited unsuccessfully");
    assert.ok(fs.existsSync(address), "The service did not write its address to the isolated home");
    console.log("Workbench loaded the Rust service, native bridge and requested conversation");
  } finally {
    const end = Date.now() + 18000;
    while (fs.existsSync(address) && Date.now() < end) {
      await new Promise((resolve) => setTimeout(resolve, 100));
    }
    const stopped = !fs.existsSync(address);
    fs.rmSync(temp, { force: true, recursive: true });
    assert.ok(stopped, "The temporary service did not exit when idle");
  }
}

smoke().catch((error) => { console.error(error.message); process.exitCode = 1; });
