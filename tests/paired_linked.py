"""Run two actual G2 signing flows on a disposable copy of the parent."""
import json
from paired_cli import booking, inspect_request

def prepare(servers, *, approved=None):
    worker, reviewer = (servers[k] for k in ("worker", "reviewer"))
    start = len(reviewer.calls)
    del worker.answers[len(worker.calls):]
    del reviewer.answers[start:]
    scope = approved if approved is not None else worker.answers[0]["candidate"]["rules"][0]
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
    reviewer.answers.append({"observations":[{"id":"L1","status":"match","actual":"两端均可改选"}]})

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

    from shadow_fixture import shadow_answers
    _, local, plans = shadow_answers(False)
    if approved is not None:
        local[0]["candidate"]["rules"][0] = dict(approved)
    _, drafts, audits = booking(4)
    drafts[1]["candidate"]["rules"] = [rule]
    drafts[1]["candidate"]["files"]["design.md"] = anchor
    audits[2]["plan"][0].update(covers="U1",step="重复提交",expected="提示改期")
    audits[3]["observations"][0]["evidence"][0]["quote"] = anchor
    worker.answers.extend([local[0],drafts[1],*work])
    reviewer.answers.extend([*plans[:2],*audits[2:4],*checks])

    targets = {"P":"from","C1":"from","C2":"to","C3":"partial",
               "D1C1":"from","D1C2":"to","D1C3":"partial"}
    risks = [{"id":"F"+str(i), "goal":goal,"step":"访问冲突入口","expected":"能改期"}
             for i,goal in enumerate(targets)]
    observations = [{"id":risk["id"],"child":targets[risk["goal"]],"status":"match",
                     "actual":"冲突提示含改期说明","quote":rule["behavior"]} for risk in risks]
    audit = dict(observations=observations,journey=reviewer.answers[start+18]["journey"],
                 resolved=True,result="用户可重选时段")
    reviewer.answers.extend([{"plan":risks},dict(audit,resolved=False,result="还需验证独立入口的恢复路径"),audit])

    def inspect(role,index,request):
        if role=="reviewer" and index>=start+28:
            assert not request.get("tools")
            msg = next(m for m in reversed(request["input"]) if m.get("role")=="user")
            payload = json.loads(msg["content"][-1]["text"])
            assert payload["step"]=="family" and payload["gate"]==4
            ctx=payload["context"]
            assert set(ctx["goals"])==set(targets)
            assert "NEVER_SEND_07" not in repr(request)
            if index==start+28:
                assert payload["phase"]=="R1" and set(ctx)=={"goals"}
                assert "时段号" not in repr(ctx)
            else:
                assert payload["phase"]=="R2" and ctx["plan"]==risks
                assert set(ctx["files"])=={"from","to","partial"}
                assert ctx["handoffs"]==[{"from":"from","to":"to"}]
                assert "两端均可改选" not in repr(ctx) and "还需验证独立入口的恢复路径" not in repr(request)
                assert "common" in ctx
                restored={k:"\n\n".join(ctx["common"][p] if isinstance(p,int) else p for p in parts)
                          for k,parts in ctx["files"].items()}
                assert all(rule["behavior"] in body for body in restored.values())
                assert "交给 | to" in restored["from"] and "来自 | from" in restored["to"]
                assert "时段号" not in restored["partial"]
                if index==start+29:
                    compact=json.dumps({k:ctx[k] for k in ("common","files","format")},ensure_ascii=False,separators=(",",":")).encode()
                    plain=json.dumps({"files":restored},ensure_ascii=False,separators=(",",":")).encode()
                    assert len(compact)<len(plain)
                    print("PASS parent files bytes",len(plain),len(compact),flush=True)
            return
        if role=="worker" and index>=7:
            return inspect_request(role,index-7,request)
        if role=="reviewer" and start+19<=index<start+28:
            return inspect_request(role,index-start-19,request)
        if role=="worker" and index>=3:
            return inspect_request(role,2+(index-3)%2,request)
        if role=="reviewer" and start+7<=index<start+17:
            return inspect_request(role,4+(index-start-7)%5,request)
        msg = next(m for m in reversed(request["input"]) if m.get("role")=="user")
        obj = json.loads(msg["content"][-1]["text"])
        assert not request.get("tools")
        if role=="reviewer" and index in (start+17,start+18):
            assert obj["gate"]==4 and obj["phase"]=="R2" and obj["step"]=="joint"
            ctx=obj["context"]
            assert ctx["plan"][0]["id"]=="L1" and "两端均可改选" not in repr(ctx)
            assert all(ctx["delivery"][key]["quote"]==rule["behavior"] for key in ("from","to"))
            return
        assert obj["gate"] == 2
        if role=="reviewer" and index>=start+4:
            assert obj["step"]=="joint"
            ctx=obj["context"]
            if index==start+4:
                assert obj["phase"]=="R1" and set(ctx)=={"need","edge","outcomes"}
                assert "时段号" not in repr(ctx)
            else:
                assert index in (start+5,start+6)
                assert "未找到交接证明" not in repr(request)
                assert obj["phase"]=="R2" and ctx["plan"]==[{"id":"L1","step":"冲突后接手","expected":"提示改期"}]
                assert ctx["output"]["key"]==ctx["input"]["key"]=="时段号"
        elif obj["phase"]=="R1":
            assert "candidate" not in obj and "时段号" not in repr(obj)
    worker.inspect = reviewer.inspect = inspect
    return worker,reviewer,start


def linked(servers, invoke, binary):
    worker, reviewer, start = prepare(servers)
    outcome=json.loads(invoke(binary,"linked"))
    assert outcome["state"]=="PAIR_RELEASED"
    assert len(reviewer.calls)==start+31 and len(worker.calls)==11
    print("PASS parent G4, all goals, frozen retry and owner signature",flush=True)
    print("PASS linked G4 packages, sealed plan and open parent",flush=True)
    print("PASS linked G2 signatures, joint replay, G3 dispatch and revocation",flush=True)
