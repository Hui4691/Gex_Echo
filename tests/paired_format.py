"""Bounded reviewer resubmission with local synthetic responses."""
import copy
import json
import subprocess
import sys
import tempfile
from contextlib import ExitStack
from pathlib import Path

from paired_cli import deployment, inspect_request


def exercise(binary, repeat, broken=False):
    with tempfile.TemporaryDirectory() as folder, ExitStack() as stack:
        root = Path(folder)
        _, _, _, env, project, need, agents, _, _ = deployment(root, stack, 4)
        worker, reviewer = agents.values()
        plan, verdict = reviewer.answers[:2]
        missing = {"plan": plan["plan"]}
        if broken:
            missing = json.dumps(missing) + ',"verdict":"PASS"}'
        wrong = copy.deepcopy(verdict)
        wrong["analysis"]["process"] = "原文中没有的流程。"
        if broken:
            wrong = '{"verdict":"PASS","report":"选择"下午"并确认"}'
        reviewer.answers[:2] = [missing, missing if repeat else plan, wrong, verdict]
        snapshots = []

        def inspect(role, index, request):
            payload = inspect_request(role, index // 2, request)
            hint = payload.pop("format_error", None)
            if index % 2:
                assert hint and snapshots[-1] == payload
            else:
                assert hint is None
                snapshots.append(payload)

        reviewer.inspect = inspect

        def run(*args):
            p = subprocess.run([binary, "--project", project, *args], cwd=root,
                               env=env, capture_output=True, text=True, timeout=180)
            for server in agents.values():
                assert not server.errors, server.errors
            assert p.returncode == 0, (args, p.stderr)
            return json.loads(p.stdout) if args[0] != "init" else None

        run("init", "--reviews", "4")
        run("new", need)
        task = run("evolution", "list")["tasks"][0]["task"]
        status = run("run")
        usage = run("evolution", "usage", task)
        assert len(worker.calls) == 1 and len(reviewer.calls) == (2 if repeat else 4), status
        assert usage["billing"]["observed"]["calls"] == 1 + len(reviewer.calls)
        if repeat:
            assert status["state"] == "BLOCKED_RUNTIME" and status["detail"] == ("INVALID_JSON" if broken else "BAD_VERDICT")
            assert "R1" not in usage["phases"]
        else:
            assert status["state"] == "HUMAN" and status["gate"] == 1
            assert [row["action"] for row in usage["calls"]].count("FORMAT_ERROR") == 2
        print("review correction", status["state"], len(reviewer.calls))


if __name__ == "__main__":
    for repeat in (False, True):
        exercise(Path(sys.argv[1]).resolve(), repeat)
        exercise(Path(sys.argv[1]).resolve(), repeat, broken=True)
