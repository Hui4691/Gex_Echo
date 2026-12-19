"""Public CLI journey with synthetic local endpoints and a fresh process per command."""
import json
import subprocess
import tempfile
from pathlib import Path
from contextlib import ExitStack

from paired_cli import deployment, inspect_request
from paired_linked import prepare
from shadow_fixture import shadow_answers
from test_rust_compat import RUST


def extra_rules(work, review):
    for key, behavior, test in (
        ("B2", "显示改期指引。", "冲突后可查看改期说明。"),
        ("B3", "保留原提示。", "首次提示仍有冲突说明。"),
    ):
        work["candidate"]["rules"].append(dict(id=key, source="row1", behavior=behavior, test=test))
        quote = f"[{key}] " + behavior
        work["candidate"]["files"]["scope.md"] += "\n" + quote
        review["observations"][0]["evidence"].append(dict(rule=key, file="scope.md", quote=quote))


def check_branches(family):
    def child(key, rule, deps, result):
        return dict(id=key, rules=[rule], requires=deps, track="standard", independent=True,
                    result=result, owner="访客", success=result + "可验证")

    rows = [child("a", "B1", [], "提示冲突"), child("b", "B2", ["a"], "改选时段"),
            child("c", "B3", [], "保留说明")]
    offer = family("offer", data=rows)
    group = family("split", offer["binding"]["parent"]["candidate"], offer["id"], "request-1", data=rows)
    original = family("list")
    assert group["selection"] == original["selection"]
    for key, scope, outside in (("B1", {"a","b"}, {"c"}), ("B2", {"b"}, {"a","c"}), ("B3", {"c"}, {"a","b"})):
        impact = family("impact", key)
        assert impact["state"] == "PREVIEW" and not impact["expanded"]
        assert set(impact["affected"]) == scope and set(impact["outside"]) == outside
        assert set(impact["conservative"]) == {"a","b","c"}
        assert impact["handoffs"] == ([] if key == "B3" else [{"from":"a","to":"b","gates":[2,4]}])
        if key == "B1":
            row = impact["affected"]["b"]
            assert row["basis"] == "handoff" and row["via"] == ["a"]
        assert family("impact", key) == impact
    assert family("list") == original
    return rows, original


def check_revision(family, cli, worker, reviewer, rows, original):
    def inspect(role, index, request):
        inspect_request(role, 0 if role == "worker" else index % 2, request)
    worker.inspect = reviewer.inspect = inspect
    del worker.answers[1:]
    del reviewer.answers[2:]
    stale = family("impact", "B1")
    reason = "补充冲突后不产生重复生效预约的验收。"
    def revise(binding, note=reason, **kw):
        return family("revise", "B1", binding, "revision-1", note, **kw)
    for key in ("b", "c"):
        _, w, r = shadow_answers(False)
        worker.answers.append(w[0])
        reviewer.answers.extend(r[:2])
        current = family("run", key)
        assert current["state"] == "HUMAN", str(current)[:300]
        family("reply", key, current["view"], "ok-"+key, "通过")
    signed = family("list")["members"]
    assert signed["c"]["gate"] == signed["b"]["gate"] == 2
    revise(stale["binding"], error="STALE")
    revise(family("impact", "B2")["binding"], error="STALE")
    impact = family("impact", "B1")
    assert impact["affected"]["b"]["earliest"] == 2
    receipt = revise(impact["binding"])
    assert receipt["state"] == "REVIEW_REQUESTED" and receipt == revise(impact["binding"])
    revise(impact["binding"], "different", error="CONFLICT")
    family("list", error="STALE_PARENT")
    _, w, r = shadow_answers(False)
    extra_rules(w[0], r[1])
    w[0]["candidate"]["rules"][0]["test"] = "冲突后仅保留首个有效预约。"
    worker.answers.append(w[0])
    reviewer.answers.extend(r[:2])
    st = cli("run")
    assert st["gate"] == 1 and st["state"] == "HUMAN", str(st)[:300]
    cli("reply",st["card"],str(st["rev"]),"通过",error="SPLIT_REQUIRED")
    family("offer", data=[*rows[:2],dict(rows[2],result="换方向")],error="SCOPE_CHANGED")
    offer = family("offer", data=rows)
    revision = offer["binding"]["revision"]
    assert revision["carried"] == {k:signed[k]["task"] for k in ("b","c")}
    assert revision["restart"] == {"b":2}
    args = ("split",offer["binding"]["parent"]["candidate"],offer["id"],"request-2")
    group = family(*args,data=rows)
    assert group == family(*args,data=rows)
    assert group["selection"] != original["selection"]
    after = family("list")["members"]
    assert after["a"]["task"] != signed["a"]["task"] and after["a"]["gate"] == 1
    assert after["b"]["task"] == signed["b"]["task"] and after["b"]["gate"] == 2
    assert after["b"]["version"] != signed["b"]["version"]
    assert after["c"] == signed["c"]
    assert not family("impact","B3")["expanded"]
    revise(impact["binding"], error="STALE_PARENT")
    assert len(worker.calls)==4 and len(reviewer.calls)==8 and not worker.errors and not reviewer.errors
    print("PASS confirmed revision, stale scope blocked, upstream G1, downstream G2, untouched sibling",flush=True)


def exercise(branches=False, preserved=False, shared=False, cross=False, queue=False):
    with ExitStack() as stack:
        root = Path(stack.enter_context(tempfile.TemporaryDirectory()))
        home, _, _, env, project, _, servers, _, _ = deployment(root, stack, 4)
        need, w, r = shadow_answers(False)
        if branches or preserved or shared or queue:
            extra_rules(w[0], r[1])
        servers["worker"].answers = w
        servers["reviewer"].answers = r
        (home / "AGENTS.md").write_text("NEVER_SEND_07")

        def cli(*args, data=None, error=None):
            p = subprocess.run([RUST, "--project", project, *args], cwd=root, env=env,
                               input=json.dumps(data, ensure_ascii=False) if data is not None else "",
                               capture_output=True, timeout=180, text=True)
            if error:
                assert p.returncode and error in p.stderr, (args[0], p.stderr, p.stdout[:150])
                return
            assert p.returncode == 0, (args[:3], p.stderr, p.stdout[:150])
            if args[0] != "init":
                return json.loads(p.stdout)

        cli("init", "--reviews", "4")
        cli("new", need)
        st = cli("run")
        assert st["state"] == "HUMAN" and st["gate"] == 1
        card = st["card"]

        def family(*args, **kw):
            return cli("family", card, *args, **kw)

        if queue:
            from paired_queue import journey
            return journey(cli, card, project, servers, check_branches, extra_rules)
        if shared:
            from paired_preserve import projected_decision
            return projected_decision(family, project, servers, check_branches)
        if preserved:
            from paired_preserve import preserve
            return preserve(family, cli, servers, extra_rules)
        if branches:
            rows, original = check_branches(family)
            worker, reviewer = servers["worker"], servers["reviewer"]
            assert len(worker.calls) == 1 and len(reviewer.calls) == 2
            assert not worker.errors and not reviewer.errors
            print("PASS three parent rules, directed impact, unaffected sibling and unchanged approvals", flush=True)
            check_revision(family, cli, worker, reviewer, rows, original)
            return
        worker, reviewer, start = prepare(servers)
        if cross:
            worker.answers[1]["changes"] = {"D1":"冲突保留首单"}
            worker.answers[1]["business_keys"] = {"D1":{"object":"访客预约","meaning":"冲突处理"}}
            reviewer.answers[start+1]["decision_checks"] = {"D1":"已核验保留范围。"}
        current = r[1]["analysis"]
        rule = w[0]["candidate"]["rules"][0]
        first = dict(id="from", rules=["B1"], requires=[], track="standard", independent=True,
                     result="说明冲突", owner="访客", success="保留说明",
                     goal=current["need"], scope=rule["behavior"], direction=current["feasibility"],
                     evidence=current["current"], acceptance=rule["test"])
        second = dict(first, id="to", requires=["from"], result="按提示另选时段")
        third = dict(first, id="partial", result="其他独立入口")
        del third["evidence"]
        rows = [first, second, third]
        offer = family("offer", data=rows)
        candidate = offer["binding"]["parent"]["candidate"]
        family("split", candidate, "wrong", "attempt1", data=rows, error="SPLIT_NOT_CONFIRMED")
        group = family("split", candidate, offer["id"], "request1", data=rows)
        assert group == family("split", candidate, offer["id"], "request1", data=rows)
        family("split", candidate, offer["id"], "request2", data=rows, error="ALREADY_SIGNED")
        family("split", candidate, offer["id"], "request1", data=rows[:-1], error="CONFLICT")
        assert group["selection"] == family("list")["selection"]
        print("PASS explicit owner split at signed G1", flush=True)

        family("impact","missing",error="UNKNOWN_CONTENT")
        before = family("impact","B1")
        assert before == family("impact","B1") and before["state"] == "PREVIEW"
        assert set(before["affected"]) == {"from","to","partial"} and not before["expanded"]
        assert before["handoffs"] == [{"from":"from","to":"to","gates":[2,4]}]
        assert before["rule"]["version"] == candidate and not before["parent"]["existing_seal"]

        def step(key, gate):
            current = family("run", key)
            assert current["gate"] == gate and current["state"] == "HUMAN", str(current)[:250]
            assert Path(current["folder"], "进度与决策.md").is_file()
            assert family("show", key)["view"] == current["view"]
            request = f"approve-{key}-{gate}"
            family("reply", key, "wrong", request, "通过", error="STALE")
            publish = cross and key == "from" and gate == 2
            result = family("reply", key, current["view"], request, "通过，复用 D1" if publish else "通过")
            if gate == 4:
                assert result["state"] == "CLOSED" and Path(result["archive"]).is_file()
            return result

        for key in ("from", "to"):
            step(key, 2)
        assert family("issues")["issues"] == []
        count = len(reviewer.calls)
        family("mechanism", "from", "to", error="UNRESOLVED_RISK")
        failed = family("issues")
        assert failed == family("issues")
        issue, = failed["issues"]
        assert issue["stage"] == "mechanism" and issue["reason"] == "UNRESOLVED_RISK"
        assert issue["edge"] == {"from":"from", "to":"to"} and issue["affected"] == ["from","to"]
        assert issue["checks"] == [{"id":"L1","step":"冲突后接手","expected":"提示改期",
                                    "status":"unknown","actual":"未找到交接证明"}]
        assert issue["input"]["key"] == issue["output"]["key"] == "时段号"
        assert failed["members"]["to"]["pending_dependencies"] == ["from"]
        assert len(reviewer.calls) == count+2
        ready = family("mechanism", "from", "to")
        assert ready == family("mechanism", "from", "to")
        assert family("issues")["issues"] == []
        assert len(reviewer.calls) == count+3
        print("PASS G2 one frozen plan, two isolated reviews and read-only diagnostics",flush=True)
        for key in ("from", "to"):
            step(key, 3)
            step(key, 4)
        quotes = {"from":rule["behavior"], "to":rule["behavior"]}
        family("handoff", "from", "to", data=quotes, error="OPEN_GOAL")
        issue, = family("issues")["issues"]
        assert issue["stage"] == "handoff" and issue["journey"]["recover"] == "回到原提示"
        assert issue["reason"] == "OPEN_GOAL" and issue["affected"] == ["from","to"]
        assert "runs" not in issue and "profile_sha256" not in repr(issue)
        edge = family("handoff", "from", "to", data=quotes)
        assert family("issues")["issues"] == []
        refs = [edge["receipt"]]
        family("review", data=refs, error="NO_DELIVERY")
        for gate in range(1, 5):
            last = step("partial", gate)
        assert family("review", data=refs)["stopped"] == "OPEN_GOAL"
        report = family("issues")
        issue, = report["issues"]
        assert issue["stage"] == "family" and issue["result"] == "还需验证独立入口的恢复路径"
        assert "原版本" in report["rollback"] and issue["phase"] == "R2"
        assert report["members"]["to"]["pending_dependencies"] == []
        assert "原目标" in issue["restriction"] and "profile_sha256" not in repr(report)
        view = family("review", data=refs)
        assert view["state"] == "HUMAN"
        assert family("issues")["issues"] == []
        print("PASS G4 and parent diagnostics survive restart and clear after review",flush=True)
        path = Path(last["archive"])
        original = path.read_bytes()
        path.write_bytes(original + b"!")
        family("confirm", view["receipt"], "finish", error="OUTPUT_CONFLICT")
        path.write_bytes(original)
        signed = family("confirm", view["receipt"], "finish")
        assert signed["seal"] == cli("status")["family"]["seal"]
        assert signed == family("confirm", view["receipt"], "finish")
        assert len(reviewer.calls) == start+31 and len(worker.calls) == 11
        assert not reviewer.errors and not worker.errors
        after = family("impact","B1")
        assert after["binding"] != before["binding"] and after == family("impact","B1")
        assert after["parent"]["existing_seal"] == signed["seal"]
        assert {"B1","P1","S1"}.issubset(after["affected"]["from"]["linked_items"]),after["affected"]["from"]
        assert "linked_items" not in after["affected"]["partial"]
        assert all(row["action"]=="review_revision_keep_archive" and len(row["chain"])==4
                   for row in after["affected"].values())
        assert cli("status")["family"]["seal"] == signed["seal"] and path.read_bytes() == original
        assert len(reviewer.calls) == start+31 and len(worker.calls) == 11
        print("PASS signed parent rule preview, local G1 isolation and archived seal",flush=True)
        if cross:
            from paired_related import related
            assert len(after["published_versions"]) == 1, after["published_versions"]
            return related(cli, card, rows, worker, reviewer, path, original, project)
        cli("new","另一张合成单")
        family("impact","B1",error="WRONG_CARD")
        family("issues",error="WRONG_CARD")
        print("PASS CLI family review, tamper rejection, signature and next intake",flush=True)


if __name__ == "__main__":
    from concurrent.futures import ThreadPoolExecutor
    # Each journey owns its home, endpoint pair, project and database.
    with ThreadPoolExecutor(max_workers=3) as pool:
        jobs = [pool.submit(exercise, **opts) for opts in
                ({}, {"branches":True}, {"preserved":True}, {"shared":True}, {"cross":True}, {"queue":True})]
        for job in jobs:
            job.result()
