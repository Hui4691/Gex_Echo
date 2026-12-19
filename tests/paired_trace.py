"""A complete checklist can still put quotations or scenarios on the wrong check."""
import json
import subprocess
import tempfile
from contextlib import ExitStack
from copy import deepcopy
from pathlib import Path

from paired_cli import deployment, inspect_request
from test_rust_compat import RUST


def two_rules(work, reviews):
    behavior = "冲突时提示改选"
    test = "再次提交时提示改选"
    for i, filename in enumerate(("scope.md", "design.md", "controls.md")):
        candidate = work[i]["candidate"]
        candidate["rules"].append(dict(id="B2", source="row1", behavior=behavior, test=test))
        candidate["files"][filename] += "\n[B2] " + behavior
        reviews[2*i+1]["observations"].append(dict(
            id="T2", actual="冲突后提示改选",
            evidence=[dict(rule="B2", file=filename, quote="[B2] " + behavior)]))
    for gate in range(4):
        item = dict(id="T2", source="row1", step="重复提交查看反馈", expected="提示改选")
        if gate:
            item["covers"] = [f"G{n}/B2" for n in range(1, gate + 1)]
        reviews[2*gate]["plan"].append(item)
    work[1]["candidate"]["files"]["scenarios.md"] += (
        "\n| S2 | B2 | 访客 | 已有人预约 | 再次提交 | 提示改选 | 保留首单 | 改选其他时段 |")
    files = work[2]["candidate"]["files"]
    files["map.md"] = files["map.md"].replace("| S1 |", "| S1,S2 |") + "\nS2: open confirm confirm"
    work[3]["candidate"]["cases"]["S2"] = "再次提交同一时间。"
    reviews[7]["behavior"] += "。" + behavior
    reviews[8]["handoff_checks"]["B2"] = dict(quote=behavior, status="match", reason="有改选提示")
    reviews[8]["observations"].append(dict(
        id="T2", actual="冲突提示改选",
        evidence=[dict(rule="B2", file="prd.md", quote="[B2] " + behavior),
                  dict(rule="B2", file="acceptance.md", quote="[B2] " + test)],
        scenarios=[dict(id="S2", actual="重复申请看见改选提示")]))


def exercise():
    with tempfile.TemporaryDirectory() as tmp, ExitStack() as stack:
        root = Path(tmp)
        home, _, _, env, project, need, servers, config, save = deployment(root, stack, 4)
        save(config)
        (home / "AGENTS.md").write_text("NEVER_SEND_07")
        worker, reviewer = servers["worker"], servers["reviewer"]
        reviews = reviewer.answers
        two_rules(worker.answers, reviews)
        # Retry only R2. G4 repeats the blind read before seeing the plan again.
        sequence = [0, 1, 2, 3, 3, 4, 5, 6, 7, 8, 7, 8]
        reviewer.answers = [deepcopy(reviews[i]) for i in sequence]
        for index, key in [(3, "evidence"), (9, "scenarios")]:
            left, right = reviewer.answers[index]["observations"]
            left[key], right[key] = right[key], left[key]
        for index in (4, 11):
            reviewer.answers[index]["observations"].reverse()

        def inspect(role, index, request):
            original = sequence[index]
            payload = inspect_request(role, original, request)
            if original in (3, 8):
                assert payload["plan"] == reviews[2 if original == 3 else 6]["plan"]

        reviewer.inspect = inspect

        def run(*args):
            result = subprocess.run([RUST, "--project", project, *args], env=env, cwd=root,
                                    capture_output=True, text=True, timeout=180)
            assert not result.returncode, (result.stderr, reviewer.errors, worker.errors)
            if args[0] != "init":
                return json.loads(result.stdout)

        def reply(status, verb):
            return run("reply", status["card"], str(status["rev"]), verb)

        run("init", "--reviews", "4")
        run("new", need + "冲突时提示改选。")
        status = run("run")
        for gate, code, count, retry in [(2, "UNBOUND_PLAN_RULE", 4, 1), (4, "UNBOUND_SCENARIO", 10, 2)]:
            assert status["state"] == "HUMAN" and status["gate"] == gate - 1
            blocked = reply(status, "通过")
            assert blocked["gate"] == gate and blocked["detail"] == code, str(blocked)[:500]
            assert blocked["state"] == "BLOCKED_RUNTIME" and run("status") == blocked
            assert (len(worker.calls), len(reviewer.calls)) == (gate, count)
            fixed = reply(blocked, "重试")
            assert fixed["state"] == "HUMAN" and fixed["gate"] == gate
            assert (len(worker.calls), len(reviewer.calls)) == (gate, count + retry)
            assert not reviewer.errors and not worker.errors
            status = reply(fixed, "通过")
        assert status["state"] == "CLOSED"
        print("PASS G2 citation and G4 scenario swaps blocked, R2-only retries, CLOSED")


if __name__ == "__main__":
    assert __debug__
    exercise()
