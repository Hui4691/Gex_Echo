"""G1 clarification must invalidate the plan without weakening role isolation."""
from contextlib import ExitStack
from copy import deepcopy
import json
from pathlib import Path
import subprocess
import tempfile
from types import SimpleNamespace
from uuid import uuid4

from paired_worker import (RUST, Watcher, attach, deployment, reviewer_setup,
                           sources, worker_setup)
from paired_short import short_read

QUESTION = "允许选择起止不同但部分重叠的时段吗？"
ANSWER = "只使用固定时段，同一时段不能重复占用。"
OLD_STEP = "核实两个时段部分重叠时的处理"


def configure(servers):
    """Each generation gets a fresh set of scripted replies and read receipts."""
    receipts = set()
    for gen in range(2):
        fixtures = {k: SimpleNamespace(answers=deepcopy(v.answers))
                    for k, v in servers.items()}
        if gen == 0:
            plan, result = fixtures["reviewer"].answers[:2]
            plan["plan"][0]["step"] = OLD_STEP
        worker_setup(fixtures["worker"], "short")
        reviewer_setup(fixtures, "short")
        if gen == 0:
            result.clear()
            result.update(verdict="NEEDS_INPUT", question=QUESTION)
        for key, fixture in fixtures.items():
            short_read(fixture)
            server = servers[key]
            if not gen:
                server.rounds = []
            server.rounds.append(fixture)

    def bind(server, width):
        server.answers = [None] * (2 * width)

        def inspect(role, index, request):
            gen, step = divmod(index, width)
            fixture = server.rounds[gen]
            if step % 3 == 0:
                raw = next(v["text"] for m in reversed(request["input"])
                           if m.get("role") == "user" for v in m["content"]
                           if v["type"] == "input_text")
                data = json.loads(raw)
                assert "访客提交预约" in raw
                assert not any(ref in str(request) for ref in receipts)
                if gen:
                    assert data["clarifications"] == [dict(question=QUESTION, answer=ANSWER)]
                    assert OLD_STEP not in raw
                else:
                    assert ANSWER not in raw
                if data["phase"] == "R2":
                    assert (data["plan"][0]["step"] == OLD_STEP) == (gen == 0)
            fixture.inspect(role, step, request)
            server.answers[index] = fixture.answers[step]
            if step % 3 == 1:
                out = next(x["output"] for x in reversed(request["input"])
                           if x["type"] == "function_call_output")
                ref = json.loads(out[1]["text"] if isinstance(out, list) else out)["evidence_ref"]
                assert ref and ref not in receipts
                receipts.add(ref)

        server.inspect = inspect

    bind(servers["worker"], 3)
    bind(servers["reviewer"], 6)


def check(status, counts, gen):
    assert counts() == (3 * gen, 6 * gen)
    assert (status["generation"], status["gate"]) == (gen, 1)
    if gen == 1:
        assert status["state"] == "NEEDS_INPUT" and status["question"] == QUESTION
    else:
        assert status["state"] == "HUMAN"


def local(stack):
    root = Path(stack.enter_context(tempfile.TemporaryDirectory()))
    _, _, _, env, project, need, servers, cfg, save = deployment(root, stack, 4)
    configure(servers)
    for route in cfg.values():
        route["investigation"] = "g1-mcp-v1"
    save(cfg)

    def counts():
        assert not any(s.errors for s in servers.values())
        return tuple(len(s.calls) for s in servers.values())

    def cli(*args, error=None):
        p = subprocess.run([RUST, "--project", project, *args], cwd=root, env=env,
                           text=True, capture_output=True, timeout=120)
        if error:
            assert p.returncode and p.stderr.strip() == error, p.stderr
        else:
            assert not p.returncode, p.stderr
            if p.stdout.startswith("{"):
                return json.loads(p.stdout)

    cli("init", "--reviews", "4")
    code = sources(project)
    cli("new", need)
    code.write_text("/* LIVE_CANARY */")
    stop = cli("run")
    check(stop, counts, 1)
    reply = ("reply", stop["card"], str(stop["rev"]))
    cli(*reply, "通过", error="NOT_READY")
    cli(*reply, "补充：", error="EMPTY_ANSWER")
    check(stop, counts, 1)
    final = cli(*reply, "补充：" + ANSWER)
    cli(*reply, "补充：允许部分重叠", error="STALE")
    check(final, counts, 2)


def board(stack):
    w = Watcher()
    stack.callback(w.doCleanups)
    w.setUp()
    cfg, counts = attach(w, 4, stack, configure)
    for route in cfg.values():
        route["investigation"] = "g1-mcp-v1"
    Path(w.env["GEX_AGENT_ROUTES"]).write_text(json.dumps(cfg))
    code = sources(w.fx.root)
    w.save()
    stop = w.wait()
    check(stop, counts, 1)
    code.write_text("/* LIVE_CANARY */")
    notice = next(reversed(w.state["sent"].values()))
    w.comment("补充：" + ANSWER, author_id=str(uuid4()))
    assert w.cli() == stop
    check(stop, counts, 1)
    w.comment("补充：" + ANSWER)
    w.cli()
    final = w.wait()
    check(final, counts, 2)
    w.comment("通过", parent_id=notice)
    assert w.cli() == final
    check(final, counts, 2)


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Assertions required")
    for case in (local, board):
        with ExitStack() as stack:
            case(stack)
        print("PASS", case.__name__, "R2 clarification, fresh plan and receipts", flush=True)
