"""Synthetic fast veto followed by a fresh standard G1 in an isolated database."""
from contextlib import ExitStack, closing
import json
from pathlib import Path
import sqlite3
import subprocess
import tempfile

from paired_cli import deployment
from paired_inquiry import sources
from shadow_fixture import shadow_answers
from test_rust_compat import BIN, RUST
from test_rust_board import Watcher


def exercise(board, missing=False, reviews=4, durable=False):
    with ExitStack() as stack:
        root = Path(stack.enter_context(tempfile.TemporaryDirectory()))
        _, _, routes, env, project, _, servers, cfg, save = deployment(root, stack, reviews)
        save(cfg)
        need, worker, reviewer = shadow_answers(True)
        def read(line):
            return dict(verdict="OPEN", purpose="核对当前实现", items=[dict(id="C1", start=line, end=line)])
        servers["worker"].answers = [read(1), *worker, worker[0]]
        servers["reviewer"].answers = [read(2), *reviewer, *reviewer[:2]]
        seen = []
        def inspect(role, index, request):
            raw = repr(request)
            assert "LIVE_CANARY" not in raw
            if index < (3 if role == "worker" else 5):
                return
            phase = "W" if role == "worker" else ("R1" if index == 5 else "R2")
            assert "DRAFT_SENTINEL" not in raw and "PLAN_SENTINEL" not in raw
            assert ("WORK_ONLY" in raw) == (phase == "W"), phase
            assert ("PLAN_ONLY" in raw) == (phase == "R1"), phase
            assert ("REVIEW_VETO" in raw) == (phase == "W"), phase
            seen.append(phase)
        for server in servers.values():
            server.inspect = inspect
        def run(*args):
            p = subprocess.run(args, cwd=root, env=env, capture_output=True, text=True, timeout=180)
            assert p.returncode == 0, (p.stderr[:400], [s.errors for s in servers.values()])
            return json.loads(p.stdout) if p.stdout.startswith("{") else p.stdout
        def local(*args):
            return run(RUST, "--project", project, *args)
        if board:
            w = Watcher()
            stack.callback(w.doCleanups)
            w.setUp()
            w.env.update(GEX_AGENT_ROUTES=str(routes), PATH=f"{w.fx.bin}:{env['PATH']}")
            w.config["review_count"] = 4
            w.state["card"]["description"] = need
            w.save()
            project = w.fx.root
            db_path = w.cfg.with_name("board.sqlite")
        else:
            local("init", "--reviews", str(reviews))
            db_path = project / ".gex/board.sqlite"
        code = sources(project)
        code.write_text("// WORK_ONLY\n// PLAN_ONLY\n")
        if board:
            w.cli()
            initial = w.wait()
            sent = dict(w.state["sent"])
        else:
            local("new", need)
            initial = local("run") if reviews == 4 else local("status")
        if reviews != 4:
            assert initial["state"] == "WORK" and initial["gate"] == 1
            with closing(sqlite3.connect(db_path.as_uri()+"?mode=ro", uri=True)) as src:
                with closing(sqlite3.connect(root / "shadow.sqlite")) as dst:
                    src.backup(dst)
            pending = run(BIN / "examples/fast_shadow", "bundle")
            assert pending["review_count"] == reviews and pending["gate"] == 2
            assert [len(s.calls) for s in servers.values()] == [2,3]
            db_path = root / "shadow.sqlite"
        code.write_text("// LIVE_CANARY")
        assert reviews != 4 or initial["state"] == "HUMAN" and initial["route_preview"]["route"]["track"] == "fast", initial["state"]
        with closing(sqlite3.connect(db_path.as_uri()+"?mode=ro", uri=True)) as src:
            previous, = src.execute("SELECT version FROM task").fetchone()
            generation, = src.execute("SELECT gen FROM attempt WHERE head=1").fetchone()
            with closing(sqlite3.connect(root / "shadow.sqlite")) as dst:
                if reviews == 4:
                    src.backup(dst)
                frozen = list(dst.iterdump())
        if board and not missing:
            env["HOME"] = w.env["HOME"]
        if durable:
            assert not missing and reviews == 4
            reset = run(BIN / "examples/fast_shadow", "escalate")
            assert reset["generation"] > generation and reset["version"] != previous
            with closing(sqlite3.connect(root / "shadow.sqlite")) as src:
                with closing(sqlite3.connect(db_path)) as dst:
                    src.backup(dst)
                old=json.loads(src.execute("SELECT body FROM attempt WHERE head=1").fetchone()[0])
                assert old["veto_archive"]
                assert src.execute("DELETE FROM object WHERE hash=?", (old["veto_archive"],)).rowcount == 1
                src.commit()
            p=subprocess.run([BIN / "examples/fast_shadow","escalate"],cwd=root,env=env,text=True,capture_output=True,timeout=30)
            assert p.returncode and p.stderr.strip()=='Error: "CHANGED"',p.stderr
            result = w.wait() if board else local("run")
            assert result["state"]=="HUMAN" and result["gate"]==1 and result["generation"]==reset["generation"]
            assert result["review_count"]==4 and result["require_all_gates"]
            assert "route_preview" not in result  # the public CLI only offers eligible shortcuts
            with closing(sqlite3.connect(db_path.as_uri()+"?mode=ro",uri=True)) as src:
                with closing(sqlite3.connect(root / "shadow.sqlite")) as dst:
                    src.backup(dst)
            assert run(BIN / "examples/fast_shadow","veto-status")["route"]["track"]=="standard"
            assert sorted(seen)==["R1","R2","W"],seen
            assert [len(s.calls) for s in servers.values()]==[4,7]
            with closing(sqlite3.connect(db_path)) as db:
                assert db.execute("SELECT count(*) FROM attempt WHERE packet IS NOT NULL").fetchone()==(0,)
                body=json.loads(db.execute("SELECT body FROM attempt WHERE head=1").fetchone()[0])
                for role,count in [("W",1),("R1",1),("R2",0)]:
                    evidence=json.loads(db.execute("SELECT content FROM object WHERE hash=?",(body[role]["evidence"],)).fetchone()[0])
                    assert sum(r.get("action")=="REUSE" and r["gate"]==1 for r in evidence["usage"]["reads"])==count
            print("PASS durable veto restarted from sealed evidence", "board" if board else "local",flush=True)
            return
        result = run(BIN / "examples/fast_shadow", "fallback")
        if missing:
            assert result["state"] == "BLOCKED_RUNTIME", result
            assert result["detail"] == "RESEARCH_SNAPSHOT_UNAVAILABLE", result
            assert seen == [] and [len(s.calls) for s in servers.values()] == [3, 5]
            assert w.cli() == initial and w.state["sent"] == sent
            print("PASS missing frozen archive stopped before standard calls", flush=True)
            return
        assert result["state"] == "HUMAN" and result["gate"] == 1 and result["review_count"] == 4, result
        assert result["generation"] > generation and result["version"] != previous
        assert result["require_all_gates"] and result["route_preview"]["route"]["track"] == "standard"
        summary = result["fast_restart"]
        assert summary["simulation"] and summary["reason"] == "REVIEW_VETO"
        assert summary["detail"] == reviewer[3]["reason"]
        assert summary["reopened"] == {"W": 1, "R1": 1, "R2": 0}, summary
        assert sorted(seen) == ["R1", "R2", "W"], seen
        assert [len(s.calls) for s in servers.values()] == [4, 7]
        assert not any(s.errors for s in servers.values())
        with closing(sqlite3.connect((root / "shadow.sqlite").as_uri()+"?mode=ro", uri=True)) as db:
            assert list(db.iterdump()) == frozen
        assert result["packet"] is None and result["review_gates"] == [1]
        assert not (root / "handoff.zip").exists()
        if board:
            assert w.cli() == initial and w.state["sent"] == sent
        else:
            assert local("status") == initial
        if reviews != 4:
            assert run(BIN / "examples/fast_shadow", "occupied").strip() == "blocked"
            assert [len(s.calls) for s in servers.values()] == [4, 7]
            print("PASS bundled G1 reused before G2 only", reviews, flush=True)
            return
        print("PASS isolated G1 restart, same-role frozen code, fresh review, no inherited approval", "board" if board else "local", flush=True)


def exercise_scope(phase):
    expected = {
        "R1": (1, 3, 1),
        "W": (2, 3, 2),
        "R2": (2, 4, 3),
    }
    assert phase in expected, phase

    def sqlite_dump(path):
        uri = path.resolve().as_uri() + "?mode=ro"
        with closing(sqlite3.connect(uri, uri=True)) as connection:
            return list(connection.iterdump())

    with ExitStack() as stack:
        root = Path(stack.enter_context(tempfile.TemporaryDirectory()))
        _, _, routes, env, project, _, servers, cfg, save = deployment(root, stack, 4)
        save(cfg)

        need, worker, reviewer = shadow_answers(True)
        detail = "新增组织是否应纳入可见范围？"
        if phase == "R1":
            reviewer[2] = {"stop": "scope_changed", "reason": detail}
        elif phase == "W":
            worker[1] = {"draft": {"scope_changed": True, "reason": detail}}
        else:
            reviewer[3].update(scope_changed=True, reason=detail)

        servers["worker"].answers = worker
        servers["reviewer"].answers = reviewer

        def cli(*args):
            completed = subprocess.run(
                [str(RUST), "--project", str(project), *args],
                cwd=root,
                env=env,
                timeout=180,
                text=True,
                capture_output=True,
            )
            assert completed.returncode == 0, (completed.stdout, completed.stderr)
            return completed

        cli("init", "--reviews", "4")
        cli("new", need)
        status_before = json.loads(cli("run").stdout)
        assert status_before["state"] == "HUMAN" and status_before["gate"] == 1
        board_db = project / ".gex/board.sqlite"
        shadow_db = root / "shadow.sqlite"

        source_uri = board_db.resolve().as_uri() + "?mode=ro"
        with closing(sqlite3.connect(source_uri, uri=True)) as source:
            with closing(sqlite3.connect(shadow_db)) as destination:
                source.backup(destination)

        shadow_before = sqlite_dump(shadow_db)

        from paired_shadow import inspect_shadow
        def inspect(role, index, request):
            assert not request.get("tools") and "NEVER_SEND_07" not in repr(request)
            content = [x for m in request["input"] if m.get("role") == "user"
                       for x in m["content"]]
            assert all(x["type"] == "input_text" for x in content)
            payload = json.loads(content[-1]["text"])
            inspect_shadow(role, index - (1 if role == "worker" else 2), payload)
            assert payload["context"]["scope"]["rules"] == worker[0]["candidate"]["rules"]
        for server in servers.values():
            server.inspect = inspect
        shadow_binary = Path(BIN) / "examples" / "fast_shadow"
        def attempt():
            proc = subprocess.run([shadow_binary, "scope"], cwd=root, env=env,
                                  timeout=180, text=True, capture_output=True)
            assert proc.returncode == 0, (proc.stderr, [x.errors for x in servers.values()])
            return json.loads(proc.stdout)

        result = attempt()
        assert attempt() == result
        worker_calls, reviewer_calls, runs = expected[phase]
        head = result["notice"]["head"]
        assert len(head) == 64 and all(c in "0123456789abcdef" for c in head)
        assert result == {"notice": {"state": "ScopeDecision", "phase": phase, "head": head,
                                    "detail": detail, "simulation": True, "requires_owner": True},
                          "runs": runs}, result
        assert sqlite_dump(board_db) == shadow_before
        assert not (root / "handoff.zip").exists()
        assert sqlite_dump(shadow_db) == shadow_before
        assert json.loads(cli("status").stdout) == status_before

        assert not servers["worker"].errors
        assert not servers["reviewer"].errors
        assert len(servers["worker"].calls) == worker_calls
        assert len(servers["reviewer"].calls) == reviewer_calls

        print("PASS scope", phase)


if __name__ == "__main__":
    exercise(False)
    exercise(True)
    exercise(True, missing=True)
    exercise(False, reviews=1)
    exercise(False, reviews=2)
    exercise(False,durable=True)
    exercise(True,durable=True)
    for phase in ("R1", "W", "R2"):
        exercise_scope(phase)
