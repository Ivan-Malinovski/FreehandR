"""Compare service setup and model discovery using disposable homes and loopback HTTP only.

Run with the upstream checkout's virtual environment, including its vertex extra. As in session_handoff.py,
FREEHAND_PY, FREEHAND_PY_BIN and FREEHAND_RS_BIN select the checkout and programs.
"""
from __future__ import annotations

import json
import os
import re
import subprocess
import sys
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
from uuid import uuid4

ROOT = Path(__file__).resolve().parents[1]
UPSTREAM = Path(os.environ.get("FREEHAND_PY") or ROOT.parent / "FreeHand").resolve()
sys.path.insert(0, str(UPSTREAM / "src"))

from freehand.cli import KEY_SERVICES  # noqa: E402
from freehand.runtime import auth  # noqa: E402

PYTHON = Path(os.environ.get("FREEHAND_PY_BIN") or UPSTREAM / ".venv/bin/freehand").absolute()
RUST = Path(os.environ.get("FREEHAND_RS_BIN") or ROOT / "target/release/freehand").absolute()


def invoke(program, home, args, env, *, secret="", stdin=False):
    isolated = dict(PATH="/usr/bin:/bin", FREEHAND_HOME=str(home), HOME=str(home), LANG="en_US.UTF-8",
                    NO_COLOR="1", **env)
    run = subprocess.run([program, *args], env=isolated, cwd=home, input=secret + "\n" if stdin else "",
                         capture_output=True, text=True, timeout=30)
    if secret and (secret in run.stdout or secret in run.stderr):
        raise AssertionError(f"{args[0]} exposed the test value")
    return run.returncode, run.stdout.replace(str(home), "<home>"), run.stderr.replace(str(home), "<home>")


def setup_cases():
    for service in KEY_SERVICES:
        args = ["--resource", "example-east", "--deployment", "test-example"] if service.startswith("azure") else []
        yield service, args, {}
    for service in ("azure", "azure-claude"):
        for resource in ("", "my.unit", "abc", "demo/", "A-team"):
            yield service, ["--resource", resource] if resource else [], {}
    for service in ("bedrock", "bedrock-openai"):
        for region in ("eu-west-1", "ap-southeast-1", "us-gov-west-1", "bad!"):
            yield service, ["--region", region], {}
        yield service, [], {"AWS_REGION": "ca-central-1"}
    for service in ("vertex", "vertex-claude"):
        for project in ("my-project", "...", "EXAMPLE", "my_org", "1demo", ""):
            yield service, ["--project", project] if project else [], {}


def setup(first, second, service, flags, env):
    with tempfile.TemporaryDirectory() as tmp:
        home = Path(tmp).resolve()
        secret = uuid4().hex if service in KEY_SERVICES else ""
        result = invoke(first, home, ["login", service, *flags], env, secret=secret, stdin=bool(secret))
        path, store = home / "config.json", home / "auth.json"
        text = path.read_text() if path.exists() else ""
        if secret and secret in text:
            raise AssertionError(f"{service} saved the test value outside the private store")
        # Only the generated connection IDs may differ. Compare file layout and key order as well.
        for n, profile in enumerate(json.loads(text or "{}").get("connections", {})):
            if re.fullmatch("[a-f0-9]{12}", profile):
                text = text.replace(f'"{profile}"', f'"profile-{n}"')
        if result[0] or not secret:
            assert not store.exists(), service
            return result, text
        name = KEY_SERVICES[service][2]
        assert store.stat().st_mode & 0o777 == 0o600, service
        if auth.Store(home).api_keys() != {name: secret}:
            raise AssertionError(f"{service} did not save the expected test value")
        status = invoke(second, home, ["status"], env, secret=secret)
        assert status[0] == 0 and f"API key {name}: saved" in status[1], service
        removed = invoke(second, home, ["logout", service], env, secret=secret)
        assert removed[0] == 0 and not auth.Store(home).api_keys(), service
        signed_out = invoke(first, home, ["status"], env, secret=secret)
        assert signed_out[0] == 1, service
        return result, text, status, removed, signed_out


def model_cases():
    for provider in ("openai-responses", "openai-chat"):
        yield provider, 200, {"data": [{"id": "example", "name": "Label", "context_length": 1000}, {"id": ""}]}
        yield provider, 200, {"models": [
            {"slug": "example", "display_name": "Example", "visibility": "list"},
            {"slug": "private", "visibility": "hide"},
            {"slug": "empty", "display_name": ""},
        ]}
        yield provider, 200, b"invalid data"
        for code in (401, 403, 404, 405, 408, 429, 500, 503, 504):
            yield provider, code, None
    yield "anthropic", 200, {"data": [{"id": "example", "display_name": "Example", "max_input_tokens": 65000,
                                      "type": "model", "created_at": "2025-01-01T00:00:00Z"}], "has_more": False}
    for code in (401, 403, 404, 408, 429, 503, 504):
        yield "anthropic", code, None


def discovery(provider, code, body):
    requests = []
    if body is None:
        body = {"error": {"message": "private diagnostics"}}
    response = body if isinstance(body, bytes) else json.dumps(body).encode()

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_GET(self):
            requests.append((self.path, "Authorization" in self.headers, "x-api-key" in self.headers))
            self.send_response(code)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(response)))
            self.end_headers()
            self.wfile.write(response)

    def run(program):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp).resolve()
            base = f"http://127.0.0.1:{server.server_port}"
            settings = dict(provider=provider, api_base=base, auth="none", session_titles="off")
            env = {}
            if provider == "anthropic":
                settings.update(auth="api_key", api_key_env="FH_LOOPBACK_ONLY")
                env["FH_LOOPBACK_ONLY"] = uuid4().hex
            cache = home / "models.json"
            data = {"models": {"example": {"reasoning": True, "display_name": "Existing"},
                               "keep": {"context_window": 42}}, "efforts": {"test": {"example": "low high"}}}
            cache.write_text(json.dumps(data))
            (home / "config.json").write_text(json.dumps(settings))
            result = invoke(program, home, ["models"], env, secret=env.get("FH_LOOPBACK_ONLY", ""))
            assert not any("private diagnostics" in stream for stream in result[1:])
            updated = json.loads(cache.read_text())
            if "fetched" in updated:
                assert isinstance(updated["fetched"], (int, float))
                updated["fetched"] = 0
            return result, json.dumps(updated)

    with HTTPServer(("127.0.0.1", 0), Handler) as server:
        thread = threading.Thread(target=server.serve_forever, args=(0.05,), daemon=True)
        thread.start()
        try:
            assert run(PYTHON) == run(RUST), (provider, code)
            assert len(requests) == 2 and requests[0] == requests[1], (provider, code)
        finally:
            server.shutdown()
            thread.join()


def main():
    if not __debug__:
        raise SystemExit("Run the comparisons without Python's -O flag so assertions are enabled.")
    if not auth.google_installed():
        raise SystemExit("Install the upstream vertex extra in the comparison environment.")
    services = list(setup_cases())
    verified = set()
    for case in services:
        result = setup(PYTHON, RUST, *case)
        assert result == setup(RUST, PYTHON, *case), case[:2]
        service = case[0]
        login, *_ = result
        if service in KEY_SERVICES and login[0] == 0:
            verified.add(service)
    assert verified == KEY_SERVICES.keys(), sorted(KEY_SERVICES.keys() - verified)
    print(f"Matched {len(services)} setup cases including sign-in handoff for {len(verified)} key services")
    cases = list(model_cases())
    for case in cases:
        discovery(*case)
    print(f"Matched {len(cases)} model-list cases, including HTTP requests, diagnostics and metadata")


if __name__ == "__main__":
    main()
