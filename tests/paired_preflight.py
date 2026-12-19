"""Simulate one self-repair with synthetic clients, using actual Ego replay."""
import json
import subprocess
import sys
import tempfile
from contextlib import ExitStack
from pathlib import Path

from paired_cli import deployment, inspect_request


def exercise(binary, broken_again):
    with tempfile.TemporaryDirectory() as folder, ExitStack() as stack:
        root = Path(folder)
        _, _, _, env, project, need, agents, _, _ = deployment(root, stack, 4)
        worker, reviewer = agents.values()
        files = worker.answers[2]["candidate"]["files"]
        good = files["prototype.html"]
        bad = good.replace("++count===1?", "missingFunction()?")
        assert bad != good
        files["prototype.html"] = bad
        worker.answers.insert(3, {"verdict": "REPAIR", "prototype": bad if broken_again else good})

        def verify_worker(role, index, request):
            payload = inspect_request(role, 2 if index == 3 else index, request)
            if index == 3:
                assert len(reviewer.calls) == 4, "R1 should only start after preflight"
                assert "plan" not in payload and "findings" not in payload
                diag = payload["self_check"]
                assert diag["step"] == "S1:confirm", diag
                assert diag["diagnostics"]["exceptions"] >= 1, diag["diagnostics"]
                assert diag["prototype"] == bad
                assert "screenshot" not in diag
                print("G3 one isolated repair request", diag["step"], flush=True)
            else:
                assert "self_check" not in payload

        def verify_review(role, index, request):
            payload = inspect_request(role, index, request)
            if index == 4:
                assert len(worker.calls) == 4, "broken draft reached R1"
                assert "missingFunction" not in str(payload)
            if index == 5:
                assert payload["candidate"]["files"]["prototype.html"] == good
                assert "时段已占用" in payload["interaction"]["after"]["text"]
                print("G3 fresh R2 replay", payload["interaction"]["trace"], flush=True)

        worker.inspect = verify_worker
        reviewer.inspect = verify_review

        def run(*args):
            p = subprocess.run([binary, "--project", project, *args], cwd=root,
                               env=env, capture_output=True, text=True, timeout=210)
            for server in agents.values():
                assert not server.errors, server.errors
            assert p.returncode == 0, (args, p.stderr)
            return json.loads(p.stdout) if args[0] != "init" else None

        run("init", "--reviews", "4")
        run("new", need)
        status = run("run")
        for gate in (1, 2):
            assert status["state"] == "HUMAN" and status["gate"] == gate
            status = run("reply", status["card"], str(status["rev"]), "通过")
        assert status["gate"] == 3, status
        (task,) = run("evolution", "list")["tasks"]
        report = run("evolution", "usage", task["task"])
        assert len(worker.calls) == 4, status
        if broken_again:
            assert status["state"] == "BLOCKED_RUNTIME" and len(reviewer.calls) == 4, status
            assert status["detail"] == "G3_SELF_CHECK_FAILED", status
            assert "独立验收尚未开始" in status["review_pause"]
            (halted,) = report["billing"]["unsettled"]
            assert halted["client_attempts"] == len(halted["receipts"]) == 2
            print("second error stopped before R1; two W calls recorded")
        else:
            assert status["state"] == "HUMAN" and len(reviewer.calls) == 6, status
            assert report["totals"]["calls"] == 10
            assert [r["action"] for r in report["calls"] if r["phase"] == "W"][-2:] == ["SELF_CHECK", "REPAIR"]
            print("repaired once, reviewed once, both W calls recorded")


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Assertions required")
    for mode in (False, True):
        exercise(Path(sys.argv[1]).resolve(strict=True), mode)
