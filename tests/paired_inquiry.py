"""Paired G1 reviewer investigation with real processes and an offline endpoint."""
from contextlib import ExitStack, closing
from pathlib import Path
import json
import sqlite3
import subprocess
import sys
import tempfile

from paired_board import attach
from test_rust_board import Watcher
from paired_cli import deployment, inspect_request
from paired_fixture import ToolCall
from test_rust_compat import RUST


TOOLS = {"mcp__gex__"+name for name in ("search_code", "search_knowledge", "read_source", "read_skill", "submit_gate")}


def reviewer_setup(servers, mode, change_route=None):
    reviewer = servers["reviewer"]
    plans = reviewer.answers[:2]
    reviewer.answers = [None]*8 + reviewer.answers[2:]
    refs = []
    plans[1]["additional_checks"][0].update(source="C1", quote="pinned-original",
        step="检查建单时的预约入口", actual="原始入口在冻结行内", expected="可定位原始入口")

    def inspect(role, index, request):
        if index >= 8:
            inspect_request(role, index-6, request)
            if index in (8,9):
                raw = next(v["text"] for m in request["input"] if m.get("role") == "user"
                           for v in m["content"] if v["type"] == "input_text")
                g2 = json.loads(raw)
                rows = g2.get("investigation", [])
                assert len(rows)==1 and rows[0]["id"]=="C1", ("missing G2 original", g2["phase"],len(rows))
                assert "pinned-original" in rows[0]["text"] and "LIVE_CANARY" not in raw
                assert not any(ref in raw for ref in refs)
                print("PASS G2 same-phase original",g2["phase"],flush=True)
            return
        group, step = divmod(index, 4)
        phase = ("R1","R2")[group]
        system, = [m["content"] for m in request["input"] if m.get("role") == "system"]
        assert f"独立产品验收员 {phase}" in system and f"kind={phase}" in system
        assert "mcp__gex__submit_gate" in system and "coding assistant" not in system
        assert ("独立制定验收计划" in system) == (phase == "R1")
        assert ("按冻结计划逐项独立验收" in system) == (phase == "R2")
        assert {t["name"] for t in request["tools"]} == TOOLS
        reader, = [t for t in request["tools"] if t["name"] == "mcp__gex__read_source"]
        assert "code 值只填文件名或关键词" in reader["description"]
        assert "{code:" not in reader["description"]
        assert "LIVE_CANARY" not in str(request)
        raw = next(v["text"] for m in request["input"] if m.get("role") == "user"
                   for v in m["content"] if v["type"] == "input_text")
        view = json.loads(raw)
        assert view["phase"] == phase and view["gate"] == 1
        assert "submit_gate" in view["read_contract"]
        assert "只输出请求 JSON" not in view["required"] and "本人有效决定" in view["required"]
        assert "pinned-original" not in raw
        if phase == "R1":
            assert not {"plan", "candidate", "feedback", "findings"} & view.keys()
        else:
            assert view["plan"] == plans[0]["plan"] and view["candidate"]
            assert refs[0] not in str(request)
        if step == 0:
            assert len(request["tools"]) == len(TOOLS)
            assert "requirement-analysis" not in view.get("skills", {})
            assert "acceptance-design" in view["skills"]
            reviewer.answers[index] = ToolCall("mcp__gex__search_code", dict(queries=["booking"], purpose="查入口"))
            return
        result = next(x["output"] for x in reversed(request["input"]) if x["type"] == "function_call_output")
        out = json.loads(result[0]["text"] if isinstance(result, list) else result)
        if step == 1:
            assert out["hits"][0]["id"] == "C1", out
            if mode=="changed":
                change_route()
            reviewer.answers[index] = ToolCall("mcp__gex__read_source",
                dict(items=[dict(id="C1",start=1,end=1)], purpose="核对冻结代码"))
        elif step == 2:
            assert "pinned-original" in out["hits"][0]["text"], out
            refs.append(out["evidence_ref"])
            if group and mode=="cross":
                refs[-1] = refs[0]
            reviewer.answers[index] = ToolCall("mcp__gex__submit_gate",dict(kind=phase,
                submission_id="only", payload=plans[group],evidence_refs=[refs[-1]]))
        else:
            assert set(out)=={"receipt"}, out
            if mode=="replay" and group:
                reviewer.replay = True
            reviewer.answers[index] = {"receipt":"fake"} if mode=="forged" else out

    reviewer.inspect = inspect


def sources(project):
    policy = project / ".gex/research.json"
    policy.parent.mkdir(mode=0o700, exist_ok=True)
    policy.write_text(json.dumps(dict(code=["booking.ts"], wiki=[], skills=True)))
    policy.chmod(0o600)
    code = project / "booking.ts"
    code.write_text("function booking() { /* pinned-original */ }")
    return code


def verify(db_file, report):
    assert report["totals"]["calls"]==3 and report["totals"]["identified_requests"]==8
    assert report["totals"]["model_requests"] is None and report["totals"]["cost_usd"] is None
    assert report["totals"]["snapshot_reads"]==4
    assert report["gates"]["G1"]["read_requests"] is None
    assert not report["billing"]["unsettled"] and not report["totals"]["request_conflict"]
    for phase in ("R1", "R2"):
        row=report["phases"][phase]
        assert (row["calls"],row["model_requests"],row["tools"])==(1,4,3)
        assert row["snapshot_reads"]==2
        assert row["input_tokens"]==80 and row["output_tokens"]==20, row
    with closing(sqlite3.connect(db_file.as_uri()+"?mode=ro", uri=True)) as db:
        assert db.execute("SELECT count(*),count(distinct run) FROM pi_response").fetchone()==(8,2)
        body=json.loads(db.execute("SELECT body FROM attempt WHERE head=1").fetchone()[0])
        proof=body["R2"]["check_evidence"]["independent"]["A1"]
        assert proof["id"]=="C1" and proof["start"]==proof["end"]==1
        profiles=set()
        for phase in ("R1","R2"):
            trace=json.loads(db.execute("SELECT content FROM object WHERE hash=?",
                    (body[phase]["evidence"],)).fetchone()[0])
            assert [t["tool"] for t in trace["tools"]]==["search_code","read_source","submit_gate"]
            search, original = trace["disclosures"]
            assert original["previous"]==search["ref"] and original["phase"]==phase
            assert trace["evidence_refs"]==[original["ref"]]
            assert (proof["receipt"]==original["ref"]) == (phase=="R2")
            profiles.add(trace["profile_sha256"])
        assert len(profiles)==2


def exercise(mode):
    with ExitStack() as stack:
        if mode=="board":
            w=Watcher()
            stack.callback(w.doCleanups)
            w.setUp()
            cfg, counts=attach(w,4,stack,lambda servers:reviewer_setup(servers,mode))
            cfg["reviewer"]["investigation"]="g1-mcp-v1"
            Path(w.env["GEX_AGENT_ROUTES"]).write_text(json.dumps(cfg))
            sources(w.fx.root)
            w.save()
            stop=w.wait()
            assert (stop["state"],stop["gate"],counts())==("HUMAN",1,(1,8)),str(stop)[:350]
            db=w.cfg.with_name("board.sqlite")
            with closing(sqlite3.connect(db.as_uri()+"?mode=ro",uri=True)) as conn:
                task=conn.execute("SELECT task FROM binding").fetchone()[0]
            verify(db,w.cli("usage",task))
            print("PASS board frozen G1 review",flush=True)
            return
        root = Path(stack.enter_context(tempfile.TemporaryDirectory()))
        _, _, _, env, project, need, servers, cfg, save = deployment(root, stack, 4)
        cfg["reviewer"]["investigation"] = "g1-mcp-v1"
        save(cfg)
        reviewer_setup(servers,mode,lambda: save(dict(cfg,reviewer=dict(cfg["reviewer"],thinking="high"))))

        def run(*args):
            result = subprocess.run([RUST, "--project", project, *args], env=env, cwd=root,
                                    capture_output=True, text=True, timeout=120)
            assert result.returncode == 0, result.stderr
            return json.loads(result.stdout) if result.stdout.startswith("{") else result.stdout

        run("init", "--reviews", "4")
        code = sources(project)
        run("new", need)
        code.write_text("function booking() { /* LIVE_CANARY */ }")
        status = run("run")
        assert not any(s.errors for s in servers.values()), servers["reviewer"].errors
        task, = run("evolution","list")["tasks"]
        db=project/".gex/board.sqlite"
        report=run("evolution","usage",task["task"])
        if mode=="local":
            assert status["state"]=="HUMAN" and status["gate"]==1, str(status)[:350]
            verify(db,report)
            def worker_only(role,index,request):
                inspect_request(role,index,request)
                assert "pinned-original" not in str(request)
            servers["worker"].inspect = worker_only
            next_gate=run("reply",status["card"],str(status["rev"]),"通过")
            assert (next_gate["gate"],next_gate["state"])==(2,"HUMAN"),str(next_gate)[:350]
            assert len(servers["reviewer"].calls)==10
            print("PASS local frozen G1 review, G2 independent",flush=True)
            return
        phase, code, calls, registered = {
            "changed": ("R1","ROUTE_CHANGED",2,0),
            "forged": ("R1","RECEIPT_MISMATCH",4,0),
            "cross": ("R2","UNBOUND_SOURCE",7,4),
            "replay": ("R2","PI_RESPONSE_REUSED",8,4),
        }[mode]
        assert (status["state"],status["detail"])==("BLOCKED_RUNTIME",code),str(status)[:350]
        assert len(servers["reviewer"].calls)==calls
        if mode=="changed":
            other = subprocess.run([RUST, "--project", project, "status"], env=env, cwd=root,
                                   capture_output=True, text=True, timeout=10)
            assert other.returncode != 0 and "WRONG_DEPLOYMENT" in other.stderr
            save(cfg)
        assert run("status")==status
        gap,=report["billing"]["unsettled"]
        assert gap["phase"]==phase
        if mode=="replay":
            assert report["billing"]["observed"]["request_conflict"] and report["billing"]["cost_usd"] is None
        with closing(sqlite3.connect(db.as_uri()+"?mode=ro",uri=True)) as conn:
            if registered:
                assert conn.execute("SELECT count(*) FROM pi_response").fetchone()==(registered,)
            head=conn.execute("SELECT body FROM attempt WHERE head=1").fetchone()
            assert phase not in json.loads(head[0])
        print("PASS blocked",mode,phase,code,calls,flush=True)


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Assertions required")
    for mode in sys.argv[1:] or ("local","board","forged","cross","replay","changed"):
        exercise(mode)
