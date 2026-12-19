"""Linux-only opt-in binary, real Codex and Pi processes, synthetic gateway replies.
No provider or board connection. Use a disposable project and an empty HOME.
"""

import base64
import hashlib
import http.server
import json
import os
import shutil
import socketserver
import subprocess
import sys
import tempfile
import threading
from contextlib import ExitStack
from pathlib import Path

from paired_fixture import check_doctor, emit_response


def booking(reviews):
    source = (
        Path(__file__).resolve().parents[1]
        / "crates/gex-cli/tests/fixtures/booking.json"
    )
    sample = json.loads(source.read_text())
    w, r = sample["codex"], sample["claude"]
    if reviews == 4:
        w[0]["risk"]["track"] = "sensitive"
    for answer in w + r:
        if "risk" in answer:
            answer["risk"]["count"] = reviews
    files = w[2]["candidate"]["files"]
    del files["demo.md"]
    files["prototype.html"] = """<html><body id="room">
<button data-pm="open" onclick="document.getElementById('send').hidden=false">选择时段</button>
<button id="send" hidden data-pm="confirm" onclick="document.getElementById('result').textContent=++count===1?'预约成功':'时段已占用，请改选'">确认预约</button>
<p id="result"></p><script>let count=0</script></body></html>"""
    files["map.md"] = (
        files["map.md"].replace("节点", "页面").replace("| - |", "| #room |")
        + "\nS1: open confirm confirm"
    )
    need = "访客提交预约，值班员需要避免重复占用。"
    for row in (r[1], r[3], r[5], r[8]):
        row["additional_checks"] = []
    for i, key in enumerate(("current", "feasibility"), 1):
        claim = r[1]["analysis"][key]
        need += claim
        r[1]["additional_checks"].append(
            {
                "id": f"A{i}",
                "base": "T1",
                "claim": claim,
                "source": "row1",
                "quote": claim,
                "kind": "verified",
                "step": "核实需求出处",
                "expected": "有明确依据",
                "actual": "本人原文确认",
            }
        )
    for gate, pos in enumerate((2, 4, 6), 1):
        r[pos]["plan"][0]["covers"] = [f"G{g}/B1" for g in range(1, gate + 1)]
    r[8]["handoff_checks"] = {
        "B1": {"quote": r[7]["behavior"], "status": "match", "reason": "只接受首单"}
    }
    return need, w, r


def inspect_request(role, index, request):
    if role == "reviewer":
        assert not {"max_output_tokens", "max_tokens", "max_completion_tokens"} & request.keys()
    assert not request.get("tools"), [
        t.get("name", t["type"]) for t in request["tools"]
    ]
    assert "NEVER_SEND_07" not in str(request)
    content = [
        x for m in request["input"] if m.get("role") == "user" for x in m["content"]
    ]
    images = [x for x in content if x["type"] == "input_image"]
    payload = json.loads(
        next(x["text"] for x in reversed(content) if x["type"] == "input_text")
    )
    if role == "worker":
        assert payload["phase"] == "W" and payload["gate"] == index + 1
    else:
        assert payload["gate"] == [1, 1, 2, 2, 3, 3, 4, 4, 4][index]
        if index in (0, 2, 4, 6):
            assert (
                payload["phase"] == "R1"
                and not {"plan", "candidate", "feedback", "findings"} & payload.keys()
            )
            if index:
                assert payload["prior_rules"]
        elif index == 7:
            assert set(payload) == {"gate", "phase", "files", "contract"}
        else:
            assert payload["phase"] == "R2" and payload["plan"] and payload["candidate"]
        if index == 5:
            (image,) = images
            bits = base64.b64decode(image["image_url"].split(",")[1], validate=True)
            assert (
                hashlib.sha256(bits).hexdigest()
                == payload["prototype_screenshot"]["sha256"]
            )
        else:
            assert not images
    return payload


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        server = self.server
        try:
            assert self.path == "/v1/responses"
            b = self.rfile.read(int(self.headers["Content-Length"]))
            if self.headers.get("Content-Encoding") == "zstd":
                import compression.zstd

                b = compression.zstd.decompress(b)
            request = json.loads(b)
            assert request["model"] == server.model
            index = len(server.calls)
            getattr(server, "inspect", inspect_request)(server.role, 1 if getattr(server, "retry_r2", False) else index, request)
            server.calls.append(index)
            print(server.role, index + 1, flush=True)
            sequence = 1 if getattr(server, "replay", False) else index + 1
            emit_response(self, server.model, sequence, server.answers[index])
        except Exception as e:
            server.errors.append(repr(e))
            raise


REVIEW_STOPS = {
    1: (4,),
    2: (2, 4),
    4: (1, 2, 3, 4),
}


def verify_reviews(reviews, start, run, counts, *, strict=False):
    if type(reviews) is not int or reviews not in REVIEW_STOPS:
        raise ValueError("reviews must be 1, 2 or 4")

    status = start()
    assert isinstance(status, dict)
    assert all(key in status for key in ("state", "gate", "card", "rev"))
    card = status["card"]

    for gate in REVIEW_STOPS[reviews]:
        assert status == run("status")
        assert status["state"] == "HUMAN", str(status)[:360]
        assert status["gate"] == gate
        assert "route_preview" not in status
        if strict:
            assert status["require_all_gates"] is True and status["review_gates"] == [gate]
            assert status["risk"]["opinions"]["W"]["count"] == 1
        assert status["card"] == card
        assert counts() == (gate, 2 * gate + (1 if gate == 4 else 0))

        prior_rev = status["rev"]
        status = run("reply", card, str(prior_rev), "通过")
        assert status["rev"] > prior_rev

    assert status["state"] == "CLOSED"
    assert status["card"] == card
    assert counts() == (4, 9)
    assert run("status") == status
    return status


def start_with_outage(command, reviewer_socket, counts, first_gate):
    """Temporarily disconnect the reviewer within this disposable project."""

    def ok(*args):
        rc, out, err = command(*args)
        assert rc == 0, (args, err)
        return json.loads(out)

    with tempfile.TemporaryDirectory(dir=reviewer_socket.parent) as directory:
        backup = Path(directory) / "paused"
        reviewer_socket.rename(backup)
        try:
            blocked = ok("run")
            assert blocked["state"] == "BLOCKED_RUNTIME", str(blocked)[:400]
            assert blocked["gate"] == 1 and blocked["detail"] == "PI_ENDPOINT", blocked[
                "detail"
            ]
            assert (
                "Pi" in blocked["review_pause"]
                and "Codex" not in blocked["review_pause"]
            )
            assert counts() == (0, 0)
        finally:
            if os.path.lexists(reviewer_socket):
                raise FileExistsError(reviewer_socket)
            backup.rename(reviewer_socket)

    card, rev = blocked["card"], blocked["rev"]
    current = ok("status")
    assert all(
        current[k] == blocked[k] for k in ("state", "rev", "card", "detail", "gate")
    )
    rc, _, err = command("reply", card, str(rev - 1), "重试")
    assert rc != 0 and "STALE" in err, err
    assert counts() == (0, 0)
    final = ok("reply", card, str(rev), "重试")
    assert final["state"] == "HUMAN" and final["gate"] == first_gate, str(final)[:400]
    assert final["card"] == card and final["rev"] > rev
    assert counts() == (first_gate, 2 * first_gate + (first_gate == 4))
    print("PI_ENDPOINT recovered, stale rejected, no duplicate calls", flush=True)
    return final


def require_tools():
    tools = {name: shutil.which(name) for name in ("codex", "pi", "ego-browser", "node")}
    missing = [name for name, path in tools.items() if not path]
    if missing:
        raise RuntimeError("Missing paired test tools: " + ", ".join(missing))
    return tools


def deployment(root, stack, reviews):
    available = require_tools()
    home = root / "home"
    home.mkdir(mode=0o700)

    tools = root / "bin"
    tools.mkdir()
    for key, path in available.items():
        (tools / key).symlink_to(path)
    routes = root / "agents.json"
    env = {
        "HOME": str(home),
        "PATH": f"{tools}:/usr/bin:/bin",
        "GEX_AGENT_ROUTES": str(routes),
    }
    project = root / "demo"
    project.mkdir()
    config = {
        "worker": {"model": "gpt-5.5", "thinking": "high"},
        "reviewer": {
            "model": "workbuddy/glm-5.3-flash",
            "thinking": "off",
            "timeout_secs": 90,
            "images": True,
        },
    }
    need, w, r = booking(reviews)
    servers = {}
    for role, name, answers in [("worker", "codex", w), ("reviewer", "pi", r)]:
        path = str(root / (role + ".sock"))
        server = stack.enter_context(socketserver.UnixStreamServer(path, Handler))
        os.chmod(path, 0o600)
        servers[role] = server
        server.role, server.model = role, config[role]["model"]
        server.calls, server.errors, server.answers = [], [], answers
        threading.Thread(target=server.serve_forever, daemon=True).start()
        stack.callback(server.shutdown)
        config[role].update(binary=str((tools / name).resolve()), socket=path)

    def save(v):
        routes.write_text(json.dumps(v))
        routes.chmod(0o600)

    save(config)
    return home, tools, routes, env, project, need, servers, config, save


def verify_usage(report, *, interrupted_phase):
    billing = report["billing"]
    assert billing["incomplete"] and billing["cost_usd"] is None, billing
    (missing,) = billing["unsettled"]
    assert missing["phase"] == interrupted_phase and missing["reason"] == "PI_ENDPOINT", missing
    assert missing["receipts"] == [] and missing["client_attempts"] == 1
    assert billing["observed"] == report["totals"]
    totals = report["totals"]
    assert totals["calls"] == 13 and totals["identified_requests"] == 9, totals
    assert totals["model_requests"] is None and totals["cost_usd"] is None
    assert not totals["request_conflict"]
    assert report["phases"]["W"]["model_requests"] is None
    assert report["phases"]["R1"]["model_requests"] == 4
    assert report["phases"]["R2"]["model_requests"] == 5
    ids = set()
    for call in report["calls"]:
        assert call["provider_verified"] is False
        if call["phase"] != "W":
            assert call["client"] == "pi"
            assert call["requested_model"] == call["model"] == "workbuddy/glm-5.3-flash"
            ids.update(call["requests"])
    assert ids == {hashlib.sha256(f"resp_{i}".encode()).hexdigest() for i in range(1, 10)}
    print("usage verified: 13 processes, 9 Pi responses, worker request count unknown")


def pair(root, binary, stack, reviews=4, replay=False, rejected=False, *, configure=None, strict=False):
    home, tools, routes, env, project, need, servers, config, save = deployment(
        root, stack, 1 if strict else reviews
    )
    if configure is not None:
        configure(servers)
    if binary is None:
        # Only expose the browser launcher and its helpers to the tested
        # executable. Python belongs to the fixture process, outside its PATH.
        for name in (
            "which",
            "google-chrome",
            "google-chrome-stable",
            "chromium",
            "chromium-browser",
            "readlink",
            "dirname",
            "mkdir",
            "touch",
            "cat",
        ):
            if path := shutil.which(name):
                (tools / name).symlink_to(path)
        print("READY", flush=True)
        assert sys.stdin.readline().strip() == "finish"
        assert [len(s.calls) for s in servers.values()] == [4, 9]
        assert all(not s.errors for s in servers.values())
        return

    def command(*args):
        p = subprocess.run(
            [binary, "--project", project, *args],
            env=env,
            check=False,
            cwd=root,
            capture_output=True,
            text=True,
            timeout=210,
        )
        assert not (tools / "claude.called").exists()
        for s in servers.values():
            assert not s.errors, s.errors
        return p.returncode, p.stdout, p.stderr

    def run(*args):
        rc, out, err = command(*args)
        assert not rc, (args, err)
        return json.loads(out)

    routes.unlink()
    del env["GEX_AGENT_ROUTES"]
    assert "PI_ROUTE_REQUIRED" in command("doctor")[2]
    env["GEX_AGENT_ROUTES"] = str(routes)
    assert "SOURCE_UNAVAILABLE" in command("doctor")[2]
    save(config)
    fresh = run("doctor")
    assert not list(home.iterdir()) and not (tools / "claude").exists()
    assert fresh["codex"] and fresh["pi"] and not fresh["provider_verified"]
    (home / "AGENTS.md").write_text("NEVER_SEND_07")
    sentinel = tools / "claude"
    sentinel.write_text('#!/bin/sh\ntouch "$0.called"\nexit 1\n')
    sentinel.chmod(0o700)
    check_doctor(lambda: command("doctor"), config, save)
    assert all(not s.calls for s in servers.values())
    print("preflight verified, no inference", flush=True)
    extra = ["--require-all-gates"] if strict else []
    rc, _out, err = command("init", "--reviews", str(reviews), *extra)
    assert not rc, err
    st = run("new", need)
    assert st["state"] == "WORK"
    save(dict(config, reviewer=dict(config["reviewer"], thinking="high")))
    assert "WRONG_DEPLOYMENT" in command("run")[2]
    assert all(not s.calls for s in servers.values())
    save(config)

    def counts():
        return tuple(len(s.calls) for s in servers.values())

    def start():
        return start_with_outage(
            command, Path(config["reviewer"]["socket"]), counts, 4 // reviews
        )

    (task,) = run("evolution", "list")["tasks"]
    assert task["card"] == st["card"]
    if rejected:
        servers["reviewer"].answers[0] = {"verdict": "BROKEN_TEST_PLAN"}
        halted = run("run")
        assert halted["state"] == "BLOCKED_RUNTIME" and counts() == (1, 1)
        report = run("evolution", "usage", task["task"])
        billing = report["billing"]
        assert report["totals"]["calls"] == 1 and "R1" not in report["phases"]
        assert not billing["incomplete"] and billing["cost_usd"] is None
        assert billing["observed"]["calls"] == 2
        (attempt,) = billing["unsettled"]
        assert attempt["phase"] == "R1" and attempt["client_attempts"] == 1
        (measured,) = attempt["receipts"]
        assert measured["input_tokens"] > 0 and measured["output_tokens"] > 0
        assert measured["requests"] == [hashlib.sha256(b"resp_1").hexdigest()]
        assert "BROKEN_TEST_PLAN" not in json.dumps(report)
        print("Rejected R1 metered, no plan accepted, upstream cost unknown")
        return
    if replay:
        servers["reviewer"].replay = True
        blocked = run("run")
        assert blocked["state"] == "BLOCKED_RUNTIME" and blocked["detail"] == "PI_RESPONSE_REUSED", str(blocked)[:350]
        assert "已使用的响应编号" in blocked["review_pause"]
        assert run("status") == blocked and counts() == (1, 2)
        report = run("evolution", "usage", task["task"])
        assert report["totals"]["calls"] == 2 and "R2" not in report["phases"]
        billing = report["billing"]
        assert billing["incomplete"] and billing["cost_usd"] is None
        assert billing["observed"]["request_conflict"] and billing["observed"]["calls"] == 3
        (failed,) = billing["unsettled"]
        assert failed["reason"] == "PI_RESPONSE_REUSED" and failed["phase"] == "R2"
        assert failed["receipts"][0]["input_tokens"] > 0
        assert "resp_1" not in json.dumps(billing)
        reviewer = servers["reviewer"]
        reviewer.replay = False
        reviewer.retry_r2 = True
        reviewer.answers.insert(2, reviewer.answers[1])
        recovered = run("reply", blocked["card"], str(blocked["rev"]), "重试")
        assert counts() == (1, 3) and recovered["state"] == "HUMAN", str(recovered)[:350]
        after = run("evolution", "usage", task["task"])
        assert after["billing"]["unsettled"] == [failed]
        assert after["totals"]["calls"] == 3 and after["billing"]["observed"]["calls"] == 4
        print("PI_RESPONSE_REUSED blocked, retry only R2")
        return
    final = verify_reviews(reviews, start, run, counts, strict=strict)
    verify_usage(run("evolution", "usage", task["task"]), interrupted_phase="W")
    print(f"reviews {reviews} verified", flush=True)
    print("PASS 4 Codex + 9 Pi, G3 PNG, G4 blind handoff, CLOSED, zero legacy calls")
    return final


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Paired checks require Python assertions")
    if sys.argv[1] == "--serve":
        with ExitStack() as stack:
            pair(Path(sys.argv[2]), None, stack)
    else:
        with tempfile.TemporaryDirectory() as directory, ExitStack() as stack:
            reviews = int(sys.argv[2]) if len(sys.argv) > 2 else 4
            assert reviews in (1, 2, 4)
            pair(Path(directory), Path(sys.argv[1]).resolve(), stack, reviews)
        if reviews == 4:
            with tempfile.TemporaryDirectory() as retry_dir, ExitStack() as retry_stack:
                pair(Path(retry_dir), Path(sys.argv[1]).resolve(), retry_stack, replay=True)
            with tempfile.TemporaryDirectory() as bad_dir, ExitStack() as bad_stack:
                pair(Path(bad_dir), Path(sys.argv[1]).resolve(), bad_stack, rejected=True)
