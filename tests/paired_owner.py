"""Confirm scope and delivery separately and resume through the regular owner channels."""
from contextlib import ExitStack, closing
import json
from pathlib import Path
import sqlite3
import subprocess
import tempfile
from uuid import uuid4

from paired_cli import deployment, inspect_request
from paired_shadow import inspect_shadow
from shadow_fixture import shadow_answers
from test_rust_board import Watcher
from test_rust_compat import BIN, RUST


def exercise(board, single=False):
    with ExitStack() as stack:
        root = Path(stack.enter_context(tempfile.TemporaryDirectory()))
        _, _, routes, env, project, _, servers, cfg, save = deployment(root, stack, 4)
        save(cfg)
        need, worker, reviewer = shadow_answers(False)
        servers["worker"].answers = worker
        servers["reviewer"].answers = reviewer
        seen = []
        def inspect(role, index, request):
            first = 1 if role == "worker" else 2
            if index < first:
                return inspect_request(role, index, request)
            assert not request.get("tools")
            raw = next(x["text"] for m in reversed(request["input"]) if m.get("role") == "user"
                       for x in m["content"] if x["type"] == "input_text")
            payload = json.loads(raw)
            inspect_shadow(role,index-first,payload)
            seen.append(payload["phase"])

        for server in servers.values():
            server.inspect = inspect

        def run(*args, error=None):
            p = subprocess.run(args, cwd=root, env=env, capture_output=True, text=True, timeout=180)
            if error:
                assert p.returncode and p.stderr.strip() == error, (p.stdout[:300], p.stderr)
                return
            assert p.returncode == 0, (p.stderr[:400], [s.errors for s in servers.values()])
            return json.loads(p.stdout) if p.stdout.startswith("{") else p.stdout

        def local(*args, **kw):
            return run(RUST, "--project", project, *args, **kw)

        if board:
            w = Watcher()
            stack.callback(w.doCleanups)
            w.setUp()
            w.env.update(GEX_AGENT_ROUTES=str(routes), PATH=f"{w.fx.bin}:{env['PATH']}")
            w.config["review_count"] = 4
            w.state["card"]["description"] = need
            w.save()
            db = w.cfg.with_name("board.sqlite")
            w.cli()
            initial = w.wait()
            notice = next(reversed(w.state["sent"].values()))
        else:
            local("init", "--reviews", "4")
            local("new", need)
            initial = local("run")
            db = project / ".gex/board.sqlite"
        assert initial["state"] == "HUMAN" and initial["gate"] == 1
        # Operate only on disposable fixtures and run the regular CLI after a restart.
        shadow = root / "shadow.sqlite"
        def backup(src, dst):
            with closing(sqlite3.connect(src.as_uri()+"?mode=ro", uri=True)) as a:
                with closing(sqlite3.connect(dst)) as b:
                    a.backup(b)
        backup(db, shadow)
        binary = BIN / "examples/fast_shadow"

        def current(state):
            for _ in range(6):
                st = w.cli() if board else local("run")
                if st["state"] == state:
                    return st
            raise AssertionError((state, st))

        def offered(command, state):
            backup(db, shadow)
            pending = run(binary, command)
            assert pending["state"] == state
            backup(shadow, db)
            st = current(state)
            assert st["rev"] == pending["rev"] and st["question"] == pending["question"]
            return st

        def approve(st, right, wrong, old, result):
            if board:
                current_notice = next(reversed(w.state["sent"].values()))
                assert current_notice != old
                for message, args in [(right, dict(parent_id=old)),
                                      (right, dict(author_id=str(uuid4()))), (wrong, {})]:
                    w.comment(message, **args)
                    assert w.cli() == st
                w.comment(right)
                w.state["card"]["description"] += " changed"
                w.save()
                w.cli(error="SOURCE_CHANGED")
                w.state["card"]["description"] = need
                w.save()
                return current(result), current_notice
            reply = ("reply", st["card"], str(st["rev"]))
            for message in (wrong, "通过", "补充："+right):
                local(*reply, message, error="FAST_CONFIRMATION_REQUIRED")
            updated = local(*reply, right)
            local(*reply, right, error="WRONG_CARD" if result=="FAST_DONE" else "STALE")
            assert updated["state"] == result
            return updated, None

        if single:
            previous = notice if board else None
            f2 = offered("single","FAST_F2")
            assert f2["fast_final_only"] and f2["rev"] == initial["rev"] + 1
        else:
            f1 = offered("offer","FAST_F1")
            assert "确认范围" in f1["question"] and "GOAL_SENTINEL" in f1["question"]
            assert not seen
            ready, previous = approve(f1, "确认范围","确认交付",notice if board else None,"FAST_RUN")
            assert ready["rev"] == f1["rev"] + 1 and not seen
            f2 = offered("finish","FAST_F2")
        assert seen == ["R1","W","R2"]
        assert "确认交付" in f2["question"] and "DRAFT_SENTINEL" in f2["question"]
        done,_ = approve(f2,"确认交付","确认范围",previous,"FAST_DONE")
        assert done["rev"] == f2["rev"] + 1
        backup(db,shadow)
        confirm = "single-confirmed" if single else "confirmed"
        first = run(binary,confirm)
        assert len(first.strip()) == 64 and run(binary,confirm) == first
        import hashlib
        data=(Path(done["folder"])/f"快速交付-V{done['generation']}.zip").read_bytes()
        assert hashlib.sha256(data).hexdigest()==first.strip()
        assert done["fast_archive"] == first.strip() and done["fast_final_only"] is single
        with closing(sqlite3.connect(shadow)) as check:
            assert check.execute("SELECT count(*) FROM decision").fetchone()==(0,)
            assert check.execute("SELECT count(*) FROM attempt WHERE packet IS NOT NULL").fetchone()==(0,)
            path=json.loads(check.execute("SELECT body FROM attempt WHERE head=1").fetchone()[0])["fast_path"]
            if single:
                one, = path["receipts"]
                assert one["rev"] == f2["rev"]
            else:
                one,two = path["receipts"]
                assert one["rev"] == f1["rev"] and two["rev"] == f2["rev"]
                assert one["request"] != two["request"]
            proof = path["evidence"]
            runs=json.loads(check.execute("SELECT content FROM object WHERE hash=?", (proof,)).fetchone()[0])
            assert [r["phase"] for r in runs] == ["R1", "W", "R2"]
            assert len({r["run_id"] for r in runs}) == 3
            assert check.execute("DELETE FROM object WHERE hash=?", (proof,)).rowcount == 1
            check.commit()
        run(binary,confirm,error='Error: "CHANGED"')
        backup(db,shadow)
        with closing(sqlite3.connect(shadow)) as check:
            assert check.execute("DELETE FROM request WHERE id=?",(one["request"],)).rowcount == 1
            check.commit()
        run(binary,confirm,error='Error: "CHANGED"')
        assert [len(s.calls) for s in servers.values()] == [2,4]
        assert not any(s.errors for s in servers.values())
        print("PASS single F2 owner receipt" if single else "PASS independent fast confirmations, two receipts, no standard packet", "board" if board else "local",flush=True)


if __name__ == "__main__":
    exercise(False)
    exercise(True)
    exercise(False,True)
    exercise(True,True)
