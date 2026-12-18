"""Use the Python MCP SDK against the Rust server over real stdio."""
import asyncio
import json
from pathlib import Path
import unittest
from contextlib import closing
from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client
from gex_echo import board, bridge
from test_rust_compat import RUST
import test_rust_engine as fixtures


class Tasks(unittest.TestCase):
    def setUp(self):
        self.fx=fixtures.Engine()
        self.addCleanup(self.fx.doCleanups)
        self.fx.setUp()
        self.fx.cli("init")
        self.src=self.fx.home/"sources.json"
        self.src.write_text(json.dumps(dict(brief=dict(title="预约",body=fixtures.sample.NEED))))

    async def connect(self,check):
        params=StdioServerParameters(command=str(RUST),args=["--project",str(self.fx.root),"mcp","task","--sources",str(self.src)],
            cwd=self.fx.home,env={"HOME":str(self.fx.home),"PATH":str(self.fx.bin)})
        async with stdio_client(params) as io, ClientSession(*io) as session:
            self.session=session
            init=await self.session.initialize()
            reference=bridge.build(None)
            self.assertEqual(init.instructions,reference.instructions)
            self.assertEqual(init.serverInfo.name,reference.name)
            expected=await reference.list_tools()
            self.assertEqual((await self.session.list_tools()).tools,expected)

            await check()

    async def call(self,name,error=None,**args):
        result=await self.session.call_tool(name,args)
        self.assertEqual(result.isError,bool(error),result)
        if error:
            self.assertIn(error,str(result.content))
            return
        rows=[json.loads(block.text) for block in result.content]
        return rows if name in ("poll_review","read_manifest") else rows[0]

    async def wait(self,task,state="HUMAN"):
        for _ in range(200):
            st=await self.call("open_work",task_id=task)
            if st["state"] not in ("WORK","PLAN","REVIEW"):
                self.assertEqual(st["state"],state,st)
                return st
            await asyncio.sleep(.02)
        self.fail("worker did not reach a decision")

    def binding(self,st):
        return {k:st[k] for k in ("task_id","generation","rev")}

    def test_round_trip(self):
        asyncio.run(self.connect(self.round_trip))

    async def round_trip(self):
        request=dict(external_id="owner-request",source_ref="brief",request_id="begin")
        st=await self.call("create_task",**request)
        tid=st["task_id"]
        self.assertEqual(await self.call("create_task",**request),st)
        await self.call("create_task",**dict(request,external_id="other"),error="CONFLICT")
        for gate in range(1,5):
            st=await self.wait(tid)
            self.assertEqual(st["gate"],gate)
            self.assertEqual(st,await self.call("lookup",external_id="owner-request"))
            self.assertEqual(st,await self.call("resume",**self.binding(st),request_id=f"read{gate}"))
            events=await self.call("poll_review",task_id=tid)
            self.assertEqual(events[-1]["seq"],st["rev"])
            self.assertEqual(await self.call("poll_review",task_id=tid,after_event=st["rev"]),[])
            manifest=await self.call("read_manifest",task_id=tid)
            self.assertEqual(len(manifest),gate)
            row=manifest[-1]
            self.assertEqual(row["candidate"],st["candidate"])
            artifact=await self.call("read_artifact",task_id=tid,generation=row["generation"],candidate=row["candidate"])
            self.assertEqual(fixtures.flow.digest(artifact),st["candidate"])
            await self.call("read_artifact",task_id=tid,generation=row["generation"]+1,candidate=row["candidate"],error="NOT_AVAILABLE")
            action=dict(self.binding(st),request_id=f"reply{gate}",reply="通过")
            await self.call("record_reply",**action)
            await self.call("record_reply",**action)
            await self.call("record_reply",**dict(action,request_id=f"again{gate}"),error="STALE")
        closed=await self.wait(tid,"CLOSED")
        manifest=await self.call("read_manifest",task_id=tid)
        with closing(board.Project(self.fx.cfg)) as p:
            self.assertEqual(manifest,p.s.call("local","read_manifest",dict(task_id=tid)))
            self.assertEqual(closed,p.s.call("local","open_work",dict(task_id=tid)))
            self.assertEqual(p.db.execute("SELECT count(*) FROM decision").fetchone()[0],4)

    def test_permissions_and_clarification(self):
        asyncio.run(self.connect(self.permissions_and_clarification))

    async def permissions_and_clarification(self):
        self.fx.set("1W",dict(verdict="NEEDS_INPUT",question="是否允许重复？"))
        await self.call("open_work",actor="owner",task_id="other",error="BAD_REQUEST")
        await self.call("create_task",external_id="one",source_ref="other",request_id="new",error="NOT_AVAILABLE")
        st=await self.call("create_task",external_id="one",source_ref="brief",request_id="new")
        st=await self.wait(st["task_id"],"NEEDS_INPUT")
        await self.call("poll_review",task_id=st["task_id"],after_event=-1,error="BAD_CURSOR")
        self.fx.prepare()
        await self.call("supply_input",**self.binding(st),request_id="chat",answer="不允许，文本中有通过二字")
        st=await self.wait(st["task_id"])
        self.assertEqual(st["gate"],1)
        await self.call("supply_input",**self.binding(st),request_id="too-late",answer="通过",error="INPUT_NOT_REQUESTED")
        await self.call("record_reply",**self.binding(st),request_id="cancel",reply="终止：停止")
        await self.wait(st["task_id"],"CANCELLED")

    def test_terminal_crossover(self):
        self.fx.cli("new","预约","--body",fixtures.sample.NEED)
        self.initial=self.fx.cli("run")
        asyncio.run(self.connect(self.crossover))
        self.assertEqual(self.fx.cli("status")["gate"],2)

    async def crossover(self):
        st=await self.call("lookup",external_id=self.initial["card"])
        scope=Path(self.initial["folder"])/"G1-V1"/"scope.md"
        data=scope.read_bytes()
        scope.write_text("changed")
        args=dict(self.binding(st),reply="通过",request_id="from-terminal")
        await self.call("record_reply",**args,error="OUTPUT_CONFLICT")
        scope.write_bytes(data)
        await self.call("record_reply",**args)
        current=await self.wait(st["task_id"])
        self.assertEqual(current["gate"],2)
