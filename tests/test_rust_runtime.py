"""Use only test executables, dummy variables and synthetic PNGs."""
import base64
import json
import os
import sys
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from gex_echo.runtime import protocol
from gex_echo.runtime.probe import _tiny_png
from test_rust_compat import BIN, RUST, run

CLIENT=BIN/"examples/client"
STUB=r'''
import base64,hashlib,json,os,sys
from pathlib import Path
from sys import argv

def emit(**row):
    print(json.dumps(row))

def check_env():
    assert "CODEX_THREAD_ID" not in os.environ and "ALMA_TEST" not in os.environ
    assert "CLAUDECODE" not in os.environ
    assert Path.cwd().name=="work"
    if "CODEX_HOME" in os.environ:
        assert "ANTHROPIC_API_KEY" not in os.environ
        assert "CODEX_API_KEY" in os.environ
    else:
        assert "ANTHROPIC_API_KEY" in os.environ and "CODEX_API_KEY" not in os.environ
    if "GIT_CEILING_DIRECTORIES" in os.environ:
        assert "OTHER" not in os.environ
        assert Path.home().name=="home"

check_env()
if argv[1]=="mcp":
    assert argv[2]=="list" and "features.hooks=false" in argv
    if "mcp_servers.sample.enabled=false" not in argv:
        print("sample  enabled")
    sys.exit()
if argv[1]=="exec":
    assert "--ephemeral" in argv and "read-only" in argv and "features.plugins=false" in argv
    assert "mcp_servers.sample.enabled=false" in argv and argv[-1]=="-"
    prompt=sys.stdin.read()
    images=[Path(argv[i+1]).read_bytes() for i,v in enumerate(argv) if v=="-i"]
else:
    assert argv[1]=="-p" and "--strict-mcp-config" in argv and "--no-session-persistence" in argv
    assert argv[argv.index("--tools")+1]==""
    content=json.load(sys.stdin)["message"]["content"]
    prompt=content[-1]["text"]
    images=[base64.b64decode(row["source"]["data"]) for row in content[:-1]]
body=json.dumps(dict(size=len(prompt),images=[hashlib.sha256(i).hexdigest() for i in images],
                     temporary=str(Path.cwd())))
if argv[1]=="exec":
    emit(type="item.completed",item=dict(type="agent_message",text=body))
    emit(type="turn.completed")
else:
    emit(type="system",subtype="init",tools=[],mcp_servers=[])
    emit(type="result",subtype="success",num_turns=1,result=body,is_error=False)
'''


class Runtime(unittest.TestCase):
    def setUp(self):
        self.root=Path(self.enterContext(TemporaryDirectory())).resolve()
        self.enterContext(patch.dict(os.environ,dict(
            HOME=str(self.root), PATH=str(self.root), CODEX_THREAD_ID="dummy",
            CODEX_API_KEY="fixture-worker",ANTHROPIC_API_KEY="fixture-reviewer",
            ALMA_TEST="fixture",CLAUDECODE="1",OTHER="example"),clear=True))
        for name in ["codex","claude"]:
            self.script(name,STUB)

    def script(self,name,code):
        path=self.root/name
        path.write_text("#!"+sys.executable+"\n"+code)
        path.chmod(0o700)

    def call(self,error=None,**args):
        request=dict(phase="W",prompt="独立检查",images=[])
        request.update(args)
        return run(self.root,CLIENT,request=request,error=error)

    def test_isolation_routes_and_images(self):
        self.assertEqual(run(self.root,RUST,"doctor"),{"claude":True,"codex":True})
        images=[_tiny_png(30),_tiny_png((0,255,0))]
        prompt="测试"*20000
        seen=set()
        for phase in ["W","R1","R2"]:
            for isolated in [True,False]:
                result=self.call(phase=phase,isolated=isolated,prompt=prompt,
                                 images=[base64.b64encode(img).decode() for img in images])
                answer=json.loads(result["text"])
                self.assertEqual(answer["size"],len(prompt))
                self.assertEqual(answer["images"],[protocol.sha(i) for i in images])
                temp=Path(answer["temporary"])
                self.assertFalse(temp.exists())
                evidence=result["evidence"]
                self.assertEqual(evidence["image_sha256"],answer["images"])
                self.assertEqual(evidence["binding"],"offline")
                self.assertEqual(evidence["phase"],phase)
                self.assertEqual(evidence["harness"],"codex" if phase=="W" else "claude-code")
                self.assertEqual(evidence["prompt_sha256"],protocol.sha(prompt))
                self.assertEqual(evidence["text_sha256"],protocol.sha(result["text"]))
                self.assertNotIn(evidence["run_id"],seen)
                seen.add(evidence["run_id"])
                self.assertEqual("isolation" in evidence,isolated)
                self.assertNotIn("fixture-",str(result))
                if isolated:
                    self.assertIsNone(evidence["isolation"]["loaded"])
                    self.assertEqual(evidence["isolation"]["home"],protocol.sha(str(temp.parent/"home")))

    def test_invalid_media(self):
        png=_tiny_png(20)
        for blob in [b"invalid",png+b"\x00",png[:-1]+b"\x00",png[:30]+b"\x01"+png[31:]]:
            self.call("BLOCKED_RUNTIME",images=[base64.b64encode(blob).decode()])
        batch=[base64.b64encode(png).decode()]*5
        self.call("BLOCKED_RUNTIME",images=batch)
        self.call(phase="R2",images=batch)

    def test_cancel_timeout_and_group_cleanup(self):
        self.call("INTERRUPTED",cancel=True)
        self.script("claude",r'''
import subprocess,sys,time
from pathlib import Path
child=subprocess.Popen([sys.executable,"-c","import time; time.sleep(30)"])
Path(__file__).with_name("pid").write_text(str(child.pid)+" "+str(Path.cwd()))
time.sleep(30)
''')
        self.call("RUNTIME_TIMEOUT",phase="R1",timeout=500)
        pid,folder=(self.root/"pid").read_text().split()
        proc=Path("/proc")/pid/"status"
        if proc.exists():
            self.assertIn("Z (zombie)",proc.read_text())
        self.assertFalse(Path(folder).exists())

    def test_no_raw_output_or_enabled_server(self):
        self.script("codex",'print("example enabled")')
        self.call("BLOCKED_RUNTIME")
        self.script("claude",'import sys;print("private text");print("data",file=sys.stderr);sys.exit(1)')
        self.call("BLOCKED_RUNTIME",phase="R2")

    def test_strict_json_and_disabled_tools(self):
        raw=json.dumps(dict(type="item.completed",item=dict(type="agent_message",text='{"value":1}')))
        end=json.dumps(dict(type="turn.completed"))
        valid=raw+"\n"+end
        self.assertEqual(self.call(harness="codex",raw=valid),protocol.answer(valid,"codex"))
        action=json.dumps(dict(type="item.started",item=dict(type="command_execution")))
        for body in [action+"\n"+valid,raw,raw+"\n"+valid,valid+"\n"+end,
                     '{"type":"turn.completed","type":"turn.failed"}',valid.replace("value",r'value\":1,\"value')]:
            self.call("BLOCKED_RUNTIME",harness="codex",raw=body)
        result=json.dumps(dict(type="result",subtype="success",is_error=False,num_turns=1,result="{}"))
        self.assertEqual(self.call(harness="claude-code",raw=result),"{}")
        for bad in [dict(type="assistant",message=dict(content=[dict(type="tool_use")])),
                    dict(type="system",subtype="init",tools=["Read"]),
                    dict(type="system",subtype="init",mcp_servers=["test"])]:
            self.call("BLOCKED_RUNTIME",harness="claude-code",raw=json.dumps(bad)+"\n"+result)
