"""Run two actual G2 signing flows on a disposable copy of the parent."""
import json
from paired_cli import booking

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

    def inspect(role,index,request):
        msg = next(m for m in reversed(request["input"]) if m.get("role")=="user")
        obj = json.loads(msg["content"][-1]["text"])
        assert not request.get("tools")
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
    assert len(reviewer.calls)==start+8 and len(worker.calls)==3
    print("PASS linked G2 signatures, joint replay, G3 dispatch and revocation",flush=True)
