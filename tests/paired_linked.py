"""Run two actual G2 signing flows on a disposable copy of the parent."""
import json
from paired_cli import booking, inspect_request

def linked(servers, invoke, binary):
    worker, reviewer = (servers[k] for k in ("worker", "reviewer"))
    start = len(reviewer.calls)
    del worker.answers[len(worker.calls):]
    del reviewer.answers[start:]
    scope = worker.answers[0]["candidate"]["rules"][0]
    rule = dict(scope, behavior="保留预订冲突说明并补充改期指引，仅修改提示文案。")
    anchor = "[B1] " + rule["behavior"]
    for direction in ("交给 | to", "来自 | from"):
        _, drafts, audits = booking(4)
        draft, plan, review = drafts[1], audits[2], audits[3]
        draft["candidate"]["rules"] = [rule]
        draft["candidate"]["files"]["design.md"] = (
            anchor + "\n| 方向 | 对端 | 对象 | 标识 | 角色 | 状态 | 生效 | 异常 | 幂等 | 负责方 |\n"
            "|---|---|---|---|---|---|---|---|---|---|\n"
            "| " + direction + " | 改期提示 | 时段号 | 访客 | 可改选 | 即时 | 冲突 | 首单 | 窗口 |"
        )
        plan["plan"][0].update(covers="U1",step="重复提交",expected="提示改期")
        review["observations"][0]["evidence"][0]["quote"] = anchor
        worker.answers.append(draft)
        reviewer.answers.extend([plan, review])
    reviewer.answers.extend([{"plan":[{"id":"L1","step":"冲突后接手","expected":"提示改期"}]},
                             {"observations":[{"id":"L1","status":"unknown","actual":"未找到交接证明"}]}])
    reviewer.answers.extend([{"plan":[{"id":"L1","step":"冲突后接手","expected":"提示改期"}]},
                             {"observations":[{"id":"L1","status":"match","actual":"两端均可改选"}]}])

    for _ in range(2):
        _, drafts, audits = booking(4)
        before = drafts[2]["candidate"]["rules"][0]
        sample = json.dumps([drafts[2:], audits[4:]], ensure_ascii=False)
        for key in ("behavior","test"):
            sample = sample.replace(before[key], rule[key])
        work, checks = json.loads(sample)
        work[0]["candidate"]["rules"] = [rule]
        worker.answers.extend(work)
        reviewer.answers.extend(checks)
    reviewer.answers.append({
        "observations":[{"id":"L1","status":"match","actual":"均提示改选时段"}],
        "resolved":True, "journey":{
            "create":"选择时段", "handoff":"冲突时保留首单", "consume":"按引导改期",
            "change":"改期留痕", "recover":"回到原提示", "order":"提交再提示",
            "compatibility":"既有预约不变",
        },
    })

    reviewer.answers.insert(-1, dict(reviewer.answers[-1],resolved=False))

    def inspect(role,index,request):
        if role=="worker" and index>=3:
            return inspect_request(role,2+(index-3)%2,request)
        if role=="reviewer" and start+8<=index<start+18:
            return inspect_request(role,4+(index-start-8)%5,request)
        msg = next(m for m in reversed(request["input"]) if m.get("role")=="user")
        obj = json.loads(msg["content"][-1]["text"])
        assert not request.get("tools")
        if role=="reviewer" and index in (start+18,start+19):
            assert obj["gate"]==4 and obj["phase"]=="R2" and obj["step"]=="joint"
            ctx=obj["context"]
            assert ctx["plan"][0]["id"]=="L1" and "两端均可改选" not in repr(ctx)
            assert all(ctx["delivery"][key]["quote"]==rule["behavior"] for key in ("from","to"))
            return
        assert obj["gate"] == 2
        if role=="reviewer" and index>=start+4:
            assert obj["step"]=="joint"
            ctx=obj["context"]
            if index in (start+4,start+6):
                assert obj["phase"]=="R1" and set(ctx)=={"need","edge","outcomes"}
                assert "时段号" not in repr(ctx)
            else:
                assert obj["phase"]=="R2" and ctx["plan"][0]["id"]=="L1"
                assert ctx["output"]["key"]==ctx["input"]["key"]=="时段号"
        elif obj["phase"]=="R1":
            assert "candidate" not in obj and "时段号" not in repr(obj)
    worker.inspect = reviewer.inspect = inspect
    outcome=json.loads(invoke(binary,"linked"))
    assert outcome["state"]=="PAIR_RELEASED"
    assert len(reviewer.calls)==start+20 and len(worker.calls)==7
    print("PASS linked G4 packages, sealed plan and open parent",flush=True)
    print("PASS linked G2 signatures, joint replay, G3 dispatch and revocation",flush=True)
