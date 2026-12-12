# Porting notes: Python Freehand → Rust

This crate is a port of the Python [Freehand](https://github.com/microsoft/FreeHand). This file records which
Python version it follows, how the files map, what is ported, and what is not.

## The upstream reference

| What | Value |
| --- | --- |
| Python repository | `https://github.com/microsoft/FreeHand`, git remote `upstream` |
| Local branch with the Python code | **`Upstream`** (tracks `upstream/main`) |
| Ported from commit | `67a968330f376e5b3791e2778caf27cd908c5781` (2026-12-11, version 0.1.5) |

The `main` branch holds only the Rust code. The `Upstream` branch holds only the Python code. Use `Upstream` to
read the original and to see what changed upstream since this port.

To find the upstream changes that are not ported yet:

1. `git fetch upstream && git branch -f Upstream upstream/main`
2. `git log --oneline 67a9683..Upstream -- src/freehand/runtime src/freehand/session.py src/freehand/cli.py src/freehand/ui.py src/freehand/connections.py src/freehand/prompt.md`
3. `git diff 67a9683 Upstream -- src/freehand/runtime`
4. Port the changes, with tests (see [AGENTS.md](AGENTS.md)).
5. Put the new commit in the table above, in the same change.

To read a Python file without a checkout: `git show Upstream:src/freehand/runtime/agent.py`.

## Compatibility

Both programs use the same files. A session that one program writes, the other can list, resume, export and
trace. Both read the same sign-in and settings in `$FREEHAND_HOME` (default `~/.freehand`).

The JSON files are byte-identical to Python's `json.dumps`. [src/pyjson.rs](src/pyjson.rs) does this:

| File | Python call | Rust function |
| --- | --- | --- |
| `transcript.json`, `.state/meta.json`, `messages.json`, `config.json` in `$FREEHAND_HOME` | `json.dumps(v, indent=1, ensure_ascii=False)` | `pyjson::write_json` |
| `session.json`, a session's `config.json`, `auth.json` | `json.dumps(v, indent=1)` | `pyjson::write_json_ascii` |
| `log/journal.jsonl` lines | `json.dumps(v, ensure_ascii=False)` | `pyjson` unicode style |

This matters for three reasons:

1. `meta.json` keeps the SHA-256 of `transcript.json`. The runtime uses it to see that the model edited the file.
2. `$FREEHAND_HOME/trace/<session>/requests.jsonl` keeps a hash of each request. `freehand trace --verify` rebuilds
   each request and compares.
3. A person can switch between the Python and the Rust program on one session.

What was checked by hand against the Python code on the `Upstream` branch (2026-12-07):

| Check | Result |
| --- | --- |
| Python `json.dumps` again on the files of a Rust session | same bytes for `transcript.json`, `meta.json`, `session.json`, `config.json` |
| `transcript_sha` in a Rust `meta.json` | equals the SHA-256 of `transcript.json` |
| Python `session.info`, `all_sessions`, `Agent.start` on a Rust session | title, turn count and items read correctly |
| `freehand sessions export` (Rust) and `session.export_markdown` (Python) | identical Markdown |
| `freehand trace --verify`, Python and Rust, on a Rust session | 2 of 2 requests rebuild exactly as sent |
| `tool_specs("root")` and `DEFAULT_CONFIG` | equal to Python (run `cargo run -q --example dump_specs`, see AGENTS.md) |

`scripts/parity.sh` repeats the list, export and trace checks with both programs on a copy of a whole Freehand
home, and names every session whose output differs.

`scripts/tui_parity.py` does the same for the terminal: it runs both programs in tmux with a fake model server,
types the same keys into both and compares the screens. Its docstring says how to run it.

## File map

| Python (`Upstream` branch) | Rust (`main` branch) |
| --- | --- |
| `src/freehand/runtime/agent.py` | [src/runtime/agent.rs](src/runtime/agent.rs) (loop, retries, notes, transcript edits); [src/runtime/images.rs](src/runtime/images.rs); [src/runtime/pricing.rs](src/runtime/pricing.rs) |
| `src/freehand/runtime/providers.py` | [src/runtime/providers/](src/runtime/providers): `mod.rs` (trait, shared code), `responses.rs`, `chat.rs`, `anthropic.rs`, `convert.rs` (transcript conversion between APIs) |
| `src/freehand/runtime/compaction.py` | [src/runtime/compaction.rs](src/runtime/compaction.rs) |
| `src/freehand/runtime/auth.py` | [src/runtime/auth.rs](src/runtime/auth.rs) (ChatGPT sign-in, `auth.json`) |
| `src/freehand/runtime/calltrace.py` | [src/runtime/calltrace.rs](src/runtime/calltrace.rs) |
| `src/freehand/runtime/progress.py` | [src/runtime/progress.rs](src/runtime/progress.rs) |
| `src/freehand/runtime/shellenv.py` | [src/runtime/shellenv.rs](src/runtime/shellenv.rs) |
| `urllib` calls in the runtime | [src/runtime/http.rs](src/runtime/http.rs) (`ureq`, cancellable streams) |
| `json.dumps` | [src/pyjson.rs](src/pyjson.rs) |
| small helpers (atomic writes, locks, time) | [src/util.rs](src/util.rs) |
| `src/freehand/session.py`, `connections.py` | [src/session.rs](src/session.rs) |
| `src/freehand/cli.py` | [src/cli.rs](src/cli.rs) |
| `src/freehand/ui.py` (`Renderer`, `JsonEvents`, `run_headless`, the REPL) | [src/render.rs](src/render.rs), [src/repl.rs](src/repl.rs), `run_headless` in [src/cli.rs](src/cli.rs) |
| `src/freehand/tui.py` (the input between two rules, the footer, the `/` command menu, the `?` shortcuts, Ctrl-C twice to quit, the model picker) | [src/tui.rs](src/tui.rs), a smaller part of it: the alternate screen with the log above the input and footer |
| `src/freehand/brand.py` (the logo's f in braille, the name and the slogan in the welcome) | [src/tui.rs](src/tui.rs) (`banner_rows`), in the dark palette's colours only |
| `src/freehand/prompt.md` | [src/prompt.md](src/prompt.md) (the same text) |
| `src/freehand/web/app.js`, `app.css` (the look, the sidebar, the conversation, the composer), `server.py` (project list, pin, archive) | [src/gui/](src/gui): `mod.rs` (window, sidebar, dialogs, settings), `view.rs` (conversation, composer, model menu), `md.rs` (Markdown), `theme.rs`, `icons.rs`, `store.rs` (project list), `models.rs` (model names and icons), `jobs.rs` (`login`/`models` in a child process); [src/chat.rs](src/chat.rs) (one conversation on a thread) |
| `src/freehand/modelicons.py`, `model-icons.json`, `web/assets/logo-*.svg`, `welcome-tagline.svg` | `icon_for` in [src/gui/models.rs](src/gui/models.rs); [assets/](assets) (copied) |
| `tests/fakes.py`, `tests/fake_providers.py` | [tests/agent_flow.rs](tests/agent_flow.rs) (fake HTTP server) |

## What is ported

| Area | Status |
| --- | --- |
| The agent loop: one `bash` tool, status line, harness notes, `transcript.json` edits, repair of unanswered calls, cancel | ported |
| Providers: OpenAI Responses, Chat Completions (OpenRouter, DeepSeek, Kimi, Qwen, GLM, …), Anthropic Messages | ported, HTTP + SSE |
| Retries, error messages, usage-limit handling, context-full handling, compaction (opt-in, and the last-resort fallback at the edge of the window) | ported |
| Call trace (`$FREEHAND_HOME/trace/<session>/`) and `freehand trace` with `--request` and `--verify` | ported |
| ChatGPT sign-in, API keys (`login`, `logout`, `status`), `models`, `skills` | ported |
| Sessions: create, list, resume, continue, fork, rename, delete, Markdown export | ported |
| Headless mode `-p`, with `--json` events (schema 1), and on a terminal the activity line on stderr (`ui.Spinner`) | ported |
| Interactive mode: an input box with a footer (model, context, cost), `?` for shortcuts, a model picker (`/model`, Alt-P) and the commands `/new /resume /fork /rename /status /usage /model /effort /thinking /context /export /skills /help /quit` and `!command`, on the alternate screen with the conversation in a log above the input; the input stays live while the model works (Enter queues a message, ↑ takes it back, Esc or Ctrl-C stops the turn) and the log is left in the terminal on exit. While the model works, the activity line above the input (`ui.Session.activity`: what the model does, the turn's clock, the tokens streamed, a running command with its clock and last lines, the queued messages) and the context bar's slam when the context is edited (`meter.py`, `tui.play_slam`) | ported, simpler than Python |
| Context block of the first message (environment, `AGENTS.md`/`CLAUDE.md`, skills), project trust | ported |
| Container mode (hidden `freehand run`, `$FREEHAND_SESSION`) | ported |
| Desktop interface (`freehand web` / the desktop app) | `freehand app`, a native egui window with the same look: sidebar of projects (pin, rename, archive, delete, fork), conversation with Markdown and the model's steps, composer with model and effort menu, settings (theme, thinking, sign-in). Settings keys `web_theme`, `show_thinking`, `web_projects` are shared with Python |

## What is not ported

| Python feature | Python file | Note |
| --- | --- | --- |
| The rest of the full-screen TUI: the `@` file menu, scrolling the log and reflowing it on resize, search, rewind, mouse reporting and copying a mouse selection, a turn's commands folded in the log into one "Running N shell commands…" / "Ran N shell commands" line whose outputs Ctrl+O shows (the port prints each command with the head of its output, as a headless run does), the light theme and the `context_bar` setting | `tui.py`, `inputs.py`, `style.py`, `terminal_theme.py`, `ui.py` | the pane shows the newest lines that fit; the full screen is drawn in the dark palette with the wide bar |
| `@file` completion and image paths in a typed message | `inputs.py` | images still work when the model adds them to its transcript |
| Math (TeX between `$…$` and `$$…$$`) in Markdown | `web/md.js`, `web/app.css` | `freehand app` shows the formula's source as text |
| Browser interface, workbench, terminals, and in `freehand app`: Activity, attachments, the drawer (diffs, context), full-text search, the display note for images | `server.py`, `control.py`, `web/`, `daemon.py`, `workbench*.py`, `terminals.py`, `gitflow.py`, `desktop/` | the window does not show images, so a window session gets no `DISPLAY_NOTE` |
| `freehand web`, `acp`, `mcp`, `stats`, `doctor`, `gc`, `update`, `check` | `cli.py`, `acp*.py`, `mcp.py`, `stats.py` | |
| Snapshots and `/undo` | `snapshots.py` | |
| Lifecycle hooks | `hooks.py` | A headless run must read the workdir from the session's config.json before it attaches them: `Agent::new` keeps `default_config()` until `start()` (upstream 1abb49f) |
| User slash commands (Markdown files) | `usercommands.py` | A headless run must read the workdir from the session's config.json before it attaches them: `Agent::new` keeps `default_config()` until `start()` (upstream 1abb49f) |
| Automatic session titles, next-message suggestions | `ui.py`, `suggestions.py` | the title is the first message; `/rename` sets one |
| Plan limits display | `limits.py` | |
| Model metadata (efforts per model, effort fitting), models.dev catalog sync | `modelmetadata.py`, `session.py` | `--effort` is sent as given |
| HTML export and resume replay from the journal | `export.py`, `html_preview.py` | Markdown export is ported |
| GitHub Copilot provider | `runtime/copilot.py`, `copilot_bridge.py` | |
| Vertex AI (Google sign-in) | `runtime/auth.py` | `"auth": "google"` stops with a message that names the Python Freehand |
| Responses over WebSocket | `runtime/wsclient.py` | HTTP streaming only |
| Harbor benchmark integration | `integrations/harbor.py` | |

## Known differences

1. The interactive mode draws its screen with [crossterm](https://crates.io/crates/crossterm), not prompt_toolkit. It
   leaves mouse reporting off (Python's `mouse` setting turns it on for the wheel and its own selection), so the
   terminal's own selection works until those are ported. While the model works the footer shows the session as it was
   when the turn began (after a context edit, the runtime's estimate of the edited context, as in Python), so its
   context bar does not follow the turn's requests as Python's does, and `/status` and `/usage` go back into the input
   to run after the turn, as the other commands do; Python runs them during the turn. The `/resume` list and question,
   and the trust question that `/new` asks in a folder not yet trusted, take the normal screen for a moment, as before;
   Python shows its `/resume` list on the full screen.
   `!command` runs with the terminal in its normal mode and no "Running" line: Ctrl-C stops it (during a turn, the
   turn too), where Python's Esc stops only the command. Ctrl-Z does nothing meanwhile, as in Python; in the input
   box Python's Ctrl-Z sends Freehand to the shell (`fg` brings it back), which is not ported. A panic in the program
   is reported in the log (and after leaving the screen) with where it happened; Python has no counterpart.
2. A reply that a service sends whole (without text deltas) is printed once at the end of the turn
   (`Renderer::finish_reply`).
3. The Rust program reports its own release in its banner and `--version`, for example `Freehand 0.1.5-r1 (Rust)`
   (see [AGENTS.md](AGENTS.md)). `meta.json` keeps `"version": "0.1.5"`, as in Python.
4. The renderer removes the 8-bit terminal controls (U+0080 to U+009F) too; the Python `ui.clean` removes only the
   7-bit ones.
5. A message stopped before the session takes it (the first of a turn, or queued ones that were to start the next
   step) goes back into the input with a "Not sent" line, and a new session's first-message context goes with the
   next message the session takes. Python (`Session.send`, `return_pending`) loses both in that short window.
   When the model gets a `!command`'s output, the queued messages on screen stay as they are; Python's
   `Session.observe` drops the oldest one, so a message typed at that moment can vanish from sight while still
   waiting to be sent.
6. The theme of a headless run's activity line comes from the `theme` setting, or for `auto` from `COLORFGBG`;
   Python first asks the terminal for its background (OSC 11) when stdin and stdout are terminals. Its other lines
   are faint or in plain ANSI colours (`render::sgr`), where Python uses the theme's colours. Python also leaves a
   blank line before the status line that ends a headless run (`Renderer.gap`), also when stderr is not a
   terminal; this port does not.
7. A bash call that a stop cuts off (or a turn that breaks off) is over: the next turn's activity line says what
   that turn does. Python's `Renderer.interrupted` keeps the call, so its activity line says "Running" through the
   next turn until another command ends. Quitting while a turn's end waits for the context bar's slam cuts the
   slam short and prints its line at once; Python waits for the slam to play out first.
