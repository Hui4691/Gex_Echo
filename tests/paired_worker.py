"""Linux only. Run both installed clients against isolated synthetic endpoints."""
import json
import sqlite3
import subprocess
import tempfile
from contextlib import ExitStack, closing
from pathlib import Path

from paired_cli import deployment, inspect_request
from paired_fixture import ToolCall
from paired_board import attach
from test_rust_board import Watcher
from paired_inquiry import TOOLS, reviewer_setup, sources
from test_rust_compat import RUST


EXTRAS = {
    "resources": ("list_mcp_resources", {}),
    "templates": ("list_mcp_resource_templates", {}),
    "uri": ("read_mcp_resource", {"server": "gex", "uri": "gex://fixture/denied"}),
}


def worker_setup(server, mode):
    draft = server.answers[0]
    server.answers = [None] * 4 + server.answers[1:]
    refs = []

    def inspect(role, index, request):
        if index >= 4:
            return inspect_request(role, index-3, request)
        names = {t["name"] for t in request["tools"]}
        assert names == {"mcp__gex", "list_mcp_resources", "read_mcp_resource",
                         "list_mcp_resource_templates"}, names
        namespace = next(t for t in request["tools"] if t["name"] == "mcp__gex")
        assert {"mcp__gex__" + t["name"] for t in namespace["tools"]} == TOOLS
        assert "LIVE_CANARY" not in str(request)
        assert "Do not invoke any tools" not in str(request)
        if not index:
            raw = next(t["text"] for m in reversed(request["input"]) if m.get("role") == "user"
                       for t in m["content"] if t["type"] == "input_text")
            view = json.loads(raw)
            assert view["phase"] == "W" and view["gate"] == 1
            assert "submit_gate" in view["read_contract"] and "本人有效决定" in view["required"]
            assert "pinned-original" not in raw
            if mode in EXTRAS:
                server.answers[index] = ToolCall(*EXTRAS[mode])
                return
            server.answers[index] = ToolCall("search_code", dict(queries=["booking"], purpose="查入口"), "mcp__gex")
            return
        result = next(x["output"] for x in reversed(request["input"]) if x["type"] == "function_call_output")
        assert len(result) == 2 and result[0]["text"].startswith("Wall time:")
        out = json.loads(result[1]["text"])
        if index == 1:
            assert out["hits"][0]["id"] == "C1"
            server.answers[index] = ToolCall("read_source", dict(
                items=[dict(id="C1", start=1, end=1)], purpose="核对冻结代码"), "mcp__gex")
        elif index == 2:
            assert "pinned-original" in out["hits"][0]["text"]
            refs.append(out["evidence_ref"])
            server.answers[index] = ToolCall("submit_gate", dict(
                kind="W", submission_id="draft", payload=draft, evidence_refs=refs), "mcp__gex")
        else:
            assert set(out) == {"receipt"}, out
            server.answers[index] = {"receipt": "f"*64} if mode == "forged" else out
    server.inspect = inspect
    return refs


def exercise(mode):
    with ExitStack() as stack:
        if mode == "board":
            w = Watcher()
            stack.callback(w.doCleanups)
            w.setUp()

            def configure(servers):
                worker_setup(servers["worker"], mode)
                reviewer_setup(servers, mode)
            cfg, counts = attach(w, 4, stack, configure)
            for role in ("worker", "reviewer"):
                cfg[role]["investigation"] = "g1-mcp-v1"
            Path(w.env["GEX_AGENT_ROUTES"]).write_text(json.dumps(cfg))
            sources(w.fx.root)
            w.save()
            stop = w.wait()
            assert (stop["state"], stop["gate"], counts()) == ("HUMAN", 1, (4, 8)), str(stop)[:350]
            w.comment("通过")
            w.cli()
            after = w.wait()
            assert (after["state"], after["gate"], counts()) == ("HUMAN",2,(5,10)), str(after)[:350]
            print("PASS board W and Pi independent G1, G2 unchanged", flush=True)
            return
        root = Path(stack.enter_context(tempfile.TemporaryDirectory()))
        _, _, _, env, project, need, servers, cfg, save = deployment(root, stack, 4)
        cfg["worker"]["investigation"] = "g1-mcp-v1"
        if mode in ("pair","short"):
            cfg["reviewer"]["investigation"] = "g1-mcp-v1"
            reviewer_setup(servers, mode)
        save(cfg)
        refs = worker_setup(servers["worker"], mode)
        review = servers["reviewer"]
        if mode == "short":
            from paired_short import short_read, check_short
            short_read(servers["worker"])
            short_read(review)
        original = getattr(review, "inspect", inspect_request)

        def inspect(role, index, request):
            assert all(ref not in str(request) for ref in refs)
            original(role, index, request)
        review.inspect = inspect

        def run(*args):
            result = subprocess.run([RUST, "--project", project, *args], env=env, cwd=root,
                                    capture_output=True, text=True, timeout=100)
            assert result.returncode == 0, result.stderr
            return json.loads(result.stdout) if result.stdout.startswith("{") else result.stdout

        run("init", "--reviews", "4")
        code = sources(project)
        run("new", need)
        code.write_text("function booking() { /* LIVE_CANARY */ }")
        status = run("run")
        for server in servers.values():
            assert not server.errors, server.errors
        print(mode, status["state"], status.get("detail"), flush=True)
        if mode == "short":
            assert (status["state"],status["gate"]) == ("HUMAN",1),str(status)[:300]
            assert (len(servers["worker"].calls),len(review.calls)) == (3,6)
            task, = run("evolution","list")["tasks"]
            check_short(project,run("evolution","usage",task["task"]))
            return
        if mode in EXTRAS:
            assert len(servers["worker"].calls) == 1
        else:
            assert len(servers["worker"].calls) == 4
        task, = run("evolution", "list")["tasks"]
        report = run("evolution", "usage", task["task"])
        db = project/".gex/board.sqlite"
        with closing(sqlite3.connect(db.as_uri()+"?mode=ro", uri=True)) as conn:
            body = json.loads(conn.execute("SELECT body FROM attempt WHERE head=1").fetchone()[0])
            if mode == "forged" or mode in EXTRAS:
                assert status["detail"] == ("WORKER_RECEIPT" if mode=="forged" else "WORKER_TOOL")
                assert status["state"] == "BLOCKED_RUNTIME" and "W" not in body
                assert "R2" not in body and len(review.calls) <= 1
                assert report["billing"]["unsettled"][0]["phase"]=="W"
                print("PASS", mode, "W rejected before R2", flush=True)
                return
            assert (status["state"],status["gate"]) == ("HUMAN",1), str(status)[:250]
            trace = json.loads(conn.execute("SELECT content FROM object WHERE hash=?",
                               (body["W"]["evidence"],)).fetchone()[0])
            assert trace["evidence_refs"] == refs and len(refs) == 1
            assert [t["tool"] for t in trace["tools"]] == ["search_code","read_source","submit_gate"]
            assert len(review.calls) == (8 if mode=="pair" else 2)
            assert report["totals"]["snapshot_reads"] == (6 if mode=="pair" else 2)
            worker = report["phases"]["W"]
            assert (worker["calls"],worker["snapshot_reads"],worker["tools"]) == (1,2,3)
            assert worker["model_requests"] is None and worker["cost_usd"] is None
            print("PASS frozen W", mode, "worker tools=3, independent Pi responses", len(review.calls),flush=True)


if __name__ == "__main__":
    import sys
    if not __debug__:
        raise SystemExit("Assertions required")
    for mode in sys.argv[1:] or ("solo","pair","short","board","forged",*EXTRAS):
        exercise(mode)
