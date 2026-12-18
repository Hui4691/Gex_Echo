"""Offline handover from the archived protocol simulator to a Pi-only reader."""

import json
import socket
from contextlib import suppress

from paired_transition import check_transition


def prepare_reader(root, pi):
    # Fail on any fresh invocation of the legacy simulator or the worker.
    for name in ("legacy-demo", "codex"):
        program = root / "bin" / name
        program.write_text('#!/bin/sh\n: >"$0.called"\nexit 1\n')
        program.chmod(0o700)
    worker = root / "worker.sock"
    sink = socket.socket(socket.AF_UNIX)
    sink.bind(str(worker))
    worker.chmod(0o600)
    sink.listen()
    sink.setblocking(False)
    gateway = root / "gateway"
    gateway.chmod(0o600)
    path = root / "agents.json"
    routes = {
        "worker": {
            "binary": str(root / "bin/codex"),
            "socket": str(worker),
            "model": "gpt-5.5",
            "thinking": "high",
        },
        "reviewer": {
            "binary": pi,
            "socket": str(gateway),
            "model": "workbuddy/glm-5.3-flash",
            "thinking": "off",
            "timeout_secs": 60,
            "images": True,
        },
    }
    path.write_text(json.dumps(routes))
    path.chmod(0o600)
    return str(path), sink


def verify_reader(root, gate, sink):
    with sink, suppress(BlockingIOError):
        conn, _ = sink.accept()
        conn.close()
        raise AssertionError("unexpected worker request")
    assert not list((root / "bin").glob("*.called"))
    if gate == 4:
        assert not (root / "new.json").exists()
    else:
        before, after, reviewed = [
            json.loads((root / (name + ".json")).read_bytes())
            for name in ("old", "new", "reviewed")
        ]
        check_transition(before, after, gate)
        assert reviewed["state"]["state"] == "HUMAN"
        assert after["state"]["generation"] == reviewed["state"]["generation"]
        assert after["receipt"]["routes"] != before["receipt"]["routes"]
        assert after["receipt"]["retired"] == reviewed["receipt"]["retired"]
    print(f"G{gate} paired reader, no worker or legacy calls")
