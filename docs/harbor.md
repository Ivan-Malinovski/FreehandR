# Run a Harbor benchmark with Rust Freehand

Harbor loads [a small Python host plugin](../integrations/harbor.py). It uploads an executable built for
the task's operating system and architecture. The plugin runs the Rust agent inside the task as the
image's user. The container needs Bash and standard Unix file utilities. Python and Cargo are only
needed on the host or in the build environment.

## Build the task executable

From the repository root, on a Linux host compatible with the task image, run the following.

```sh
cargo build --locked --release --no-default-features
export FREEHAND_HARBOR_BIN="$PWD/target/release/freehand"
```

A macOS binary cannot run in a Linux container. For a portable Linux build on a Mac, use Docker.
The example builds for the Docker engine's architecture with musl. Add `--platform linux/amd64`
to `docker run` for x86-64 task images on an ARM host.

```sh
mkdir -p target/harbor
docker run --rm -v "$PWD:/source:ro" -v "$PWD/target/harbor:/out" -w /source \
  -e CARGO_TARGET_DIR=/tmp/build rust:1.100-alpine \
  sh -ec 'cargo build --locked --release --no-default-features && cp /tmp/build/release/freehand /out/'
export FREEHAND_HARBOR_BIN="$PWD/target/harbor/freehand"
```

## Run on the benchmark host

Install `harbor` in a Python 3.12 or newer environment. This adapter was tested with Harbor 0.28.0.
Run from the repository root so the plugin is importable. Replace the task path, model and proxy URL.

```sh
python -m pip install harbor
PYTHONPATH="$PWD" harbor run -p tasks/my-task -a integrations.harbor:FreehandAgent \
  -m openai/gpt-6-astra --ak reasoning_effort=high --ak api_base=http://proxy:8000/v1
```

The URL must be reachable from the task and include the API version. A tagged path such as
`http://proxy:8000/t/trial/v1` is preserved. For a provider that requires credentials, supply its key
through the task environment. Avoid putting secrets in agent arguments, which Harbor records.

Benchmark defaults follow upstream. Each request gets a single JSON response, no prompt cache key,
and API key authentication. Flat prices per million tokens are $10 for input, $1 for cached input
and $50 for output. Use `--ak` for runtime overrides. The optional `binary` argument selects a
host file in place of `FREEHAND_HARBOR_BIN`. `session_root` sets the preferred task directory.
If the default `/freehand` is unavailable, the adapter tries the user's home and temporary directories.

Harbor gets token counts and cost once a minute and at the end. The host tries to collect the trial
in `agent/harness` even on cancellation. Use `log/result.md`, `log/stderr.log`, `log/journal.jsonl`
and `.state/meta.json` there to diagnose an incomplete run.

## Offline tests

```sh
cargo test --test harbor
python -m unittest tests/test_harbor_adapter.py
```

The Rust test sends a benchmark request to a loopback fake. The optional host tests exercise
upload, user-controlled paths, cancellation and log collection with the debug executable.
