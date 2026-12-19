"""Test the host's disclosure order with Pi and local synthetic responses."""
import json


def exercise_pair(servers, invoke, binary, snapshot):
    reviewer = servers["reviewer"]
    initial = snapshot()
    assert json.loads(invoke(binary, "reserve")) == {"state": "RESERVED", "simulation": True}
    assert snapshot() == initial
    print("PASS queued split after G1, original unchanged", flush=True)
    assert json.loads(invoke(binary,"family")) == {"state":"PARENT_REOPENED","tasks":4}
    assert snapshot() == initial
    print("PASS split dispatch, coverage, restart, withdrawn approval",flush=True)
    assert len(reviewer.calls) == 2
    del reviewer.answers[2:]
    plan = [{"id": "state", "step": "独立核查首单交接", "expected": "旧单可查"}]
    match = {"observations": [{"id": "state", "status": "match", "actual": "窗口只见首单"}]}
    delivery = dict(match, resolved=True, journey={
        "create": "创建首单", "handoff": "锁定交接", "consume": "窗口核对首单",
        "change": "变更留痕", "recover": "恢复首单", "order": "先生产后消费",
        "compatibility": "旧预约可查",
    })

    def inspect(role, index, request):
        assert role == "reviewer" and not request.get("tools")
        content = [x for m in request["input"] if m.get("role") == "user"
                   for x in m["content"]]
        assert all(x["type"] == "input_text" for x in content)
        obj = json.loads(content[-1]["text"])
        assert obj["step"] == "joint"
        assert not any(x in repr(request) for x in ("NEVER_SEND_07", "PRIVATE_UNRELATED"))
        ctx = obj["context"]
        assert (obj["phase"], obj["gate"]) == [("R1", 2), ("R2", 2), ("R2", 4)][index-start]
        if index == start:
            assert set(ctx) == {"need", "edge", "outcomes"}
            assert ctx["need"] == "预约不重占"
            assert not any(x in repr(request) for x in
                           ("RESERVED_ONLY", "同一时段只接受首个预约", "共同决定 只认首单", "独立核查首单交接"))
        else:
            assert ctx["plan"] == plan and ctx["output"]["state"] == "RESERVED_ONLY"
            assert ctx["shared"][0]["decision"] == "共同决定 只认首单"
            assert (ctx["input"]["state"] == "CHECKED_IN") == (mode == "conflict")
            if index == start+1:
                assert "delivery" not in ctx and "同一时段只接受首个预约" not in repr(request)
            else:
                assert all(ctx["delivery"][s]["quote"] == "同一时段只接受首个预约"
                           for s in ("from", "to"))
                assert "窗口只见首单" not in repr(request)

    reviewer.inspect = inspect
    for mode, answers, error in [
        ("empty", [{"plan": []}], "MISSING_PLAN"),
        ("missing", [{"plan": plan}, {"observations": []}], "UNRESOLVED_RISK"),
        ("conflict", [{"plan": plan}, match], None),
        ("badquote", [{"plan": plan}, match], "UNBOUND_SOURCE"),
        ("open", [{"plan": plan}, match, dict(delivery, resolved=False)], "OPEN_GOAL"),
        ("complete", [{"plan": plan}, match, delivery], None),
    ]:
        start = len(reviewer.calls)
        reviewer.answers.extend(answers)
        record = json.loads(invoke(binary, mode))
        assert not reviewer.errors, reviewer.errors
        outcome = record["result"]
        assert len(record["runs"]) == len(reviewer.calls)-start == len(answers), outcome
        assert len({r["profile_sha256"] for r in record["runs"]}) == len(answers)
        assert all(r["harness"] == "pi" and r["provider_verified"] is False for r in record["runs"])
        if error:
            assert outcome == {"err": error}, outcome
        elif mode == "conflict":
            assert outcome["return_gate"] == 2 and outcome["conflicts"] == ["state"]
            assert "ready" not in outcome
        else:
            assert outcome["simulation"] and len(outcome["observations"]) == 1
            assert record["reports"][1]["plan"] == record["reports"][0]["plan"]
        assert snapshot() == initial and len(servers["worker"].calls) == 1
        print("PASS independent joint", mode, error or "checked", len(answers), flush=True)

    from paired_linked import linked
    linked(servers, invoke, binary)
    assert snapshot() == initial
