"""Check that startup fails before creating an agent profile."""

import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from paired_cli import deployment, require_tools


class Requirements(unittest.TestCase):
    def test_missing_tools(self):
        tools = ("codex", "pi", "ego-browser", "node")
        for missing in [(t,) for t in tools] + [tools]:
            def which(name, missing=missing):
                return None if name in missing else f"/usr/bin/{name}"
            with patch("paired_cli.shutil.which", side_effect=which):
                with self.assertRaises(RuntimeError) as cm:
                    require_tools()
            msg = str(cm.exception)
            for name in missing:
                self.assertIn(name, msg)
            positions = [msg.index(name) for name in missing]
            self.assertEqual(positions, sorted(positions))

    def test_empty_path_is_side_effect_free(self):
        with tempfile.TemporaryDirectory() as tmp, patch.dict("os.environ", PATH=""):
            with self.assertRaisesRegex(RuntimeError, "codex, pi, ego-browser, node"):
                deployment(Path(tmp), None, 4)
            self.assertEqual(list(Path(tmp).iterdir()), [])


if __name__ == "__main__":
    unittest.main()
