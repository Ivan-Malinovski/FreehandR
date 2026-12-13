# FreehandR in T3 Code

Use **FreehandR** as a local ACP provider with CLIProxy or a Codex Pool.
FreehandR runs the agent loop and shell commands. T3 Code supplies the model picker, conversation view
and editor tools. Shell commands run with your permissions, without a sandbox or confirmation step.

## Live CLIProxy models

Run `freehand --cliproxy models` to check the [local pool](../README.md#local-cliproxy-pool).
In T3 Code, add a local ACP provider with the absolute path of the FreehandR binary as its command
and two arguments: `acp` and `--cliproxy`. There is no need to export the key or refresh a source
Codex provider. For a separate profile, set `FREEHAND_HOME` to its own directory and use the
`config.json` example below. Start a new thread on this connection; existing threads keep their
original provider and should be opened with their original launcher.

Each ACP process reads `/v1/models` at startup. Refresh the provider after the pool changes. The
picker keeps account prefixes and uses Freehand's model metadata for reasoning levels, since the
proxy lists IDs only. Changing API families converts the transcript; prior reasoning cannot carry
across APIs. A model or effort change applies to the session, not the default connection.

## Codex-only picker from a T3 cache

Refresh the source Codex provider in T3 Code first. Its cached catalog lives under
`$T3CODE_HOME/caches/<provider-instance-id>.json`, usually in `~/.t3/caches`. Check the instance ID
in T3 Code's provider settings. The example below uses `codex_codex_pool` and a local CLIProxyAPI pool.

Build the Rust CLI and give the provider its own profile so sessions and settings stay separate from
other Freehand installations. Run these commands from the repository root.

```sh
root="$HOME/.local/share/freehandr-t3"
mkdir -p "$root/bin" "$root/profile"
chmod 700 "$root" "$root/profile"
cargo build --locked --release --no-default-features
install -m 700 target/release/freehand "$root/bin/freehand"
```

For a new profile, put these settings in `~/.local/share/freehandr-t3/profile/config.json`.
They leave title generation to T3 Code and exclude the pool key from shell commands.

```json
{
  "session_titles": "off",
  "shell_environment_policy": { "exclude": ["CLIPROXY_API_KEY"] }
}
```

Save this launcher as `~/.local/share/freehandr-t3/bin/freehandr-acp`. Adjust the pool address,
key file and catalog path to match your installation. Keep the key private and out of command arguments.

```sh
#!/bin/sh
set -eu
umask 077
root="$HOME/.local/share/freehandr-t3"
export FREEHAND_HOME="$root/profile"
CLIPROXY_API_KEY="$(cat "$HOME/.config/cliproxyapi/client-key")"
: "${CLIPROXY_API_KEY:?Codex Pool client key unavailable}"
export CLIPROXY_API_KEY
exec "$root/bin/freehand" --api-base http://127.0.0.1:8317/v1 --api-key-env CLIPROXY_API_KEY \
    acp --t3-codex "$HOME/.t3/caches/codex_codex_pool.json"
```

Run `chmod 700 "$HOME/.local/share/freehandr-t3/bin/freehandr-acp"`. In T3 Code's provider settings,
add a local ACP command named **FreehandR**. Enter the absolute launcher path and leave arguments empty.
Choose **FreehandR** in a new thread, then select a model and reasoning effort.

## Model changes

Each ACP process reads the source provider's cached model IDs, labels, reasoning levels and defaults
at startup. After a catalog change, refresh the source provider and then FreehandR. If the catalog
is missing or invalid, startup fails. Ordinary `freehand acp` sessions do not require a T3 Code catalog.

Changes between prompts apply to the current session and survive reloads. Switching to a model that
doesn't offer the selected effort restores that model's default. The pool controls model access and billing.
