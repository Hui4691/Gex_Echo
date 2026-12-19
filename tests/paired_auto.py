"""Exercise automatic routing with the actual CLI, no helper staging or database writes."""
from contextlib import ExitStack, closing
from pathlib import Path
import hashlib
import json
import sqlite3
import subprocess
import tempfile

from paired_cli import deployment, inspect_request
from paired_shadow import inspect_shadow
from shadow_fixture import shadow_answers
from test_rust_board import Watcher
from test_rust_compat import RUST


def exercise(board, policy, reviews=4, veto=False, locked=False):
    with ExitStack() as stack:
        root = Path(stack.enter_context(tempfile.TemporaryDirectory()))
        _, _, routes, env, project, _, servers, cfg, save = deployment(root, stack, reviews)
        save(cfg)
        need, worker, reviewer = shadow_answers(veto)
        servers["worker"].answers = worker + ([worker[0]] if veto else [])
        servers["reviewer"].answers = reviewer + (reviewer[:2] if veto else [])
        seen = []

        def inspect(role, i, request):
            first = 1 if role == "worker" else 2
            if i < first:
                return inspect_request(role, i, request)
            if i >= 2 * first:
                assert veto and "DRAFT_SENTINEL" not in repr(request)
                return
            raw = next(x["text"] for m in reversed(request["input"]) if m.get("role") == "user"
                       for x in m["content"] if x["type"] == "input_text")
            payload = json.loads(raw)
            inspect_shadow(role, i-first, payload)
            seen.append(payload["phase"])

        for server in servers.values():
            server.inspect = inspect

        def local(*args):
            p = subprocess.run([RUST, "--project", project, *args], cwd=root, env=env,
                               capture_output=True, text=True, timeout=180)
            assert p.returncode == 0, (p.stderr[:300], [s.errors for s in servers.values()])
            return json.loads(p.stdout) if p.stdout.startswith("{") else p.stdout

        if board:
            w = Watcher()
            stack.callback(w.doCleanups)
            w.setUp()
            w.env.update(GEX_AGENT_ROUTES=str(routes), PATH=f"{w.fx.bin}:{env['PATH']}")
            w.config["review_count"] = reviews
            w.config["project"]["fast_review"] = policy
            w.config["require_all_gates"] = locked
            w.state["card"]["description"] = need
            w.save()
            db = w.cfg.with_name("board.sqlite")
        else:
            local("init", "--reviews", str(reviews))
            path = project / ".gex/project.json"
            settings = json.loads(path.read_text())
            settings["project"]["fast_review"] = policy
            settings["require_all_gates"] = locked
            path.write_text(json.dumps(settings))
            db = project / ".gex/board.sqlite"
            local("new", need)
            # A later default must not change this task's policy.
            settings["project"]["fast_review"] = "both" if policy == "final" else "final"
            path.write_text(json.dumps(settings))

        def wait(expected, msg=None):
            if not board:
                st = local("reply", current["card"], str(current["rev"]), msg) if msg else local("run")
                assert st["state"] == expected, (expected, st["state"], st.get("detail"))
                return st
            if msg:
                w.comment(msg)
            for _ in range(20):
                st = w.cli()
                if st["state"] == expected and w.state["card"]["status"] in ("done", "in_review"):
                    return st
                assert st["state"] not in ("CLOSED", "BLOCKED_RUNTIME", "ARBITRATION")
            raise AssertionError((expected, st["state"]))

        if locked:
            current = wait("HUMAN")
            assert current["require_all_gates"] and not seen
        else:
            msg = None
            if policy == "both":
                current = wait("FAST_F1")
                assert not seen and "确认范围" in current["question"]
                if board:
                    assert len(w.state["sent"]) == 1
                    assert w.cli()["rev"] == current["rev"] and not seen
                else:
                    assert local("run")["rev"] == current["rev"] and not seen
                msg = "确认范围"
            current = wait("HUMAN" if veto else "FAST_F2", msg)
            assert seen == ["R1", "W", "R2"]
            if veto:
                assert current["gate"] == 1 and current["require_all_gates"]
                assert current["review_count"] == 4 and current["generation"] > 1
            else:
                assert "确认交付" in current["question"]
                assert (w.cli() if board else local("run"))["rev"] == current["rev"]
                current = wait("FAST_DONE", "确认交付")
                package = Path(current["folder"]) / f"快速交付-V{current['generation']}.zip"
                assert hashlib.sha256(package.read_bytes()).hexdigest() == current["fast_archive"]
                assert current["fast_final_only"] == (policy == "final")
        with closing(sqlite3.connect(db.as_uri()+"?mode=ro", uri=True)) as read:
            assert not read.execute("SELECT 1 FROM attempt WHERE packet IS NOT NULL").fetchone()
            task, = read.execute("SELECT id FROM task").fetchone()
            assert read.execute("SELECT count(*) FROM pi_response").fetchone() == ((2 if locked else 6 if veto else 4),)
        report = w.cli("usage", task) if board else local("evolution", "usage", task)
        assert report["totals"]["calls"] == (3 if locked else 9 if veto else 6)
        assert not report["totals"]["request_conflict"]
        assert report["billing"]["unsettled"] == []
        if locked:
            assert "F2" not in report["gates"]
        else:
            fast = report["gates"]["F2"]
            assert fast["calls"] == 3 and fast["prompt_bytes"] > 0
            assert [c["phase"] for c in report["calls"] if c["gate"] == "F2"] == ["R1", "W", "R2"]
        assert [len(s.calls) for s in servers.values()] == ([1,2] if locked else [3,6] if veto else [2,4])
        assert not any(s.errors for s in servers.values())
        if board:
            assert len(w.state["sent"]) == (1 if locked else 1 + int(policy=="both") + int(not veto)), len(w.state["sent"])
        print("PASS automatic", "board" if board else "local", policy, reviews, current["state"], flush=True)


if __name__ == "__main__":
    from concurrent.futures import ProcessPoolExecutor
    from multiprocessing import get_context

    with ProcessPoolExecutor(max_workers=4, mp_context=get_context("spawn")) as pool:
        checks = []
        for channel in (False, True):
            checks.extend([
                pool.submit(exercise, channel, "final"),
                pool.submit(exercise, channel, "both", 2),
                pool.submit(exercise, channel, "both", 1, veto=True),
                pool.submit(exercise, channel, "final", locked=True),
            ])
        for result in checks:
            result.result()
