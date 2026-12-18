"""One local, offline HTML preview. No configured server or permanent user session."""

import json
import os
import shutil
import subprocess
import tempfile
from pathlib import Path

from ..documents import decode, encode
from ..flow import Blocked, require
from . import scenarios

INVALID = scenarios.INVALID


class Discrepancy(Blocked):
    """Keep the exact screenshot and observations when returning work for correction."""

    def __init__(self, result, files):
        self.result, self.files = result, files
        super().__init__("INTERACTION_FAILED")


def _ego(html, actions, binding, *, driver_path=None):
    """Only the trusted driver is executable by Node. HTML travels as data."""
    binary = shutil.which("ego-browser")
    require(binary is not None, INVALID)
    with tempfile.TemporaryDirectory(prefix="pm-html-") as name:
        tmp = Path(name)
        env = {
            "PATH": os.environ["PATH"],
            "HOME": name,
            "XDG_DATA_HOME": str(tmp / "data"),
            "XDG_STATE_HOME": str(tmp / "state"),
            "XDG_CONFIG_HOME": str(tmp / "config"),
            "EGO_LINUX_HEADLESS": "1",
            "EGO_LINUX_TASK_SPACE_STORAGE": "isolated",
        }

        def command(option, source="", timeout=20):
            subprocess.run(
                [binary, option],
                env=env,
                cwd=name,
                check=True,
                timeout=timeout,
                input=source.encode(),
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )

        command("skill")
        (tmp / "input.json").write_bytes(encode({"html": html, "actions": actions, "binding": binding}))
        driver = (driver_path or Path(__file__).with_name("generic.mjs")).read_text()
        command("nodejs", "const dir=" + json.dumps(name) + "\n" + driver, 100)
        report, screen = tmp / "report", tmp / "screen.png"
        require(
            all(
                p.is_file() and not p.is_symlink() and 0 < p.stat().st_size <= 2**20
                for p in (report, screen)
            ),
            INVALID,
        )
        record = decode(report.read_bytes())
        require(record["binding"] == binding and type(record["space"]) is int, INVALID)
        command(
            "nodejs",
            "const task=await taskSpace("
            + str(record.pop("space"))
            + ")\n"
            + """
const spaces=await listTaskSpaces(), tabs=await task.tabs()
const {targetInfos}=await task.cdp('Target.getTargets')
const others=targetInfos.filter(t=>t.type==='page' && t.targetId!==tabs[0]?.targetId)
if(spaces.length!==1 || tabs.length!==1 || others.some(t=>t.url!=='about:blank'))
  throw Error('unexpected session')
await task.finish({keep:[]})
""",
        )
        # Both XDG roots and HOME point to this invocation's private, temporary directory.
        command("--stop")
        return record, screen.read_bytes()
