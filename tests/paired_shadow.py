"""Exercise isolated clients on a disposable copy. No product model calls."""
import json
import sqlite3
import subprocess
import tempfile
from contextlib import ExitStack, closing
from pathlib import Path

from export_cases import export_answers
from paired_cli import deployment
from shadow_fixture import shadow_answers
from test_rust_board import Watcher
from test_rust_compat import BIN, RUST


def inspect_shadow(role, index, payload):
    assert (role, index) in {("worker", 0), ("reviewer", 0), ("reviewer", 1)}
    assert set(payload) == {"phase", "step", "contract", "context"}
    assert payload["step"] == "F2"

    ctx = payload["context"]
    if index == 0:
        assert payload["phase"] == ("W" if role == "worker" else "R1")
        assert set(ctx) == {"entries", "scope"}
        blob = repr(payload)
        assert "PLAN_SENTINEL" not in blob and "DRAFT_SENTINEL" not in blob
    else:
        assert payload["phase"] == "R2"
        assert set(ctx) == {"entries", "scope", "plan", "draft"}
        assert "PLAN_SENTINEL" in repr(ctx["plan"])
        assert "DRAFT_SENTINEL" in repr(ctx["draft"])

    assert ctx["entries"]
    assert "GOAL_SENTINEL" in repr(ctx["scope"]["goal"])


def interrupted(invoke, binary, phases, snapshot):
    baseline = snapshot()
    previous = "start"
    pins = set()
    prior_runs = []
    for index, phase in enumerate(("R1", "W", "R2")):
        result = json.loads(invoke(binary, "resume-test", previous))
        pin = result["pin"]
        assert len(pin) == 64 and all(c in "0123456789abcdef" for c in pin)
        assert pin not in pins
        pins.add(pin)
        runs = result["runs"]
        assert runs[:-1] == prior_runs and runs[-1]["phase"] == phase
        assert [proof["phase"] for proof in runs] == phases
        assert len({r["run_id"] for r in runs}) == index + 1
        if index < 2:
            assert result["state"] == ("F2", "F2Review")[index]
            assert result["events"] == index + 4
        assert snapshot() == baseline
        previous, prior_runs = pin, runs
    return result


def exercise(board, export=False, joint=False, two_stops=False, escalate=None, strict=False, intake=None, queue=False, native=False, resume=False):
    with ExitStack() as stack:
        def snapshot():
            with closing(sqlite3.connect((root / "shadow.sqlite").as_uri()+"?mode=ro", uri=True)) as conn:
                return list(conn.iterdump())

        root = Path(stack.enter_context(tempfile.TemporaryDirectory()))
        home, _, routes, env, project, _, servers, _, _ = deployment(root, stack, 4)
        if export:
            need, worker, reviewer, cases = export_answers()
        else:
            if escalate is None:
                escalate = board
            need, worker, reviewer = shadow_answers(escalate)
        if intake:
            items = ["列表加筛选", "修正导出报错"]
            if queue:
                from paired_cli import booking
                items = [label + " " + booking(1)[0] for label in ("ALPHA", "BETA")]
            need += "。另有两项：" + "，".join(items)
            for role in (worker[0], reviewer[0]):
                role["risk"]["track"] = "coupled" if intake == "parent" else "mixed"
                role["risk"]["items"] = items.copy()
            worker[0]["risk"]["items"].reverse()
            if intake == "disagree":
                reviewer[0]["risk"]["items"][0] = "列表"
        servers["worker"].answers = worker
        servers["reviewer"].answers = reviewer
        (home / "AGENTS.md").write_text("NEVER_SEND_07")

        def invoke(*args):
            result = subprocess.run(args, cwd=root, env=env, capture_output=True,
                                    timeout=300, text=True)
            assert result.returncode == 0, (result.stderr, result.stdout[:400])
            return result.stdout

        def local(*args):
            return invoke(RUST, "--project", project, *args)

        if board:
            w = Watcher()
            stack.callback(w.doCleanups)
            w.setUp()
            w.env.update(GEX_AGENT_ROUTES=str(routes), PATH=f"{w.fx.bin}:{env['PATH']}")
            w.config["review_count"] = 4
            if strict:
                w.config["require_all_gates"] = True
            w.state["card"]["description"] = need
            w.save()
            if native:
                from paired_split import native_intake
                proc = native_intake(w, stack)
            w.cli()
            stop = w.wait()
            if native:
                out, err = proc.communicate(timeout=10)
                assert proc.returncode==0 and not err and json.loads(out.splitlines()[-1])["subtype"]=="success"
                assert w.state["comments"][-1]["author_type"]=="agent"
            sent = dict(w.state["sent"])
            db = w.cfg.with_name("board.sqlite")
        else:
            if strict:
                for args in (("--workflow", "v1"), ("--reviews", "1"), ("--reviews", "2")):
                    bad = subprocess.run([RUST, "--project", project, "init", "--require-all-gates", *args],
                                         cwd=root, env=env, capture_output=True, text=True, timeout=30)
                    assert bad.returncode and "BAD_REVIEW_POLICY" in bad.stderr, bad.stderr
                    assert not (project / ".gex").exists()
                local("init", "--require-all-gates")
            elif two_stops and not escalate:
                local("init")
            else:
                local("init", "--reviews", "4")
            if strict:
                cfg = project / ".gex/project.json"
                settings = json.loads(cfg.read_text())
                assert settings.pop("require_all_gates") is True
            local("new", need)
            if strict:
                cfg.write_text(json.dumps(settings))  # The task must keep its frozen policy.
            stop = json.loads(local("run"))
            db = project / ".gex/board.sqlite"
        assert (stop["state"], stop["gate"]) == ("HUMAN", 1), str(stop)[:500]
        if intake:
            assert "route_preview" not in stop and stop["review_gates"] == [1]
            if intake == "disagree":
                assert "intake_preview" not in stop
            else:
                suggestion = stop["intake_preview"]
                assert suggestion["simulation"] is True and suggestion["track"] == intake
                if intake == "separate":
                    assert suggestion["items"] == items and suggestion["requires_owner"] is True
                else:
                    assert suggestion["split_after"] == "approved_G1" and "items" not in suggestion
            if board:
                assert w.cli() == stop and w.state["sent"] == sent
                from paired_split import verify_board_split
                verify_board_split(w, stop, intake, items)
            else:
                assert json.loads(local("status")) == stop
            with closing(sqlite3.connect(db.as_uri() + "?mode=ro", uri=True)) as src:
                assert src.execute("select count(*) from task").fetchone() == (1,)
            assert [len(s.calls) for s in servers.values()] == [1, 2]
            assert all(not s.errors for s in servers.values())
            if not board:
                from paired_separate import verify_separation
                def rejected(*args):
                    bad = subprocess.run([RUST, "--project", project, *args], cwd=root,
                                         env=env, capture_output=True, timeout=30, text=True)
                    assert bad.returncode and "panicked" not in bad.stderr, bad.stderr
                created = verify_separation(db, stop, local, rejected, intake)
                assert [len(s.calls) for s in servers.values()] == [1, 2]
                if queue:
                    from paired_separate import verify_queue
                    verify_queue(created, local, servers)
            if board and queue:
                from paired_split_delivery import verify_deliveries
                verify_deliveries(w, servers, stack, native)
            print("PASS intake", "board" if board else "local", intake, flush=True)
            return
        assert "intake_preview" not in stop
        if strict:
            assert "route_preview" not in stop and stop["review_count"] == 4
            assert stop["require_all_gates"] is True and stop["review_gates"] == [1]
        else:
            preview = stop["route_preview"]
            assert preview["simulation"] is True and preview["current_reviews"] == stop["review_count"] == 4
            assert preview["route"] == {"track": "fast", "requires_opt_in": True, "stops": ["F2"]}
            assert preview["alternative_stops"] == ["F1", "F2"]
            assert stop["review_gates"] == [1] and "仅供比较" in preview["summary"]
        assert [len(s.calls) for s in servers.values()] == [1, 2]
        with closing(sqlite3.connect(db.as_uri() + "?mode=ro", uri=True)) as src:
            with closing(sqlite3.connect(root / "shadow.sqlite")) as dst:
                src.backup(dst)

        if strict:
            initial = snapshot()
            invoke(BIN / "examples/fast_shadow", "locked")
            assert snapshot() == initial
            if board:
                w.config.pop("require_all_gates")
                w.save()
                assert w.cli() == stop and w.state["sent"] == sent
            else:
                assert json.loads(local("status")) == stop
            assert [len(s.calls) for s in servers.values()] == [1, 2]
            assert all(not s.errors for s in servers.values())
            print("PASS locked", "board" if board else "local", flush=True)
            return

        if joint:
            from paired_joint import exercise_pair
            exercise_pair(servers, invoke, BIN / "examples/fast_shadow", snapshot)
            if board:
                assert w.cli() == stop and w.state["sent"] == sent
            else:
                assert json.loads(local("status")) == stop
            assert all(not s.errors for s in servers.values())
            return

        offsets = {"worker": 1, "reviewer": 2}
        phases = []
        bases = []

        def inspect(role, index, request):
            assert not request.get("tools") and "NEVER_SEND_07" not in repr(request)
            content = [x for m in request["input"] if m.get("role") == "user"
                       for x in m["content"]]
            assert all(x["type"] == "input_text" for x in content)
            payload = json.loads(content[-1]["text"])
            inspect_shadow(role, index - offsets[role], payload)
            scope = payload["context"]["scope"]
            assert scope["rules"] == worker[0]["candidate"]["rules"]
            assert scope["feasibility"] == reviewer[1]["analysis"]["feasibility"]
            assert not {"files", "plan", "report", "observations", "check_evidence"} & scope.keys()
            if payload["phase"] != "R2":
                assert all(key not in repr(request) for key in ("PLAN_SENTINEL", "DRAFT_SENTINEL"))
            else:
                assert payload["context"]["plan"] == reviewer[offsets["reviewer"]]["plan"]
                assert payload["context"]["draft"] == worker[offsets["worker"]]["draft"]
            phases.append(payload["phase"])
            bases.append({k: payload["context"][k] for k in ("entries", "scope")})

        for server in servers.values():
            server.inspect = inspect
        binary = BIN / "examples/fast_shadow"
        initial = snapshot()
        if two_stops:
            result = (interrupted(invoke, binary, phases, snapshot) if resume
                      else json.loads(invoke(binary, "two-stops")))
            assert result["state"] == ("Standard(1)" if escalate else "Delivered")
            assert result["events"] == (6 if escalate else 7)
            assert phases == ["R1", "W", "R2"] and bases[0] == bases[1] == bases[2]
            assert [r["phase"] for r in result["runs"]] == phases
            assert len({r["profile_sha256"] for r in result["runs"]}) == 3
            assert snapshot() == initial
            if board:
                assert w.cli() == stop and w.state["sent"] == sent
            else:
                assert json.loads(local("status")) == stop
            assert [len(s.calls) for s in servers.values()] == [2, 4]
            assert all(not s.errors for s in servers.values())
            if resume:
                print("PASS resumed", board, phases, result["state"], flush=True)
            print("PASS two stops", "board" if board else "local", result["state"], flush=True)
            return
        result = json.loads(invoke(binary))
        assert result["state"] == ("Standard(1)" if board else "F2Confirmation"), result["state"]
        assert result["standard"] == 4 and result["events"] == 5
        assert phases == ["R1", "W", "R2"] and bases[0] == bases[1] == bases[2]
        runs = result["runs"]
        assert [r["phase"] for r in runs] == phases
        assert len({r["profile_sha256"] for r in runs}) == 3
        assert all(r["provider_verified"] is False for r in runs)
        print("PASS shadow", "board" if board else "local", result["state"], phases, flush=True)
        if export:
            assert cases[0][2]["impact"] == "local"
            for (plan, draft, review), impact in zip(cases[1:], ("cross_tenant", "batch_partial"), strict=True):
                assert review["impact"] == impact and review["verdict"] == "PASS"
                assert draft["impact"] == "local"
                offsets.update(worker=len(worker), reviewer=len(reviewer))
                worker.append({"draft": draft})
                reviewer.extend([{"plan": plan}, review])
                result = json.loads(invoke(binary))
                assert result["state"] == "Standard(1)" and result["standard"] == 4
                assert result["escalation"] == "NON_LOCAL_IMPACT"
                assert phases[-3:] == ["R1", "W", "R2"]
                assert all(b == bases[0] for b in bases)
                print("PASS export override", impact, flush=True)
            offsets.update(worker=len(worker), reviewer=len(reviewer))
            reviewer.append({"plan": cases[0][0][:1]})
            result = json.loads(invoke(binary))
            assert result["state"] == "INCOMPLETE_UPSTREAM", result["state"]
            assert len(result["runs"]) == 1 and len(phases) == 10 and phases[-1] == "R1"
            assert len(servers["worker"].calls) == 4 and len(servers["reviewer"].calls) == 9
            assert snapshot() == initial and json.loads(local("status")) == stop
            assert all(not s.errors for s in servers.values())
            print("PASS export missing second rule stops before W", flush=True)
            for flag, detail, state, reason in [
                ("sensitive", "shared widget affects tenants", "Standard(1)", "NON_LOCAL_IMPACT"),
                ("missing_evidence", "missing prior version", "Standard(1)", "NO_EVIDENCE"),
                ("scope_changed", "new group needs approval", "ScopeDecision", None),
            ]:
                offsets.update(worker=len(worker), reviewer=len(reviewer))
                reviewer.append({"stop": flag, "reason": detail})
                pos = len(phases)
                early = json.loads(invoke(binary))
                assert early["state"] == state and early["events"] == 3, early
                assert early["escalation"] == reason
                assert phases[pos:] == ["R1"] == [r["phase"] for r in early["runs"]]
                assert len(servers["worker"].calls) == offsets["worker"]
                assert len(servers["reviewer"].calls) == offsets["reviewer"] + 1
                assert all(not s.errors for s in servers.values())
                assert snapshot() == initial and json.loads(local("status")) == stop
                print("PASS planning veto before W", flag, flush=True)
            for changes, state, reason in [
                ({"impact": "cross_tenant"}, "Standard(1)", "NON_LOCAL_IMPACT"),
                ({"evidence": []}, "Standard(1)", "NO_EVIDENCE"),
                ({"scope_changed": True}, "ScopeDecision", None),
            ]:
                offsets.update(worker=len(worker), reviewer=len(reviewer))
                worker.append({"draft": dict(cases[0][1], **changes)})
                reviewer.append({"plan": cases[0][0]})
                pos = len(phases)
                early = json.loads(invoke(binary))
                assert early["state"] == state and early["events"] == 4, early["state"]
                assert early["escalation"] == reason
                assert phases[pos:] == ["R1", "W"]
                assert [r["phase"] for r in early["runs"]] == phases[pos:]
                assert all(not s.errors for s in servers.values())
                assert snapshot() == initial and json.loads(local("status")) == stop
                print("PASS before R2", reason or state, flush=True)
            return
        if not board:
            # Reuse G1's first response ID on F2 and prove W is never called.
            server = servers["reviewer"]
            server.replay = True
            server.answers.append(reviewer[2])
            server.inspect = lambda role, index, req: inspect(role, 2, req)
            replay = json.loads(invoke(binary))
            assert replay["state"] == "PI_RESPONSE_REUSED", replay["state"]
            assert replay["events"] == 2 and phases[3:] == ["R1"]
            print("PASS rejected reused G1 response", flush=True)
        assert snapshot() == initial
        if board:
            # Invalidate the binding while the first F2 request is in flight.
            def revoke(role, index, request):
                assert index == 4
                inspect(role, 2, request)
                with closing(sqlite3.connect(root / "shadow.sqlite")) as dst, dst:
                    assert dst.execute("DELETE FROM binding WHERE actor='local'").rowcount == 1

            servers["reviewer"].answers.append(reviewer[2])
            servers["reviewer"].inspect = revoke
            rejected = json.loads(invoke(binary))
            assert rejected == {"state": "NOT_AVAILABLE", "calls": 1, "events": 2}
            assert phases[3:] == ["R1"]
            print("PASS revoked during F2 planning, no draft", flush=True)
        else:
            # A completed W/R1 pair alone does not establish that R2 was verified.
            with closing(sqlite3.connect(root / "shadow.sqlite")) as dst, dst:
                assert dst.execute(
                    "UPDATE invocation SET context='stale' WHERE phase='R2'"
                ).rowcount == 1
            bad = subprocess.run([binary], cwd=root, env=env, capture_output=True,
                                 text=True, timeout=30)
            assert bad.returncode and "UNBOUND_SOURCE" in bad.stderr, bad.stderr
            assert phases[3:] == ["R1"]
            print("PASS stale R2 invocation, no new call", flush=True)
        count = [len(s.calls) for s in servers.values()]
        if board:
            assert w.cli() == stop and w.state["sent"] == sent
        else:
            assert json.loads(local("status")) == stop
        assert [len(s.calls) for s in servers.values()] == count
        assert all(not s.errors for s in servers.values())


def locked_rounds():
    # Reuse one-review responses so the project's explicit policy, not model
    # risk, accounts for the four distinct approvals.
    from paired_cli import pair
    from paired_board import exercise as board_rounds
    with tempfile.TemporaryDirectory() as tmp, ExitStack() as stack:
        pair(Path(tmp), RUST, stack, reviews=4, strict=True)
    board_rounds(4, strict=True)
    print("PASS locked low-risk responses through all gates", flush=True)


if __name__ == "__main__":
    from paired_intake import grouped_rounds
    grouped_rounds()
    exercise(True, intake="separate", native=True)
    for native in (False, True):
        exercise(True, intake="separate", native=native, queue=True)
    exercise(False, intake="separate", queue=True)
    locked_rounds()
    exercise(False, joint=True)
    exercise(True, joint=True)
    exercise(False)
    exercise(True)
    exercise(False, export=True)
    for board in (False, True):
        for intake in ("separate", "parent", "disagree"):
            exercise(board, intake=intake)
        exercise(board, strict=True)
        for escalate in (False, True):
            exercise(board, two_stops=True, escalate=escalate)
        exercise(board, two_stops=True, resume=True)
