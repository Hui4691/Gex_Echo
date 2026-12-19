"""Owner selection, deliberate breach and repair, using only synthetic responses."""
from contextlib import ExitStack, closing
from copy import deepcopy
import json
from pathlib import Path
import sqlite3
import subprocess
import tempfile
from uuid import uuid4

from paired_board import attach
from paired_cli import deployment, inspect_request
from test_rust_board import Watcher
from test_rust_compat import RUST
from trial_choice import ALT, CLAIM, FINAL


def configure(servers):
    worker, reviewer = servers["worker"], servers["reviewer"]
    w, r = worker.answers, reviewer.answers
    arb = dict(verdict="ARBITRATION", claim=CLAIM, alternative=ALT,
               source="row1", quote="已有共享日历",
               tradeoff="仅提交时检查会延迟告知冲突，提前预查需多读一次。",
               counterexample="两个窗口先后选择同一时段。", switch_when="重复尝试成本高时增加预查。")
    # The first redraft still omits the selected check. R2 must cite the
    # owner's actual selection, not the alternative it proposed earlier.
    missed = deepcopy(w[1])
    fixed = deepcopy(w[1])
    for draft, step in [(missed, CLAIM), (fixed, ALT)]:
        files = draft["candidate"]["files"]
        assert CLAIM in files["sequence.md"]
        files["sequence.md"] = files["sequence.md"].replace(CLAIM, step + FINAL)
    worker.answers = [w[0], w[1], missed, fixed]
    issue = dict(base="T1", source="answer/1", quote=ALT, failure="已占用的时段到提交时才提示冲突，选择时没有预查")
    revise = dict(verdict="REVISE", findings=[issue])
    plan = deepcopy(r[2])
    plan["plan"][0]["step"] = "选择已占用时段，再提交"
    plan["plan"][0]["expected"] = "选择时预查，提交时再次核对并保留首单"
    reviewer.answers = [*r[:3], arb, plan, revise, plan, deepcopy(r[3])]

    def inspect(role, index, request):
        prior = 1 if role == "worker" else 2
        inspect_request(role, index if index < prior else prior + index % prior, request)
        if index < 2 * prior:
            return
        texts = [v["text"] for m in request["input"] if m.get("role") == "user"
                 for v in m["content"] if v["type"] == "input_text"]
        payload = json.loads(texts[-1])
        answer, = payload["clarifications"]
        assert ALT in answer["answer"] and CLAIM not in answer["answer"]
        if payload["phase"] == "R1":
            assert "两个窗口先后选择" not in texts[-1] and CLAIM not in texts[-1]
        if payload["phase"] != "R2":
            return
        assert payload["plan"] == plan["plan"]
        seq = payload["candidate"]["files"]["sequence.md"]
        if index == 5:
            assert CLAIM in seq and ALT not in seq
        else:
            assert index == 7 and ALT in seq and CLAIM not in seq
            (key, finding), = payload["findings"].items()
            assert "answer/1" in finding and ALT in finding
            reviewer.answers[index]["rechecks"] = {
                key: dict(observation="T1", actual="预查有提示，提交复核后仅首单生效")}

    worker.inspect = reviewer.inspect = inspect


def configure_reselection(servers, expired=False):
    """The owner chooses the other option twice, reversing the initial decision."""
    configure(servers)
    worker, reviewer = servers["worker"], servers["reviewer"]
    worker.answers[2], worker.answers[3] = worker.answers[3], worker.answers[2]
    r = reviewer.answers
    if expired:
        # Reuse the finding that cites ALT even after the owner withdrew it.
        r[7] = deepcopy(r[5])
    r[5] = dict(r[3], claim=ALT, alternative=CLAIM)
    r[6] = deepcopy(r[2])

    def inspect(role, index, request):
        n = 1 if role == "worker" else 2
        inspect_request(role, index if index < n else n + index % n, request)
        if index < 2 * n:
            return
        raw = [v["text"] for m in request["input"] if m.get("role") == "user"
               for v in m["content"] if v["type"] == "input_text"][-1]
        payload = json.loads(raw)
        wanted, stale = (CLAIM, ALT) if index >= 3 * n else (ALT, CLAIM)
        answer, = payload["clarifications"]
        assert wanted in answer["answer"] and stale not in answer["answer"]
        if payload["phase"] == "R1":
            assert "candidate" not in payload and stale not in raw

    worker.inspect = reviewer.inspect = inspect


def exercise(board, reselect=False, expired=False):
    def setup(servers):
        if reselect:
            configure_reselection(servers, expired)
        else:
            configure(servers)

    with ExitStack() as stack:
        if board:
            w = Watcher()
            stack.callback(w.doCleanups)
            w.setUp()
            _, counts = attach(w, 4, stack, setup)
            w.save()
            first = w.wait()
            assert first["state"] == "HUMAN" and first["gate"] == 1
            w.comment("通过")
            w.cli()
            st = w.wait()
        else:
            root = Path(stack.enter_context(tempfile.TemporaryDirectory()))
            _, _, _, env, project, need, servers, _, _ = deployment(root, stack, 4)
            setup(servers)

            def counts():
                assert not any(s.errors for s in servers.values())
                return tuple(len(s.calls) for s in servers.values())

            def invoke(*args, error=None):
                result = subprocess.run([RUST, "--project", project, *args],
                                        cwd=root, env=env, capture_output=True, text=True, timeout=120)
                if error:
                    assert result.returncode and result.stderr.strip() == error, result.stderr
                else:
                    assert result.returncode == 0, result.stderr
                    return result.stdout

            invoke("init", "--reviews", "4")
            invoke("new", need)
            first = json.loads(invoke("run"))
            assert first["state"] == "HUMAN" and first["gate"] == 1
            st = json.loads(invoke("reply", first["card"], str(first["rev"]), "通过"))
        assert (st["state"], st["gate"], counts()) == ("ARBITRATION", 2, (2, 4)), str(st)[:400]
        assert st["directions"] == {"选择当前方案": CLAIM, "选择另一方向": ALT}
        if board:
            assert "选择另一方向" in w.state["comments"][-1]["content"]
            old = next(reversed(w.state["sent"].values()))
            w.comment("选择另一方向", author_id=str(uuid4()))
            w.comment("通过")
            assert w.cli() == st and counts() == (2, 4)
            w.comment("选择另一方向")
            assert w.cli()["state"] == "WORK"
            final = w.wait()
            w.comment("通过", parent_id=old)
            assert w.cli() == final
        else:
            reply = ("reply", st["card"], str(st["rev"]))
            invoke(*reply, "通过", error="BAD_ACTION")
            assert json.loads(invoke("status")) == st and counts() == (2, 4)
            final = json.loads(invoke(*reply, "选择另一方向"))
            invoke(*reply, "选择当前方案", error="STALE")
            assert json.loads(invoke("status")) == final
        if reselect:
            assert (final["state"], counts()) == ("ARBITRATION", (3, 6)), str(final)[:400]
            assert final["directions"] == {"选择当前方案": ALT, "选择另一方向": CLAIM}
            if board:
                w.comment("选择另一方向")
                assert w.cli()["state"] == "WORK"
                final = w.wait()
            else:
                latest = ("reply", final["card"], str(final["rev"]))
                final = json.loads(invoke(*latest, "选择另一方向"))
                invoke(*latest, "选择当前方案", error="STALE")
                assert json.loads(invoke("status")) == final
        if expired:
            assert (final["state"], final["detail"], counts()) == ("BLOCKED_RUNTIME", "UNBOUND_REVISION", (4, 8))
            assert final["generation"] == st["generation"] + 2
            # Retry count is internal to the ledger, not part of the public card.
            db_path, = root.rglob("board.sqlite")
            with closing(sqlite3.connect(db_path.as_uri() + "?mode=ro", uri=True)) as db:
                assert db.execute("SELECT gen, retries FROM attempt WHERE head=1").fetchall() == [
                    (final["generation"], 0)
                ]
                assert db.execute("SELECT count(*) FROM attempt WHERE state='REDEFINED' AND packet IS NOT NULL").fetchone() == (2,)
            print("PASS no rewrite on former choice", flush=True)
            return
        assert (final["state"], final["gate"], counts()) == ("HUMAN", 2, (4, 8)), str(final)[:400]
        assert final["generation"] == st["generation"] + 2 and "directions" not in final
        label = "reselection" if reselect else "repair"
        print("PASS arbitration", label, "board" if board else "local", counts(), flush=True)



def selected_file_only():
    """A selected draft is available by ID to W but is not a signed input."""
    with ExitStack() as stack:
        root = Path(stack.enter_context(tempfile.TemporaryDirectory()))
        _, _, _, env, project, need, servers, _, _ = deployment(root, stack, 4)
        worker, reviewer = servers["worker"], servers["reviewer"]
        original = worker.answers[1]
        repaired = deepcopy(original)
        files = original["candidate"]["files"]
        files["sequence.md"] += "\nSEQUENCE_ONLY"
        files["design.md"] += "\nLARGE_ONLY_" + "x" * 12288
        final = repaired["candidate"]["files"]
        final["sequence.md"] = final["sequence.md"].replace(CLAIM, CLAIM + FINAL)
        r = reviewer.answers
        configure(servers)
        worker.answers = [worker.answers[0], original, None, repaired]
        reviewer.answers = [*reviewer.answers[:4], r[2], r[3]]

        def inspect(role, index, request):
            limit = 2 if role == "worker" else 4
            inspect_request(role, index if index < limit else (1 if role == "worker" else index-2), request)
            if index < limit:
                return
            texts = [v["text"] for m in request["input"] if m.get("role") == "user"
                     for v in m["content"] if v["type"] == "input_text"]
            payload = json.loads(texts[-1])
            assert "LARGE_ONLY_" not in texts[-1]
            answer, = payload["clarifications"]
            assert CLAIM in answer["answer"] and ALT not in answer["answer"]
            if role == "reviewer":
                assert "returned" not in payload and "SEQUENCE_ONLY" not in texts[-1]
                assert "本关上版稿" not in str(payload.get("directory", []))
            elif index == 2:
                assert "returned" not in payload and "SEQUENCE_ONLY" not in texts[-1]
                key, = [row["id"] for row in payload["directory"]
                        if row["title"] == "本关上版稿 sequence.md"]
                worker.answers[index] = dict(verdict="READ", ids=[key])
            else:
                assert payload["returned"]["files"] == {"sequence.md": files["sequence.md"]}

        worker.inspect = reviewer.inspect = inspect

        def invoke(*args):
            result = subprocess.run([RUST, "--project", project, *args], cwd=root, env=env,
                                    capture_output=True, text=True, timeout=120)
            assert not any(s.errors for s in servers.values())
            assert result.returncode == 0, result.stderr
            return result.stdout

        invoke("init", "--reviews", "4")
        invoke("new", need)
        first = json.loads(invoke("run"))
        st = json.loads(invoke("reply", first["card"], str(first["rev"]), "通过"))
        assert st["state"] == "ARBITRATION"
        after = json.loads(invoke("reply", st["card"], str(st["rev"]), "选择当前方案"))
        assert (after["state"], after["gate"]) == ("HUMAN", 2), str(after)[:400]
        assert (len(worker.calls), len(reviewer.calls)) == (4, 6)
        print("PASS selected draft read one of three files, no review exposure", flush=True)


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Assertions required")
    selected_file_only()
    exercise(False)
    exercise(True)
    exercise(False, reselect=True)
    exercise(True, reselect=True)
    exercise(False, reselect=True, expired=True)
