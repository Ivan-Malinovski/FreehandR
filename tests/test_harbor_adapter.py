"""Optional host contract tests. Use Python 3.12+ with harbor and a local Freehand binary."""

import asyncio
import json
import os
import shutil
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace

try:
    from harbor.models.agent.context import AgentContext
except ImportError as exc:
    raise unittest.SkipTest("optional Harbor host tests require the harbor package") from exc

from integrations.harbor import FreehandAgent


class LocalTask:
    """Run the staging protocol in a new, private directory. Intercept execution before any model request."""

    def __init__(self, home):
        self.home = home
        self.running = asyncio.Event()
        self.interrupted = False
        self.usage = {"input_tokens": 5, "cached_tokens": 2, "output_tokens": 3, "cost_usd": 0.02, "t0": 123}

    async def exec(self, command, cwd=None, env=None):
        if command.startswith("exec ./src/freehand run "):
            self.running.set()
            assert env["FREEHAND_SESSION"] == cwd
            assert env["TRIAL"] == "offline"
            state = Path(cwd, ".state", "meta.json")
            state.write_text(json.dumps(self.usage), encoding="utf-8")
            if self.interrupted:
                await asyncio.Future()
            return SimpleNamespace(return_code=0)
        process = await asyncio.create_subprocess_exec(
            "bash", "-c", command, cwd=cwd or self.home,
            env={"HOME": str(self.home), "PATH": os.environ["PATH"], **(env or {})},
            stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.PIPE,
        )
        stdout, _ = await process.communicate()
        return SimpleNamespace(return_code=process.returncode, stdout=stdout.decode())

    async def upload_file(self, path, destination):
        shutil.copy(path, destination)

    async def download_dir(self, src, dst):
        shutil.copytree(src, dst)


class StandaloneAdapter(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name)
        self.task = LocalTask(self.home)
        binary = Path(os.environ.get("FREEHAND_TEST_BIN", "target/debug/freehand")).resolve()
        self.agent = FreehandAgent(
            self.home / "logs", "openai/offline", session_root=self.home / "a '$(touch unwanted)' trial",
            binary=binary, reasoning_effort="low", extra_env={"TRIAL": "offline"},
        )
        self.context = AgentContext()

    async def test_collection_survives_interruption_and_uses_a_literal_root(self):
        await self.agent.setup(self.task)
        self.task.interrupted = True
        job = asyncio.create_task(self.agent.run("Hello", self.task, self.context))
        await asyncio.wait_for(self.task.running.wait(), 10)
        job.cancel()
        with self.assertRaises(asyncio.CancelledError):
            await job
        self.assertFalse((self.home / "unwanted").exists())
        self.assertEqual(self.context.n_input_tokens, 5)
        self.assertEqual(self.context.n_cache_tokens, 2)
        self.assertEqual(self.context.n_output_tokens, 3)
        self.assertEqual(self.context.cost_usd, 0.02)
        self.assertNotIn("t0", self.context.metadata)
        trial = self.home / "logs/harness"
        self.assertFalse((trial / ".state/trial.json").exists())
        config = json.loads((trial / "config.json").read_text())
        self.assertEqual(config["model"], "offline")
        self.assertEqual(config["reasoning_effort"], "low")

    async def test_existing_root_and_unreadable_usage_do_not_lose_artifacts(self):
        previous = Path(self.agent.root)
        previous.mkdir()
        (previous / "config.json").write_text("old")
        await self.agent.setup(self.task)
        self.assertEqual(self.agent.root, str(self.home / ".freehand/session"))
        self.task.usage = None
        await self.agent.run("task", self.task, self.context)
        self.assertEqual((previous / "config.json").read_text(), "old")
        self.assertTrue((self.home / "logs/harness/task.md").read_text().endswith("task\n"))
