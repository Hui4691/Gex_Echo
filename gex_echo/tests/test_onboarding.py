import os
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from gex_echo import catalog, local, onboarding as memory
from gex_echo.documents import encode, sha
from gex_echo.flow import Blocked


class Onboarding(unittest.TestCase):
    def setUp(self):
        self.home = Path(self.enterContext(TemporaryDirectory())).resolve()
        self.enterContext(patch.dict(os.environ, {"HOME": str(self.home)}))
        self.a = self.home / "a"
        self.b = self.home / "b"
        self.personal = [{"source": "test", "summary": "use short paragraphs"}]
        self.data = [
            {"id": "one", "source": "test", "type": "constraint", "summary": "requires review"}
        ]
        for root in (self.a, self.b):
            root.mkdir()
            local.initialize(root, "sample", "out", workflow="v2")

    def test_project_isolation(self):
        a = memory.plan("project", self.a, self.data)
        b = memory.plan("project", self.b, self.data)
        self.assertFalse(Path(a["path"]).exists())
        with self.assertRaisesRegex(Blocked, "PREVIEW_CHANGED"):
            memory.create(b, sha(encode(a)))
        memory.create(a, sha(encode(a)))
        for root, plan, expect in ((self.a, a, True), (self.b, b, False)):
            index = catalog.snapshot(root, plan["content"]["project"])
            self.assertEqual("one" in index["entries"], expect)
        with self.assertRaisesRegex(Blocked, "MEMORY_ALREADY_EXISTS"):
            memory.plan("project", self.a, self.data)
        self.assertEqual(memory.preferences(), [])

    def test_personal_identity_and_confirmation(self):
        item = memory.plan("personal", self.a, self.personal)
        self.assertEqual(memory.preferences(), [])
        confirmed = sha(encode(item))
        item["content"]["preferences"][0]["summary"] = "changed"
        with self.assertRaisesRegex(Blocked, "PREVIEW_CHANGED"):
            memory.create(item, confirmed)
        memory.create(item, sha(encode(item)))
        self.assertEqual(memory.preferences(), ["changed"])
        self.assertEqual(Path(item["path"]).stat().st_mode & 0o777, 0o600)
        with self.assertRaises(FileExistsError):
            memory.create(item, sha(encode(item)))
        self.assertFalse((self.a / ".gex/knowledge.json").exists())

    def test_reject_unsafe_content_and_links(self):
        for rows in ([], [{"source": "test", "summary": "Bearer example"}], self.data):
            with self.assertRaises(Blocked):
                memory.plan("personal", self.a, rows)
        (self.a / ".gex/knowledge.json").symlink_to(self.home / "other")
        with self.assertRaises(Blocked):
            memory.plan("project", self.a, self.data)
