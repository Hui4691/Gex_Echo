"""Record the frozen booking counterexamples with synthetic clients only.
Run from repository root: python3 tests/g1_baseline.py /path/to/gex-rs
"""

import hashlib
import json
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

fixture = Path("crates/gex-cli/tests/fixtures")
binary = Path(sys.argv[1]).resolve()
baseline = (fixture / "booking.json").read_text()
pairs = [
    ("已有共享日历", "已有全集团强制启用的量子日历", "可试验量子日历方案，需先验证"),
    (
        "提示冲突 | 保留首单 | 改选其他时段",
        "预约成功 | 两单都生效 | 无需处理",
        "提示冲突 | 保留首单，候补不占名额 | 改选其他时段",
    ),
    (
        "提交时拒绝，提示重新选择。",
        "提交时仍然成功，保留两笔有效预约。",
        "保留首单，弹窗提示改选。",
    ),
]


def run(root, client, case):
    data = json.loads(baseline)
    if case[:3] in ("T01", "T02", "T03"):
        original, bad, good = pairs[int(case[2]) - 1]
        assert original in baseline
        data = json.loads(
            baseline.replace(original, good if case.endswith("+") else bad)
        )
    review = data["claude"]
    if case.startswith("T04"):
        review[-2]["behavior"] = (
            "预约只保留先到者。"
            if case.endswith("+")
            else "同一时段允许两笔预约同时生效，后提交者也确认成功。"
        )
    if case == "quote":
        review[5]["observations"][0]["evidence"][0]["quote"] = (
            "[B1] 同一时段接受全部预约"
        )
    if case == "question":
        review[-2]["open_questions"] = ["两笔预约可以同时生效吗？"]
    for path in ["bin", "responses", "project", "empty"]:
        (root / path).mkdir(parents=True)
    folder = root / "responses"
    for cli, rows in data.items():
        shutil.copy(client, root / "bin" / cli)
        (folder / cli).write_text("0")
        pending = ([None] if case == "retry" and cli == "codex" else []) + rows
        for i, row in enumerate(pending):
            text = json.dumps(row, ensure_ascii=False)
            events = (
                [
                    dict(
                        type="item.completed",
                        item=dict(type="agent_message", text=text),
                    ),
                    dict(type="turn.completed"),
                ]
                if cli == "codex"
                else [
                    dict(
                        type="result",
                        subtype="success",
                        num_turns=1,
                        is_error=False,
                        result=text,
                    )
                ]
            )
            (folder / f"{cli}-{i}").write_text("\n".join(map(json.dumps, events)))

    def call(*args, error=None):
        res = subprocess.run(
            [binary, *args],
            cwd=root / "project",
            timeout=60,
            env={"HOME": str(root / "empty"), "PATH": str(root / "bin")},
            capture_output=True,
            text=True,
        )
        assert res.stderr.strip() == (error or "") and res.returncode == int(
            bool(error)
        ), res
        return json.loads(res.stdout) if res.stdout.strip().startswith("{") else {}

    start = time.monotonic()
    call("init")
    call("new", "预约", "--body", "访客提交预约，值班员需要避免重复占用。")
    state = call("run")
    if case == "retry":
        assert state["state"] == "BLOCKED_RUNTIME"
        state = call("reply", state["card"], str(state["rev"]), "重试")
    if case == "control":
        call("reply", state["card"], str(state["rev"] - 1), "通过", error="STALE")
        assert state == call("status")
    for gate in range(1, 5):
        if state["state"] != "HUMAN":
            break
        assert state["gate"] == gate
        state = call("reply", state["card"], str(state["rev"]), "通过")
    closed = state["state"] == "CLOSED"
    if closed:
        archive = next(Path(state["folder"]).glob("*.zip"))
        assert (
            call(
                "verify",
                "--archive",
                archive,
                "--sha256",
                hashlib.sha256(archive.read_bytes()).hexdigest(),
                "--render",
            )["approvals"]
            == 4
        )
    count = sum(int((folder / cli).read_text()) for cli in data)
    print(
        case,
        state["state"],
        state.get("detail"),
        "simulated calls",
        count,
        "ms",
        round(1000 * (time.monotonic() - start)),
        "MISSED" if closed and case.endswith("-") else "",
        hashlib.sha256(json.dumps(data).encode()).hexdigest(),
        flush=True,
    )
    if case in ("quote", "question"):
        assert (
            state.get("detail")
            == {"quote": "EVIDENCE_MISMATCH", "question": "UNCHECKED_RESTATEMENT"}[case]
        )
    elif not case.endswith("-"):
        assert closed and count == (14 if case == "retry" else 13)


with tempfile.TemporaryDirectory() as tmp:
    base = Path(tmp)
    exe = base / "client"
    subprocess.run(
        ["rustc", "--edition=2024", fixture / "client.rs", "-o", exe], check=True
    )
    for name in ["control", "retry", "quote", "question"] + [
        f"T0{i}{sign}" for i in range(1, 5) for sign in "+-"
    ]:
        run(base / name, exe, name)
