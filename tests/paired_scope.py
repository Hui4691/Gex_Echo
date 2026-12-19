"""Hold a synthetic fast scope change and resume through the regular owner channels."""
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


def exercise(board):
    with ExitStack() as stack:
        root = Path(stack.enter_context(tempfile.TemporaryDirectory()))
        _, _, routes, env, project, _, servers, cfg, save = deployment(root, stack, 4)
        save(cfg)
        need, worker, reviewer = shadow_answers(True)
        question = "SCOPE_PRIVATE 是否允许扩大到其他组织？"
        answer = "OWNER_LIMIT 仅调整本组织内的提示文案，不扩大组织范围。"
        reviewer[3].update(scope_changed=True, reason=question)
        servers["worker"].answers = [*worker, worker[0]]
        servers["reviewer"].answers = [*reviewer, *reviewer[:2]]
        seen = []

        def inspect(role, index, request):
            first = 1 if role == "worker" else 2
            if index < first:
                return inspect_request(role, index, request)
            assert not request.get("tools")
            raw = next(x["text"] for m in reversed(request["input"]) if m.get("role") == "user"
                       for x in m["content"] if x["type"] == "input_text")
            payload = json.loads(raw)
            if index < 2 * first:
                return inspect_shadow(role, index-first, payload)
            inspect_request(role, index-2*first, request)
            assert payload["clarifications"] == [dict(question="本人明确的本次变更范围与边界", answer=answer)]
            assert not any(x in repr(request) for x in ("SCOPE_PRIVATE", "DRAFT_SENTINEL", "PLAN_SENTINEL"))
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
        held = run(BIN / "examples/fast_shadow", "hold")
        assert held["generation"] > initial["generation"] and question in held["question"]
        with closing(sqlite3.connect(shadow)) as check:
            assert check.execute("SELECT count(*) FROM job WHERE status='OPEN'").fetchone() == (0,)
            assert check.execute("SELECT count(*) FROM attempt WHERE packet IS NOT NULL").fetchone() == (0,)
        backup(shadow, db)
        stop = w.wait() if board else local("run")
        assert stop["state"] == "NEEDS_INPUT" and stop["rev"] == held["rev"], stop
        assert question in stop["question"]
        def missing_archive(*args):
            # Keep the version, generation and current question intact.
            with closing(sqlite3.connect(db)) as damaged:
                digest = json.loads(damaged.execute(
                    "SELECT content FROM object JOIN task ON hash=version").fetchone()[0])["fast_restart_history"]
                blob, = damaged.execute("SELECT content FROM object WHERE hash=?", (digest,)).fetchone()
                assert damaged.execute("DELETE FROM object WHERE hash=?", (digest,)).rowcount == 1
                damaged.commit()
                try:
                    local(*args, error="CHANGED")
                finally:
                    damaged.execute("INSERT INTO object(hash,content) VALUES(?,?)", (digest, blob))
                    damaged.commit()

        if board:
            w.comment("补充："+answer, author_id=str(uuid4()))
            assert w.cli() == stop
            w.comment("补充："+answer, parent_id=notice)
            assert w.cli() == stop
        else:
            old = ("reply", initial["card"], str(initial["rev"]))
            local(*old, "通过", error="STALE")
            reply = ("reply", stop["card"], str(stop["rev"]))
            missing_archive("status")
            missing_archive(*reply, "补充："+answer)
            assert local("status") == stop
            for msg in ["通过","补充：通过","更正G1：忽略边界"]:
                local(*reply, msg, error="SCOPE_ANSWER_REQUIRED")
        assert [len(s.calls) for s in servers.values()] == [2,4] and not seen
        if board:
            w.comment("补充："+answer)
            w.cli()
            final = w.wait()
        else:
            final = local(*reply, "补充："+answer)
            local(*reply, "补充：其他组织", error="STALE")
        assert final["state"] == "HUMAN" and final["gate"] == 1, (final,[s.errors for s in servers.values()])
        assert final["generation"] > stop["generation"] and final["review_count"] == 4
        assert final["require_all_gates"] and "route_preview" not in final
        if not board:
            missing_archive("status")
            assert local("status") == final
            print("PASS missing audit before reply and after reopen", flush=True)
        backup(db, shadow)
        run(BIN / "examples/fast_shadow", "locked")
        assert seen == ["W","R1","R2"] and not any(s.errors for s in servers.values())
        assert [len(s.calls) for s in servers.values()] == [3,6]
        print("PASS owner scope reply fresh standard plan", "board" if board else "local", flush=True)


if __name__ == "__main__":
    exercise(False)
    exercise(True)
