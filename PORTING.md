# Porting notes: Python Freehand → Rust

This crate is a port of the Python [Freehand](https://github.com/microsoft/FreeHand). This file records which
Python version it follows, how the files map, what is ported, and what is not.

## The upstream reference

| What | Value |
| --- | --- |
| Python repository | `https://github.com/microsoft/FreeHand`, git remote `upstream` |
| Local branch with the Python code | **`Upstream`** (tracks `upstream/main`) |
| Ported from commit | `67a968330f376e5b3791e2778caf27cd908c5781` (2026-12-11, version 0.1.5) |

The `main` branch holds the Rust port, including the shared web assets, optional desktop shell and
Python adapters for the Copilot SDK and Harbor. Use `Upstream` to read the original and compare changes.

To find the upstream changes that are not ported yet:

1. `git fetch upstream && git branch -f Upstream upstream/main`
2. `git log --oneline 67a9683..Upstream -- src/freehand desktop`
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

`scripts/provider_parity.py` compares service requests and conversions between transcript formats using
synthetic inputs. It covers streaming options, model families, reasoning efforts, tools and images.
With `FREEHAND_PY` set to the upstream checkout and its dependencies installed, run
`"$FREEHAND_PY/.venv/bin/python" scripts/provider_parity.py`. Neither program contacts a service.

`scripts/renderer_cases.py` records the output of the upstream renderer for scripted events. Rust tests
compare command headers, output excerpts, summaries, retries, image views and context edits, including
an interrupted turn and a live session with redirected output.

## File map

| Python (`Upstream` branch) | Rust (`main` branch) |
| --- | --- |
| `src/freehand/runtime/agent.py` | [src/runtime/agent.rs](src/runtime/agent.rs) (loop, retries, notes, transcript edits); [src/runtime/images.rs](src/runtime/images.rs); [src/runtime/pricing.rs](src/runtime/pricing.rs) |
| `src/freehand/runtime/providers.py` | [src/runtime/providers/](src/runtime/providers): `mod.rs` (trait, shared code), `responses.rs`, `chat.rs`, `anthropic.rs`, `convert.rs` (transcript conversion between APIs) |
| `src/freehand/runtime/wsclient.py`, `providers.py` | [WebSocket transport](src/runtime/wsclient.rs), [connection and proxy](src/runtime/wsclient/connect.rs), [loopback tests](tests/steering.rs) |
| `src/freehand/runtime/copilot.py`, `copilot_bridge.py` | [SDK transport](src/runtime/copilot.rs), [embedded adapter](assets/copilot_bridge.py), [desktop sign-in](src/gui/copilot.rs) |
| `src/freehand/runtime/compaction.py` | [src/runtime/compaction.rs](src/runtime/compaction.rs) |
| `src/freehand/runtime/auth.py` | [src/runtime/auth.rs](src/runtime/auth.rs) (ChatGPT sign-in, `auth.json`) |
| `src/freehand/runtime/calltrace.py` | [src/runtime/calltrace.rs](src/runtime/calltrace.rs) |
| `src/freehand/runtime/progress.py` | [src/runtime/progress.rs](src/runtime/progress.rs) |
| `src/freehand/runtime/shellenv.py` | [src/runtime/shellenv.rs](src/runtime/shellenv.rs) |
| `urllib` calls in the runtime | [src/runtime/http.rs](src/runtime/http.rs) (`ureq`, cancellable streams) |
| `json.dumps` | [src/pyjson.rs](src/pyjson.rs) |
| small helpers (atomic writes, locks, time) | [src/util.rs](src/util.rs) |
| `src/freehand/modelmetadata.py`, `model-metadata.json` | [catalog](src/modelmetadata.rs), [bundled data](assets/model-metadata.json), [discovery](src/models.rs), [picker](src/repl/models.rs) |
| `src/freehand/hooks.py`, `usercommands.py` | [lifecycle hooks](src/hooks.rs), [slash commands](src/usercommands.rs) |
| `src/freehand/acp.py`, `acp_mcp.py`, `control.py` | [ACP](src/acp.rs), [frames](src/acp/wire.rs), [content and replay](src/acp/content.rs), [private connections](src/acp/broker.rs), [sessions](src/control.rs), [events](src/control/events.rs) |
| `src/freehand/mcp.py` | [client and results](src/mcp.rs), [stdio and HTTP](src/mcp/transport.rs), [persistent proxy](src/mcp/proxy.rs), [commands](src/mcp/command.rs), [terminal](src/repl/mcp.rs) |
| `src/freehand/suggestions.py`, `session.auto_title` | [isolated model calls](src/background.rs), [shared per-turn cache](src/background/suggestion.rs), [browser delivery](src/web/live/suggestions.rs) and [native suggestions](src/chat/suggestion.rs) |
| `src/freehand/session.py`, `connections.py` | [src/session.rs](src/session.rs) |
| `src/freehand/export.py` (timeline and HTML), `ui.py` (replay and recovery) | [timeline](src/export.rs), [HTML](src/export/html.rs), [styles](assets/export.css), [replay](src/render/replay.rs), [diff](src/render/diff.rs), [recovery](src/repl/recovery.rs), [copy](src/repl/clipboard.rs) |
| `src/freehand/snapshots.py` | [src/snapshots.rs](src/snapshots.rs), [turn checkpoints](src/snapshots/turn.rs), [restore](src/snapshots/restore.rs) |
| `src/freehand/integrations/harbor.py` | [Harbor host plugin](integrations/harbor.py), [Rust trial preparation](src/cli/harbor.rs) |
| `src/freehand/cli.py` | [src/cli.rs](src/cli.rs) |
| `src/freehand/ui.py` (`Renderer`, `JsonEvents`, `run_headless`, the REPL) | [src/render.rs](src/render.rs), [src/repl.rs](src/repl.rs), `run_headless` in [src/cli.rs](src/cli.rs) |
| `src/freehand/tui.py` (the input between two rules, the footer, the `/` command menu, the `?` shortcuts, Ctrl-C twice to quit, the model picker) | [src/tui.rs](src/tui.rs), the alternate screen and input, [the scrollable log](src/tui/log.rs) and [navigation](src/tui/navigation.rs) |
| `src/freehand/brand.py` (the logo's f in braille, the name and the slogan in the welcome) | [src/tui.rs](src/tui.rs) (`banner_rows`), in the dark palette's colours only |
| `src/freehand/tui.py` (questions, editors, history) and sign-in | [src/tui/modal.rs](src/tui/modal.rs), [src/tui/drafts.rs](src/tui/drafts.rs), [src/repl/setup.rs](src/repl/setup.rs) |
| `src/freehand/terminal_theme.py`, `style.py` | [terminal input](src/tui/reader.rs), [appearance notifications](src/tui/appearance.rs), [palettes](src/theme.rs) |
| `src/freehand/inputs.py` | [src/inputs.rs](src/inputs.rs), [attachments](src/inputs/attachments.rs), [project history](src/inputs/history.rs), [shell](src/inputs/shell.rs) and [src/process.rs](src/process.rs) (bounded subprocesses) |
| `src/freehand/prompt.md` | [src/prompt.md](src/prompt.md) (the same text) |
| `desktop/` | [Electron shell](desktop/main.js), [Rust launcher](src/cli/workbench.rs), [build and smoke test](desktop/scripts) |
| `src/freehand/web/`, `server.py`, `daemon.py`, `workbench_state.py`, `control.py` | [bundled page](assets/web), [server](src/web.rs), [routes](src/web/routes.rs), [live sessions](src/web/live.rs), [recovery](src/web/live/recovery.rs), [documents](src/web/files/documents.rs), [isolated HTML](src/web/preview.rs), [background service](src/web/daemon.rs), [SQLite state](src/web/storage.rs) |
| Desktop window and shared project list | [src/gui/](src/gui): `mod.rs` (window, sidebar, dialogs, settings), `view.rs` (conversation, composer, model menu), `md.rs` (Markdown), `theme.rs`, `icons.rs`, [projects](src/projects.rs), [model names and icons](src/modelicons.rs), `jobs.rs` (`login`/`models` in a child process); [src/chat.rs](src/chat.rs) (one conversation on a thread) |
| `src/freehand/modelicons.py`, `model-icons.json`, `web/assets/logo-*.svg`, `welcome-tagline.svg` | `icon_for` in [src/modelicons.rs](src/modelicons.rs); [assets/](assets) (copied) |
| `tests/fakes.py`, `tests/fake_providers.py` | [tests/agent_flow.rs](tests/agent_flow.rs) (fake HTTP server) |

## What is ported

| Area | Status |
| --- | --- |
| The agent loop: one `bash` tool, status line, harness notes, `transcript.json` edits, repair of unanswered calls, cancel | ported |
| Providers: OpenAI Responses, Chat Completions (OpenRouter, DeepSeek, Kimi, Qwen, GLM, …), Anthropic Messages | ported, HTTP + SSE |
| Responses over WebSocket | Interactive OpenAI GPT-6 and later by default. `mid_turn_steering` can opt a session in or out. Accepted messages stay queued until a continuation carries them. Tool calls and images preserve queue order. A refused upgrade or exhausted stream retry budget switches to HTTP for the session. Headless runs use HTTP. |
| Retries, error messages, usage-limit handling, context-full handling, compaction (opt-in, and the last-resort fallback at the edge of the window) | ported |
| Call trace (`$FREEHAND_HOME/trace/<session>/`) and `freehand trace` with `--request` and `--verify` | ported |
| Model capabilities, reasoning effort per service, saved model lists, `models --sync` | ported, with the upstream catalog bundled for offline use |
| ChatGPT sign-in, API keys (`login`, `logout`, `status`), `models`, `skills` | ported |
| Resume replay, /copy and /copy code, /diff, /undo, Esc Esc rewind | ported, including recovery after an explicit overwrite |
| Per-turn file snapshots in a private Git repository, diffs and conflict-aware restore | ported for terminal, native app, web and ACP sessions |
| Sessions: create, list, resume, continue, fork, rename, delete, Markdown export | ported |
| GitHub Copilot | [Setup and sign-in](docs/copilot.md). The optional official Python SDK runs out of process. The Rust loop owns Bash, cancellation, the editable history and call trace. |
| Vertex AI and Vertex AI Claude | [Application Default Credentials](src/runtime/auth/google.rs) uses Google’s Rust SDK for refresh. `login vertex` and `login vertex-claude` save the project and route only. The existing Google sign-in stays outside Freehand. |
| Headless mode `-p` and `--json` (schema 1) | The activity line and final status use the terminal palette on stderr. Auto checks OSC 11 once with terminal input and output. JSON and pipes skip the query. |
| Interactive mode: an input box with a footer (model, context, cost), `?` for shortcuts, a model picker (`/model`, Alt-P) and the commands `/new /resume /fork /rename /status /usage /model /effort /thinking /context /export /skills /login /logout /mouse /help /quit` and `!command`, on the alternate screen with the conversation in a log above the input; the input stays live while the model works (Enter queues a message, ↑ takes it back, Esc or Ctrl-C stops the turn) and the log is left in the terminal on exit. While the model works, the activity line above the input (`ui.Session.activity`: what the model does, the turn's clock, the tokens streamed, a running command with its clock and last lines, the queued messages) and the context bar's slam when the context is edited (`meter.py`, `tui.play_slam`) | ported, simpler than Python |
| ACP v1 (`freehand acp`) | Concurrent editor sessions over stdio, streaming and cancellation, load and replay, embedded context, images, private stdio and HTTP MCP brokers. Only names and the socket location persist. |
| MCP add/list/remove, paginated tools and calls, media results, stdio and Streamable HTTP, opt-in persistent process | ported. The model is told only the server names and how to reach the CLI through Bash. |
| Self-contained HTML session export, Markdown export | /export defaults to HTML, the CLI uses --html or an .html or .htm filename. Inline images are limited to 8 MB each. |
| Terminal palettes, OSC 11 and mode 2031 appearance detection, saved context bar, grouped /help and /skills, Vim input | [theme](src/theme.rs), [appearance](src/tui/appearance.rs), [normal mode](src/tui/vim.rs) |
| Project file and folder completion, dragged or typed image paths, Ctrl-V image paste, long paste placeholders, shared per-folder history, private shell commands (`!!`) | ported |
| Personal lifecycle hooks and Markdown commands, trusted project commands, built-in /init and /review, skill shortcuts | ported |
| Context block of the first message (environment, `AGENTS.md`/`CLAUDE.md`, skills), project trust | ported |
| Container mode (hidden `freehand run`, `$FREEHAND_SESSION`) | ported, including [Harbor benchmarks](docs/harbor.md) with a Rust executable inside the task |
| `freehand web`, `--json`, `--background` | The upstream page is bundled. Loopback HTTP, bearer authentication, scoped asset tickets, workbench state, projects and search, sessions, streamed turns, following work in another process, shell, message queues and steering, images, model and effort, context, checkpoints, undo, rewind, branch and export are available. |
| Linked documents, CSV and text preview, PDF, file actions, isolated HTML and static assets | Model-written pages use a separate loopback origin with sandboxed, folder-scoped grants. Downloads stay attachments. |
| Workbench files, session Trash, workspaces, file export and promotion, service health and local usage | [routes](src/web/workbench.rs), [folders](src/web/workbench/folders.rs). A session keeps its workspace until removed from Trash. Invalid settings can be backed up and reset. |
| Git status, history, staging, branches, worktrees, merge-back, remotes, pull requests, project scripts | [Git](src/web/workbench/git.rs), [header and workflow](src/web/workbench/git/flow.rs), [personal scripts](src/web/workbench/scripts.rs). Worktrees inherit the selected project's trust and appear under it. |
| Browser preferences, sign-in, skills, MCP, connection profiles and per-connection model lists | [settings](src/web/settings.rs), [validation](src/web/workbench/advanced.rs), [connections](src/web/workbench/connections.rs). Saving a profile does not contact the provider. A live check refreshes the picker cache and keeps the saved list. |
| Plan limits | [plan reader](src/web/workbench/limits.rs) asks the local Codex CLI for actual windows, with a one-minute cache. Browser errors omit third-party diagnostic text and raw npm output. |
| Integrated terminals | [POSIX PTYs](src/web/terminals.rs) support input, resizing, interruption and bounded scrollback. Each belongs to one session. Commands and output stay out of the transcript. |
| `stats`, `doctor`, `gc`, `update`, `check` | [usage reports](src/cli/stats.rs), [maintenance](src/cli/maintenance.rs), [live provider diagnostics](src/cli/check.rs). Cleanup skips locked sessions, locked snapshot repositories and linked directory trees. Update uses Homebrew for the cask and prints source or release instructions for other builds. |
| Session names and next-message suggestions | A separate request can name a conversation after its first exchange. `session_titles` set to `off` disables this. Both the browser and the desktop request suggestions only with `next_question` enabled. Tab and Right accept a suggestion into an empty draft. Esc dismisses it. A persisted attempt prevents repeat charges across windows and restarts. Neither operation changes the conversation or its usage. |
| Desktop attachments and local images | [Drafts](src/chat/draft.rs) and [native viewer](src/gui/media.rs). Select files, drop, Shift-drop paths or paste an image. New desktop sessions include the upstream display note. Queued images are saved on delivery and replay follows rewinds. |
| Desktop equations | [Native TeX](src/gui/math.rs) follows the browser's delimiter rules, including tables and multi-line displays. The app renders locally with STIX Two Math. Click an equation to copy its source. Unsupported or unusually large formulas stay readable as TeX. The browser uses upstream MathML, so spacing and command coverage can differ. |
| Desktop search and export | [Search](src/gui/find.rs) with Ctrl or Cmd+K finds sessions, projects, actions and archived conversations. Both UIs search the same active messages and replies, excluding tool output. The session menu restores archives and exports HTML or Markdown. A fork under a reply keeps only the turns through that answer. The session menu forks the entire conversation. |
| Desktop activity | [Activity](src/gui/activity.rs) shows running sessions, failures, sessions that need review and past activity, including other processes. Review times share the browser's SQLite store. Only turns started by this window can be stopped here. |
| Desktop rewind | [Message actions](src/gui/rewind.rs) copy the message or go back to before it. Restore the conversation, files or both. A conversation rewind returns the message and available images to the draft. Conflicts disable the file choice. |
| Desktop details | [Changes and Context](src/gui/details.rs) compare the last message with the current folder or a completed turn with its saved end. Select one file, copy a patch, add review feedback to the draft, wrap long lines or inspect transcript previews. A confirmed [restore](src/chat/recovery.rs) checks the diff, other sessions and the files again. A whole turn uses the merge-aware restore plan. Reverting a single file explicitly restores its earlier contents. |
| Desktop interface | `freehand app`, a native egui window with the same look: sidebar of projects (pin, rename, archive, delete, fork), conversation with Markdown and the model's steps, composer with model and effort menu, settings (theme, thinking, progress updates, optional next questions, titles and sign-in). Settings keys `web_theme`, `show_thinking`, `web_projects` are shared with Python |

## Desktop builds

The native egui app and the optional [desktop workbench](docs/desktop.md) use the same Rust executable.
Use **Open in workbench** on a conversation to access the upstream panels, including Git worktrees, project
scripts, terminals and document previews. `freehand web` provides the panels in a browser. The workbench
packages the upstream Electron shell separately and shares its keyboard shortcuts, notifications, drafts
and recovery behavior. The local build has no Microsoft release feed, automatic updater or installer.
A busy older service keeps its turns and terminals until idle. If shutdown is refused, a second service
will not start.

## Known differences

1. The interactive mode uses crossterm and terminput. It
   follows the shared `mouse` setting for wheel scrolling and drag-to-copy. `/mouse off` restores native selection.
   PgUp, PgDn, End, Ctrl-F and Alt/Ctrl arrows navigate the log.
   The `@` menu suggests project files and folders, respecting Git ignores. A resize lays out the original prints again.
   Commands fold by kind and Ctrl+O shows their output. The footer follows every model response and context edit.
   /status, /usage, /copy and /diff also work while a turn runs. The full-screen /resume picker can rename or
   trash a session, or switch to a different folder. A new session keeps the trust decision and command-line options.
   An interruption saves the streamed part of a reply under the session lock. The desktop window also returns
   undelivered messages to the draft on Stop. After a normal reply, remaining messages start the next turn.
   HTML export renders CommonMark with tables and strikethrough. It escapes literal HTML and omits images
   reached through symbolic links or viewed outside the project.
   Branches keep a local copy of regular command output files so replay survives moving the original to trash.
   /theme auto queries the terminal on entry, resize and explicit refresh. On terminals that support mode
   2031 it also follows appearance changes live, including in pickers. Exit restores the terminal's original mode.
   Vim input supports normal and insert modes, counts, named registers,
   word and line operations and undo. It does not emulate every prompt_toolkit binding.
   The shell wait shows its live output, Ctrl+O expands it and Esc or Ctrl-C stops only the command.
   A command prefixed with !! stays local. A panic in the program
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
6. A bash call that a stop cuts off (or a turn that breaks off) is over: the next turn's activity line says what
   that turn does. Python's `Renderer.interrupted` keeps the call, so its activity line says "Running" through the
   next turn until another command ends. Quitting while a turn's end waits for the context bar's slam cuts the
   slam short and prints its line at once; Python waits for the slam to play out first.
