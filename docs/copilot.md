# GitHub Copilot

Freehand can use a GitHub Copilot subscription through the official SDK. The Rust binary bundles a small Python
adapter. This optional provider needs Python 3.11 or newer and `microsoft-copilot-sdk==2.0.6`. The adapter runs in an
isolated interpreter. It does not import a Python installation of Freehand.

## Set up the SDK

For example, create a separate environment and point Freehand at it in the shell used to start the program.

```sh
uv venv --python 3.13 "$HOME/.local/share/freehand-copilot"
export FREEHAND_COPILOT_PYTHON="$HOME/.local/share/freehand-copilot/bin/python"
uv pip install --python "$FREEHAND_COPILOT_PYTHON" 'microsoft-copilot-sdk==2.0.6'
freehand login copilot --default
freehand models --provider copilot
```

Without `FREEHAND_COPILOT_PYTHON` the binary uses `python3` from its PATH. A window launched from Finder may
have a different environment. You can launch `freehand app` or `freehand web` from the configured shell.
The first use may download the SDK's native runtime. To fetch it ahead of time, run
`"$FREEHAND_COPILOT_PYTHON" -I -m copilot download-runtime --in-process`.

## Sign-in and storage

The official runtime runs with the system keychain disabled. It keeps a device sign-in in a file under
`$FREEHAND_HOME/copilot-sdk`. Freehand asks for consent before requesting a device code. Interactive sign-in is
available in `/login` and in the browser and desktop settings. For a non-interactive terminal, `--allow-plaintext`
gives that consent explicitly. `--no-browser` leaves opening the verification page to you.

`--default` selects Copilot for new conversations. You can also select it for a single new session using
`--provider copilot`. The default model is `auto`. Pick an explicit ID with `--model`. Your subscription's usage
limits, model access and billing apply. `freehand check --provider copilot` makes live requests.

`copilot-status.json` holds only the last observed login name and an authenticated flag. The SDK checks actual
credentials when used. It can also use supported GitHub credentials from `COPILOT_GITHUB_TOKEN`, `GH_TOKEN`
or `GITHUB_TOKEN`. Do not paste a Copilot credential into an API key field.
`freehand logout copilot` removes the active runtime-managed sign-in. Environment variables, GitHub CLI credentials
and GitHub OAuth grants are separate.

## How a turn works

Each call imports the current editable Chat Completions transcript, including tool results and inline images,
into a fresh SDK session. Freehand supplies its prompt and tool definitions. The SDK returns one model response,
then the adapter aborts and deletes that temporary session. Only Freehand executes tools. The adapter checks
managed settings before and after inference and refuses unresolved or managed configurations. The provider
rejects custom endpoints, gateways, alternate authentication modes, `request_extra` and `max_output_tokens`.

A process can serve consecutive calls in one conversation. It closes after a minute of inactivity and is replaced
when the account changes. Adapter diagnostics are discarded. Stopping a turn interrupts blocked reads and writes.

The SDK APIs for history import and device login are experimental. Before changing the pin, run the Rust provider
tests and the upstream SDK contract tests against a loopback model, including the device-code interface.
