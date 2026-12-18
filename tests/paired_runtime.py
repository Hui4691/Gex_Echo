"""Linux candidate equivalents of the pinned runtime suite. Only local test processes."""

import base64
import hashlib
import json
import os
import socket
import struct
import sys
import time
import unittest
from contextlib import suppress
from pathlib import Path

import test_rust_runtime as legacy

WORKER = "gpt-5.5"
REVIEWER = "workbuddy/glm-5.3-flash"

# The stub is mounted in the same namespaces as a live client. No Python
# installation is required in a shipping binary.
HEADER = r"""
import base64,hashlib,json,os,socket,sys,time
from pathlib import Path
from sys import argv
worker="CODEX_HOME" in os.environ
assert all(k not in os.environ for k in (
    "CLAUDECODE","ALMA_TEST","ANTHROPIC_API_KEY","CODEX_API_KEY","OTHER","CODEX_THREAD_ID","GEX_AGENT_ROUTES"))
assert Path.cwd()==Path("/tmp" if worker else "/agent")
assert os.environ.get("GEX_LOCAL")== (None if not worker and argv[1:]==["--version"] else "offline")
assert not Path("/agent/AGENTS.md").exists()
assert not Path("/agent/leaked").exists()
Path("/agent/leaked").touch()
"""
VERSION = r"""
if argv[1:] == ["--version"]:
    print("codex-cli 0.177.4" if worker else "1.4.0")
    sys.exit()
"""
BODY = r"""
if worker:
    assert argv[1]=="exec" and "--ephemeral" in argv and "read-only" in argv and argv[-1]=="-"
    config=Path("/agent/config.toml").read_text()
    assert all(x+"=false" in config for x in ("shell_tool","plugins","hooks","apps","unified_exec"))
    prompt=sys.stdin.read()
    images=[Path(argv[i+1]).read_bytes() for i,v in enumerate(argv) if v=="-i"]
else:
    assert argv[1:3]==["--mode","rpc"] and all(x in argv for x in (
        "--no-tools","--no-session","--no-mcp","--no-extensions","--no-skills","--no-context-files"))
    req=json.loads(sys.stdin.readline())
    prompt=req["message"]
    images=[base64.b64decode(i["data"],validate=True) for i in req.get("images",[])]
body=json.dumps(dict(size=len(prompt),images=[hashlib.sha256(i).hexdigest() for i in images]))
if worker:
    print(json.dumps(dict(type="item.completed",item=dict(type="agent_message",text=body))))
    print(json.dumps(dict(type="turn.completed",usage=dict(input_tokens=9,cached_input_tokens=2,output_tokens=6))))
else:
    rows=list(events(req,argv[argv.index("--model")+1],argv[argv.index("--thinking")+1],body,response_id="demo-"+req["id"]))
    __FAULT__
    for row in rows:
        print(json.dumps(row),flush=True)
"""


class Paired(legacy.Runtime):
    def setUp(self):
        super().setUp()
        self.root.joinpath("AGENTS.md").write_text("fixture-hidden")
        self.root.joinpath("package.json").write_text("{}")
        self.sockets = {}
        for key in ("codex", "pi"):
            sock = self.enterContext(socket.socket(socket.AF_UNIX))
            path = self.root / (key + ".sock")
            sock.bind(str(path))
            path.chmod(0o600)
            sock.listen()
            sock.settimeout(2)
            self.sockets[key] = sock
        self.profile = self.root / "routes.json"
        self.config = {
            "worker": {
                "binary": str(self.root / "codex"),
                "model": WORKER,
                "socket": str(self.root / "codex.sock"),
                "thinking": "high",
            },
            "reviewer": {
                "binary": str(self.root / "pi"),
                "model": REVIEWER,
                "socket": str(self.root / "pi.sock"),
                "thinking": "off",
                "timeout_secs": 12,
                "images": True,
            },
        }
        self.profile.write_text(json.dumps(self.config))
        self.profile.chmod(0o600)
        os.environ.update(GEX_AGENT_ROUTES=str(self.profile), TMPDIR=str(self.root))
        self.event_source = Path(__file__).with_name("paired_events.py").read_text()
        self.install("codex")
        self.install("pi")

    def install(self, name, fault="pass", body=None, version=VERSION):
        code = HEADER + version
        if body is None:
            # Include the pure event generator before executing the command.
            code = self.event_source + "\n" + code + BODY.replace("__FAULT__", fault)
        else:
            code += body
        path = self.root / name
        path.write_text("#!/usr/bin/python3\n" + code)
        path.chmod(0o700)

    def call(self, *args, **kwargs):
        before = set(self.root.iterdir())
        # The pinned upstream suite checks one historical success and three
        # unsafe envelopes. Exercise the production rejection in every case
        # before replaying the original assertion on the offline decoder.
        if kwargs.get("harness") == "claude-code" and "raw" in kwargs:
            super().call("BLOCKED_RUNTIME", **kwargs)
            kwargs["harness"] = "archive-v1"
        result = super().call(*args, **kwargs)
        self.assertEqual(set(self.root.iterdir()), before)
        return result

    def test_isolation_routes_and_images(self):
        self.assertEqual(
            legacy.run(self.root, legacy.RUST, "doctor"),
            {
                "codex": True,
                "pi": True,
                "worker": WORKER,
                "reviewer": REVIEWER,
                "family": "glm",
                "image_declared": True,
                "image_verified": False,
                "provider_verified": False,
                "transport": "paired-v1",
            },
        )
        images = [legacy._tiny_png(30), legacy._tiny_png((0, 255, 0))]
        prompt = "测试" * 20000
        ids, profiles = set(), set()
        for phase in ("W", "R1", "R2"):
            for isolated in (True, False):
                result = self.call(
                    phase=phase,
                    isolated=isolated,
                    prompt=prompt,
                    images=[base64.b64encode(img).decode() for img in images],
                )
                answer = json.loads(result["text"])
                self.assertEqual(answer["size"], len(prompt))
                self.assertEqual(
                    answer["images"], [hashlib.sha256(i).hexdigest() for i in images]
                )
                proof = result["evidence"]
                self.assertEqual(proof["image_sha256"], answer["images"])
                self.assertEqual(proof["binding"], "offline")
                self.assertEqual(proof["phase"], phase)
                self.assertEqual(proof["harness"], "codex" if phase == "W" else "pi")
                self.assertEqual(proof["prompt_sha256"], legacy.protocol.sha(prompt))
                self.assertEqual(
                    proof["text_sha256"], legacy.protocol.sha(result["text"])
                )
                self.assertFalse(proof["provider_verified"])
                self.assertEqual(proof["meter"]["input_tokens"], 9)
                self.assertEqual(proof["meter"]["output_tokens"], 6)
                self.assertNotIn(proof["run_id"], ids)
                ids.add(proof["run_id"])
                self.assertNotIn(proof["profile_sha256"], profiles)
                profiles.add(proof["profile_sha256"])
                self.assertEqual("isolation" in proof, isolated)
                self.assertNotIn("fixture-", str(result))
                if isolated:
                    self.assertIsNone(proof["isolation"]["loaded"])
                    self.assertTrue(proof["isolation"]["isolated"])
                    self.assertEqual(
                        proof["isolation"]["home"], proof["profile_sha256"]
                    )

    def test_cancel_timeout_and_group_cleanup(self):
        self.call("INTERRUPTED", cancel=True)
        child = """
if os.fork()==0:
    s=socket.socket(socket.AF_UNIX)
    s.connect("/endpoint")
    s.sendall(b"child")
time.sleep(30)
"""
        for phase, name in (("W", "codex"), ("R1", "pi")):
            self.install(name, body=child)
            self.call("RUNTIME_TIMEOUT", phase=phase, timeout=500)
            with self.sockets[name].accept()[0] as conn:
                conn.settimeout(2)
                pid, _, _ = struct.unpack(
                    "3i", conn.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12)
                )
                self.assertEqual(conn.recv(5), b"child")
                self.assertEqual(conn.recv(1), b"")
                proc = Path("/proc") / str(pid) / "status"
                # Linux may reap the process while /proc is read.
                with suppress(FileNotFoundError, ProcessLookupError):
                    status = proc.read_text()
                    # EOF can precede exit_state. Only wait if SIGKILL is
                    # already pending or the kernel is reaping a dead task.
                    deadline = time.monotonic() + 0.2
                    while "Z (zombie)" not in status and time.monotonic() < deadline:
                        pending = [
                            int(line.split()[1], 16)
                            for line in status.splitlines()
                            if line.startswith(("SigPnd:", "ShdPnd:"))
                        ]
                        if "X (dead)" not in status:
                            self.assertTrue(any(mask & 0x100 for mask in pending), status)
                        time.sleep(0.002)
                        status = proc.read_text()
                    self.assertIn("Z (zombie)", status)
            self.install(name, version="time.sleep(1.2)\n" + VERSION)
            self.call("RUNTIME_TIMEOUT", phase=phase, timeout=150)

    def test_no_raw_output_or_enabled_server(self):
        self.install("codex", body='print("example enabled")')
        self.call("BLOCKED_RUNTIME")
        self.install(
            "pi",
            body='print("private text",flush=True);print("data",file=sys.stderr);sys.exit(1)',
        )
        self.call("PI_PROTOCOL", phase="R2")

    def test_unavailable_wrong_version_and_wrong_family(self):
        (self.root / "pi").unlink()
        legacy.run(self.root, legacy.RUST, "doctor", error="PI_BINARY")
        self.install("pi", version='print("0.1");sys.exit()\n')
        legacy.run(self.root, legacy.RUST, "doctor", error="PI_VERSION")
        self.install("pi")
        self.config["reviewer"]["model"] = WORKER
        self.profile.write_text(json.dumps(self.config))
        legacy.run(self.root, legacy.RUST, "doctor", error="PI_MODEL_MISMATCH")

    def test_pi_events_and_meter(self):
        foreign = dict(type="result", subtype="success", num_turns=1, is_error=False, result="{}")
        for index in (0, 1):
            body = """print(json.dumps(dict(type="item.completed",item=dict(type="agent_message",text="{}"))))
print(json.dumps(dict(type="turn.completed")))""".splitlines()
            body.insert(index, f"print(json.dumps({foreign!r}))")
            self.install("codex", body="\n".join(body))
            self.call("BLOCKED_RUNTIME", phase="W")
        self.install("codex")

        for code, change in (
            ("PI_PROTOCOL", f"rows.insert(3,{foreign!r})"),
            ("PI_PROTOCOL", "rows.insert(3,dict(type='tool_execution_start'))"),
            ("PI_PROTOCOL", "rows[6]['willRetry']=True"),
            ("PI_PROTOCOL", "rows[0]['id']='wrong'"),
            ("PI_MODEL_MISMATCH", "rows[4]['message']['model']='gpt-5.5'"),
            (
                "PI_RECEIPT",
                "rows[4]['message']['usage'].clear();rows[5]['message']['usage'].clear();rows[6]['messages'][-1]['usage'].clear()",
            ),
        ):
            self.install("pi", fault=change)
            self.call(code, phase="R2")
        self.install("pi", fault="rows[3]['message']['content'][-1]['data']='bad'")
        self.call(
            "PI_IMAGE_MISMATCH",
            phase="R2",
            images=[base64.b64encode(legacy._tiny_png(20)).decode()],
        )


if __name__ == "__main__":
    methods = unittest.defaultTestLoader.getTestCaseNames
    if (
        len(methods(legacy.Runtime)) != 5
        or not set(methods(legacy.Runtime)) <= set(methods(Paired))
        or len(methods(Paired)) != 7
    ):
        sys.exit("Unexpected reference or paired runtime test coverage")
    unittest.main(verbosity=2)
