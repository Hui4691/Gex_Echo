"""Run the packaged Linux candidate without credentials or reachable agents."""

import copy
import json
import subprocess
import sys
import tempfile
from pathlib import Path


def verify(binary, root):
    home = root / "home"
    tools = root / "tools"
    home.mkdir()
    tools.mkdir()
    for name in ("claude", "pi", "codex"):
        path = tools / name
        path.write_text('#!/bin/sh\n: > "$HOME/invoked"\nexit 1\n')
        path.chmod(0o700)
    routes = root / "routes.json"
    env = dict(PATH=str(tools), HOME=str(home), ANTHROPIC_API_KEY="dummy", CLAUDECODE="1")

    def rejected(profile, error):
        if profile is not None:
            routes.write_text(json.dumps(profile))
            routes.chmod(0o600)
            env["GEX_AGENT_ROUTES"] = str(routes)
        result = subprocess.run(
            [binary, "doctor"], cwd=root, env=env, capture_output=True, text=True, timeout=8
        )
        assert result.returncode == 1 and result.stderr.strip() == error
        assert not result.stdout and not list(home.iterdir())

    rejected(None, "PI_ROUTE_REQUIRED")
    base = dict(
        worker=dict(
            binary=str(tools / "codex"), socket=str(root / "w"), model="gpt-5.5", thinking="high"
        ),
        reviewer=dict(
            binary=str(tools / "pi"), socket=str(root / "r"), model="workbuddy/glm-5.3-flash",
            thinking="off", timeout_secs=60, images=True,
        ),
    )
    for role in ("worker", "reviewer"):
        for key, value in (("harness", "claude-code"), ("api_key", "dummy"), ("fallback", "claude")):
            changed = copy.deepcopy(base)
            changed[role][key] = value
            rejected(changed, "ROUTE_CONFIG")
    base["reviewer"]["model"] = "claude-code"
    rejected(base, "PI_MODEL_MISMATCH")
    print("PASS 8 rejected configurations, no profile writes or legacy fallback")


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Assertions required")
    with tempfile.TemporaryDirectory() as folder:
        verify(Path(sys.argv[1]).resolve(strict=True), Path(folder))
