"""Bridge the original answer fixtures to isolated CLI and Pi RPC test clients."""

import json
import os
from contextlib import ExitStack
from pathlib import Path

from paired_answers import answer
from paired_endpoint import serve
from paired_runtime import BODY, HEADER, REVIEWER, VERSION, WORKER

FETCH = r"""
with socket.socket(socket.AF_UNIX) as channel:
    channel.connect("/endpoint")
    channel.sendall(json.dumps(json.loads(prompt), ensure_ascii=False).encode()+b"\n")
    body=json.loads(channel.makefile("rb").readline())
    if body is None:
        sys.exit(1)
"""


def install(fx):
    stack = fx.enterContext(ExitStack())
    fx.simulation = "engine"
    config = {}

    def respond(request, worker):
        if "cases" in request:
            assert fx.simulation == "learning" and not worker
        if "instruction" in request:
            assert fx.simulation == "evaluation"
        return answer(fx.bin, request, worker)

    source = Path(__file__).with_name("paired_events.py").read_text()
    body = BODY.replace("__FAULT__", "pass")
    marker = "body=json.dumps(dict(size=len(prompt),images=[hashlib.sha256(i).hexdigest() for i in images]))"
    assert body.count(marker) == 1
    body = body.replace(marker, FETCH, 1)
    for name, role, model, effort in (
        ("codex", "worker", WORKER, "high"),
        ("pi", "reviewer", REVIEWER, "off"),
    ):
        binary = fx.bin / name
        binary.write_text(
            "#!/usr/bin/python3\n" + source + "\n" + HEADER + VERSION + body
        )
        binary.chmod(0o700)
        endpoint = fx.home / (role + ".sock")
        config[role] = {
            "binary": str(binary),
            "socket": str(endpoint),
            "model": model,
            "thinking": effort,
        }
        serve(
            stack,
            endpoint,
            lambda request, worker=role == "worker": respond(request, worker),
        )
    config["reviewer"].update(timeout_secs=20, images=True)
    (fx.bin / "package.json").write_text("{}")
    routes = fx.home / "agents.json"
    routes.write_text(json.dumps(config))
    routes.chmod(0o600)
    os.environ["GEX_AGENT_ROUTES"] = str(routes)
