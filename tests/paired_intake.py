"""Scope decisions must precede design, without changing later review groups."""
from contextlib import ExitStack
import json
from pathlib import Path
import sqlite3
import subprocess
import tempfile

from paired_cli import deployment
from test_rust_board import Watcher
from test_rust_compat import RUST


def exercise(board, reviews, intake):
    with ExitStack() as stack:
        root = Path(stack.enter_context(tempfile.TemporaryDirectory()))
        _, _, routes, env, project, need, servers, _, _ = deployment(root, stack, 1)
        if intake == "separate":
            items = ["列表增加筛选", "导出失败时更正提示"]
            need += "。另有两件事：" + "，".join(items)
        for server in servers.values():
            risk = server.answers[0]["risk"]
            if intake == "separate":
                risk.update(track="mixed", items=items)
            else:
                risk.update(track="coupled")

        def local(*args):
            result = subprocess.run([RUST, "--project", project, *args], cwd=root, env=env,
                                    capture_output=True, timeout=300, text=True)
            assert result.returncode == 0, (result.stderr, result.stdout[:400])
            return result.stdout

        if board:
            w = Watcher()
            stack.callback(w.doCleanups)
            w.setUp()
            w.env.update(GEX_AGENT_ROUTES=str(routes), PATH=f"{w.fx.bin}:{env['PATH']}")
            w.config["review_count"] = reviews
            w.state["card"]["description"] = need
            w.save()
            w.cli()
            status = w.wait()
            db = w.cfg.with_name("board.sqlite")
        else:
            local("init", "--reviews", str(reviews))
            local("new", need)
            status = json.loads(local("run"))
            db = project / ".gex/board.sqlite"

        for gate in ((1, 4) if reviews == 1 else (1, 2, 4)):
            assert (status["gate"], status["state"]) == (gate, "HUMAN"), (gate, status["gate"], status["state"])
            check_intake_stop(status, reviews, gate, intake)
            if gate == 1:
                assert status["risk"]["intake_track"] == intake
                if intake == "separate":
                    assert status["intake_preview"]["items"] == items
            assert (w.cli() if board else json.loads(local("status"))) == status
            assert [len(s.calls) for s in servers.values()] == [gate, 2*gate + int(gate == 4)]
            if board:
                w.comment("通过")
                status = w.cli()
                if gate < 4:
                    status = w.wait()
            else:
                status = json.loads(local("reply", status["card"], str(status["rev"]), "通过"))
        assert status["state"] == "CLOSED"
        assert [len(s.calls) for s in servers.values()] == [4, 9]
        assert all(not s.errors for s in servers.values())
        with sqlite3.connect(db.as_uri()+"?mode=ro", uri=True) as conn:
            assert conn.execute("select count(*) from task").fetchone() == (1,)
        conn.close()
        print("PASS grouped intake", "board" if board else "local", reviews, intake, flush=True)


def check_intake_stop(status, reviews, gate, intake):
    groups = {1: {1: [1], 4: [2, 3, 4]}, 2: {1: [1], 2: [2], 4: [3, 4]}}
    assert status["review_gates"] == groups[reviews][gate]
    assert status["review_count"] == reviews
    if gate == 1:
        assert status["intake_preview"]["track"] == intake
    else:
        assert "intake_preview" not in status


def grouped_rounds():
    for count in (1, 2):
        for board in (False, True):
            exercise(board, count, "parent" if board == (count == 1) else "separate")
