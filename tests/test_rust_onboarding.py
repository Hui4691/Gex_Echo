"""Rust user-facing commands run without Python or an inherited home directory."""
import json
import os
import subprocess
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from gex_echo import config, local, onboarding, catalog
from gex_echo.documents import encode, sha
from test_rust_compat import RUST


class Onboarding(unittest.TestCase):
    def setUp(self):
        self.home = Path(self.enterContext(TemporaryDirectory())).resolve()
        self.enterContext(patch.dict(os.environ, HOME=str(self.home)))
        self.root = self.home / "预约 项目"
        self.project = [{"id": "F1", "type": "constraint", "source": "规则.md", "summary": "不得重复预约"}]
        self.personal = [{"source": "本人确认", "summary": "结论在前"}]

    def cli(self, *args, data=None, root=None, error=None):
        result = subprocess.run(
            [RUST, "--project", root or self.root, *args],
            input=data if isinstance(data, bytes) else encode(data),
            env={"HOME": str(self.home), "PATH": "/nonexistent"},
            cwd=self.home, capture_output=True, timeout=10,
        )
        self.assertEqual(result.returncode, 1 if error else 0, result.stderr)
        self.assertEqual(result.stderr.decode().strip(), error or "")
        if error:
            self.assertFalse(result.stdout)
        return result.stdout.decode().strip()

    def test_compatible_local_project(self):
        for n in (1, 2, 4):
            root = self.home / f"project {n}"
            path = Path(self.cli("init", "--reviews", str(n), "--output", "out", root=root))
            cfg = config.read(path)
            settings = config.settings(cfg, path.parent)
            self.assertEqual((settings.root, settings.output), (root, root / "out"))
            self.assertEqual(cfg["review_count"], n)
            self.assertEqual(settings.channels, {"local": {}})
            self.assertEqual(path.stat().st_mode & 0o777, 0o600)
            self.assertEqual({p.name for p in path.parent.iterdir()}, {".gitignore", "project.json"})
            self.cli("init", root=root, error="ALREADY_INITIALIZED")

    def test_invalid_init_writes_nothing(self):
        self.cli("init", "--output", "../elsewhere", error="BAD_OUTPUT")
        self.cli("init", "--reviews", "3", error="BAD_WORKFLOW")
        self.cli("init", "--reviews", "1", "--workflow", "v1", error="V2_REQUIRED")
        self.assertFalse(self.root.exists())
        self.cli("init", "--workflow", "v1")
        self.cli("memory", "project", data=self.project, error="WRONG_PROJECT")

    def test_rust_confirms_python_draft_and_projects_do_not_mix(self):
        local.initialize(self.root, "sample", "out", workflow="v2")
        plan = onboarding.plan("project", self.root, self.project)
        plan["confirmation"] = sha(encode(plan))
        self.assertEqual(json.loads(self.cli("memory", "project", data=self.project)), plan)
        path = Path(plan["path"])
        self.assertFalse(path.exists())
        other = self.home / "other"
        self.cli("init", root=other)
        self.cli("memory", "project", "--confirm", plan["confirmation"],
                 root=other, data=self.project, error="PREVIEW_CHANGED")
        self.cli("memory", "project", "--confirm", plan["confirmation"], data=self.project)
        self.assertEqual(path.read_bytes(), encode(plan["content"]))
        self.assertIn("F1", catalog.snapshot(self.root, plan["content"]["project"])["entries"])
        self.assertEqual(onboarding.preferences(), [])
        self.cli("memory", "project", data=self.project, error="MEMORY_ALREADY_EXISTS")

    def test_personal_confirmation(self):
        draft = json.loads(self.cli("memory", "personal", data=self.personal))
        self.assertFalse(Path(draft["path"]).exists())
        self.assertFalse(self.root.exists())
        self.cli("memory", "personal", "--confirm", draft["confirmation"],
                 data=[dict(self.personal[0], summary="changed")], error="PREVIEW_CHANGED")
        self.cli("memory", "personal", "--confirm", draft["confirmation"], data=self.personal)
        self.assertEqual(onboarding.preferences(), ["结论在前"])
        self.assertEqual(Path(draft["path"]).stat().st_mode & 0o777, 0o600)

    def test_reject_unsafe_memory(self):
        self.cli("init")
        for source in ("Repo-Wiki", "module.rs", "module.py:42"):
            self.cli("memory", "project", data=[dict(self.project[0], source=source)], error="BAD_SOURCE")
        self.cli("memory", "personal", data=[dict(self.personal[0], summary="Bearer example")],
                 error="UNSAFE_OR_EMPTY_MEMORY")
        self.cli("memory", "personal", data=self.personal * 2, error="DUPLICATE_RESOURCE")
        self.cli("memory", "personal", data=b'[{"source":"a","summary":"x","summary":"y"}]',
                 error="INVALID_JSON")
        self.cli("memory", "personal", data=b"x"*65537, error="MEMORY_TOO_LARGE")
        (self.root / ".gex/knowledge.json").symlink_to(self.home / "outside")
        self.cli("memory", "project", data=self.project, error="UNSAFE_PATH")
        self.assertFalse((self.home / "outside").exists())
