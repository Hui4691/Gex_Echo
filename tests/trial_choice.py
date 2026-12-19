"""Synthetic owner directions across isolated work, planning and verification calls."""
import json

CLAIM = "提交时检查。"
ALT = "选择时预查，提交时复核。"
FINAL = "冲突保留首单。"
MODES = {
    "choice-current": (CLAIM, ALT), "choice-other": (ALT, CLAIM),
    "choice-one": (CLAIM, ALT), "choice-pair": (ALT, CLAIM),
}
BUNDLED = {"choice-one": 1, "choice-pair": 2}


def prepare(root, answers, mode):
    chosen, _rejected = MODES[mode]
    responses = root / "responses"
    gate = 1 if mode in BUNDLED else 2
    (responses / "inspect-choice").touch()
    source = (responses / f"codex-{gate-1}").read_text(encoding="utf-8")
    lines = source.splitlines(keepends=True)
    assert len(lines) == 2
    outer = json.loads(lines[0])
    item = outer["item"]
    draft = json.loads(item["text"])

    def write(index):
        item["text"] = json.dumps(draft)
        (responses / f"codex-{index}").write_text(json.dumps(outer) + "\n" + lines[1])

    files = draft["candidate"]["files"]
    name = "scope.md" if gate == 1 else "sequence.md"
    if gate == 1:
        for vote in (draft, *answers[:2]):
            vote["risk"]["count"] = BUNDLED[mode]
        files[name] = files[name].replace("[B1]", CLAIM + "\n[B1]")
        write(0)
    if gate == 2:
        old = files[name]
        files[name] += "\nOLD_ONLY_" + "x" * 12288
        write(1)
        files[name] = old
    assert files[name].count(CLAIM) == 1
    files[name] = files[name].replace(CLAIM, chosen + FINAL)
    write(gate)
    decision = {
        "verdict": "ARBITRATION",
        "claim": CLAIM,
        "alternative": ALT,
        "source": "row1",
        "quote": "已有共享日历",
        "tradeoff": "仅提交时核对会延迟告知冲突，预查多一次读取且结果可能过期。",
        "counterexample": "用户先选时段并通知同事，等待期间日历被占，提交时才发现冲突。",
        "switch_when": "当选择到提交间隔长或共享日历变动频繁时，改用选择时预查并提交时复核。",
    }
    end = gate * 2
    return answers[:end - 1] + [decision] + answers[end - 2:end]


def verify(root, requests, mode):
    chosen, rejected = MODES[mode]
    gate = 1 if mode in BUNDLED else 2
    assert len(requests) == 2 * gate + 2
    worker = json.loads((root / "responses" / f"prompt-{gate}").read_text())
    assert worker["phase"] == "W" and worker["gate"] == gate
    payloads = [json.loads(r["input"][1]["content"][0]["text"]) for r in requests]
    r1, r2 = payloads[-2:]
    assert (r1.get("gate"), r1.get("phase")) == (gate, "R1")
    assert (r2.get("gate"), r2.get("phase")) == (gate, "R2")
    assert worker["clarifications"] == r1["clarifications"] == r2["clarifications"]
    assert len(r1["clarifications"]) == 1
    assert "等待期间日历被占" not in json.dumps(r1, ensure_ascii=False)
    assert rejected not in json.dumps(r1, ensure_ascii=False)
    for p in (worker, r1, r2):
        last = p["clarifications"][-1]
        assert isinstance(last, dict)
        assert chosen in last["answer"] and rejected not in last["answer"]
    assert not ({"candidate", "plan", "feedback", "findings"} & r1.keys())
    # Small selected originals use the existing prefetch. Large files are
    # offered by name only. A different direction does not grant either.
    for review in (r1, r2):
        assert "returned" not in review and "OLD_ONLY_" not in str(review)
        assert "本关上版稿" not in str(review.get("directory", []))
    assert "OLD_ONLY_" not in str(worker)
    entries = [r["title"] for r in worker["directory"] if "本关上版稿" in r["title"]]
    if mode == "choice-one":
        assert worker["returned"]["files"] == payloads[1]["candidate"]["files"]
        assert not entries
    elif mode == "choice-current":
        assert "returned" not in worker
        assert sorted(entries) == ["本关上版稿 " + name for name in sorted(payloads[3]["candidate"]["files"])]
    else:
        assert not entries and "returned" not in worker
    assert {"candidate", "plan"} <= r2.keys()
    seq = r2["candidate"]["files"]["scope.md" if gate == 1 else "sequence.md"]
    assert chosen in seq and rejected not in seq
