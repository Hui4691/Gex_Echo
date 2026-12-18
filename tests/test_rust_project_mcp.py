"""Project tools over stdio, with copies of public fixtures and an empty installation."""
import asyncio
import json
import os
import shutil
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch
from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client
from test_rust_compat import ROOT, RUST

sys.path.insert(0, str(ROOT / "mcp"))
try:
    import server
finally:
    sys.path.pop(0)


class Projects(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.home = Path(temp.name).resolve()
        self.install = self.home / "community"
        self.project = self.home / "sample"
        self.project.mkdir()
        self.here = self.install / "mcp"
        self.here.mkdir(parents=True)
        shutil.copyfile(ROOT / "mcp/workspaces.example.json", self.here / "workspaces.example.json")
        paths = {}
        for name in ("core", "standards", "skills", "templates"):
            paths[name.upper()] = self.install / name
            shutil.copytree(ROOT / name, self.install / name)
        self.enterContext(patch.multiple(server, **paths, HERE=self.here,
            WORKSPACES_FILE=self.here/"workspaces.json", EVOLUTION=self.install/"evolution"))
        self.enterContext(patch.dict(os.environ, PM_GATE_MIN_REVIEW_SECONDS="0"))
        self.args = dict(project="Demo", root=str(self.project), aliases=["sample"])
        self.root = self.project / "需求文档"
        self.checkpoint = self.root / "预约/进度与决策.md"

    async def connect(self, check, cool="0"):
        params = StdioServerParameters(command=str(RUST), args=["--project", str(self.install), "mcp"],
            cwd=self.home, env={"HOME":str(self.home), "PATH":str(self.home), "PM_GATE_MIN_REVIEW_SECONDS":cool})
        async with stdio_client(params) as io, ClientSession(*io) as session:
            self.session = session
            init = await session.initialize()
            self.assertEqual(init.instructions, server.mcp.instructions)
            self.assertEqual(init.serverInfo.name, server.mcp.name)
            self.assertEqual((await session.list_tools()).tools, await server.mcp.list_tools())
            await check()

    async def call(self, tool, error=None, **args):
        result = await self.session.call_tool(tool, args)
        self.assertEqual(result.isError, bool(error), str(result.content)[:250])
        if error:
            self.assertIn(error, result.content[0].text)
            return
        return json.loads(result.content[0].text)

    async def compare(self, tool, **args):
        answer = await self.call(tool, **args)
        expected = getattr(server, tool)(**args)
        self.assertEqual(answer.keys(), expected.keys())
        for key, value in expected.items():
            self.assertEqual(answer[key], value, key)
        return answer

    async def register(self):
        out = await self.call("init_project", commit=True, **self.args)
        self.assertTrue(out["committed"])

    def test_registration_and_documents(self):
        async def check():
            await self.compare("open_work")
            await self.compare("read_skill", name="project-onboarding")
            await self.compare("read_standard")
            await self.compare("read_standard", name="page-and-container")
            await self.compare("init_project", **self.args)
            (self.project / "package.json").write_text('{"dependencies":{"vue":"3","element-plus":"2"}}')
            (self.project / "src/components").mkdir(parents=True)
            (self.project / "src/tokens.css").write_text("body { color: black; }")
            probe = await self.compare("init_project", **self.args)
            self.assertFalse(self.root.exists())
            self.assertFalse(server.WORKSPACES_FILE.exists())
            self.args.update(ui_plugin=probe["suggested_ui_plugin"], ui_plugin_markdown="# 预约界面")
            await self.register()
            await self.call("init_project", "ALREADY_REGISTERED", commit=True, **self.args)
            await self.call("init_project", "ALIAS_CONFLICT", project="Sample", root=str(self.home/"other"))
            await self.compare("open_work", project="SAMPLE", task="预约")
            await self.compare("read_project_plugin", project="Demo")
            await self.compare("read_project_plugin", project="Demo", asset="design-tokens")
            await self.call("read_skill", "UNKNOWN_REFERENCE", name="project-onboarding", reference="../../file")
            await self.call("open_work", "UNSAFE_PATH", project="Demo", task="../private")
            await self.call("open_work", "BAD_REQUEST", project="Demo", actor="user")
            (self.root / "link").symlink_to(self.home)
            await self.call("open_work", "UNSAFE_PATH", project="Demo", task="link")
        asyncio.run(self.connect(check))

    def save(self, rev="new", gate=1, status="待拍板", quote="", track="full", extra="", **kw):
        return dict(project="Demo", task_id="预约", expected_revision=rev, gate=gate, status=status,
            track=track, approval_quote=quote, markdown=f"# 进度与决策 · 预约\n先确认可用时间\n{quote}\n{extra}", **kw)

    def test_legacy_and_mixed_gates(self):
        async def check():
            await self.register()
            first = server.save_progress(**self.save())
            rev = first["revision"]
            await self.compare("open_work", project="Demo", task="预约")
            stale = await self.call("save_progress", **self.save())
            self.assertEqual(stale, dict(saved=False, current_revision=rev, reason="版本已变化，请重新读取并合并。"))
            for quote in ["继续", "模拟批准", "自动通过", "不通过", "不同意"]:
                await self.call("save_progress", "APPROVAL_QUOTE_REQUIRED", **self.save(rev, 1, "已通过", quote))
            for gate in range(1,5):
                if gate > 1:
                    wait = await self.call("save_progress", **self.save(rev, gate))
                    self.assertTrue(wait["must_stop_now"])
                    rev = wait["revision"]
                args = self.save(rev, gate, "已通过", f"我确认通过第{gate}关")
                done = (server.save_progress(**args) if gate == 2 else await self.call("save_progress", **args))
                self.assertFalse(done["hard_stop"])
                rev = done["revision"]
                read = (await self.compare("open_work", project="Demo", task="预约"))["task"]
                self.assertEqual(read["workflow_gate"], done["workflow_gate"])
                self.assertEqual(read["workflow_gate"]["final_signed_off"], gate==4)
            await self.call("save_progress", "REOPEN_REASON_REQUIRED", **self.save(rev, 2, "需复核"))
            reopen = await self.call("save_progress", **self.save(rev, 2, "需复核", reopen_reason="交互调整"))
            self.assertEqual(reopen["workflow_gate"]["approved_gates"], [1])
            await self.compare("open_work", project="sample", task="预约")
            for text in ("待正式签发", "测试模拟审批，正式签发", "仅先行签发", "如正式签发后"):
                self.checkpoint.write_text(text)
                out = await self.call("open_work", project="Demo", task="预约")
                self.assertFalse(out["task"]["workflow_gate"]["final_signed_off"])
            self.checkpoint.write_text("已确认签发\n")
            await self.compare("open_work", project="Demo", task="预约")
            self.checkpoint.write_text("正式签发\n<!-- pm-gate-state: bad -->")
            await self.call("open_work", "INVALID_GATE_STATE", project="Demo", task="预约")
        asyncio.run(self.connect(check))

    def test_cooldown(self):
        async def check():
            await self.register()
            rev = (await self.call("save_progress", **self.save()))["revision"]
            await self.call("save_progress", "REVIEW_COOLDOWN", **self.save(rev,1,"已通过","确认通过"))
        asyncio.run(self.connect(check, cool="60"))

    def test_fast_and_waiver(self):
        async def check():
            await self.register()
            rev = (await self.call("save_progress", **self.save(track="fast")))["revision"]
            fast = await self.call("save_progress", **self.save(rev, 2, quote="确认第一关", track="fast"))
            await self.call("save_progress", "INVALID_GATE", **self.save(fast["revision"], 3, track="fast"))
            last = await self.call("save_progress", **self.save(fast["revision"], 2, "已通过", "同意正式签发", track="fast"))
            self.assertTrue(last["workflow_gate"]["final_signed_off"])
            await self.compare("open_work", project="Demo", task="预约")
            other = self.save()
            other["task_id"]="预约变更"
            first = await self.call("save_progress", **other)
            other.update(expected_revision=first["revision"], gate=4)
            await self.call("save_progress", "APPROVAL_QUOTE_REQUIRED", **other)
            waiver="跳过中间审批，直接写交付说明"
            other.update(markdown=waiver, waiver_quote=waiver)
            end=await self.call("save_progress", **other)
            self.assertTrue(end["must_stop_now"])
            self.assertFalse(end["workflow_gate"]["final_signed_off"])
            await self.compare("open_work", project="Demo", task="预约变更")
        asyncio.run(self.connect(check))

    def proposal(self):
        return dict(project="Demo", task="预约", layer="core", target="产品分析框架.md",
            title="预约案例", signal="到场时间含糊", action="先确认时间", applicability="预约",
            counterexample="无需预约", verification="按可用时间核对", user_quote="先确认可用时间",
            signoff_quote="同意正式签发", independent_cases=["场馆预约","车辆预约"],
            proposed_content="# 分析框架\n先确认时间。")

    async def sign(self):
        await self.register()
        await self.call("save_progress", **self.save(extra="同意正式签发"))
        await self.call("propose_evolution", "FORMAL_SIGNOFF_REQUIRED", **self.proposal())
        self.checkpoint.write_text("# 预约\n先确认可用时间\n同意正式签发\n")

    def test_readback_apply_and_rollback(self):
        async def check():
            await self.sign()
            args = self.proposal()
            original = (server.CORE / args["target"]).read_bytes()
            py = server.propose_evolution(**args)
            rs = await self.call("propose_evolution", **args)
            for key in py.keys() - {"created_at","id","patch"}:
                self.assertEqual(rs[key], py[key], key)
            self.assertEqual(rs["status"], "ready_for_approval")
            await self.compare("list_evolution", include_content=True)
            request = dict(candidate_id=rs["id"],expected_revision=rs["revision"])
            await self.call("apply_evolution","SEPARATE_APPROVAL_REQUIRED", **request,approval_quote=args["signoff_quote"])
            request.update(approval_quote="同意合入本次候选")
            applied = await self.call("apply_evolution", **request)
            path = Path(applied["path"])
            self.assertEqual(path.read_text().strip(), args["proposed_content"])
            await self.call("apply_evolution","CANDIDATE_BLOCKED", **request)
            await self.compare("list_evolution", candidate_id=rs["id"])
            rollback = dict(change_id=applied["change"]["id"],expected_revision=applied["change"]["after_revision"],
                            approval_quote="批准恢复原件")
            backup = Path(applied["change"]["backup"])
            backup.write_bytes(b"changed")
            await self.call("rollback_evolution","BACKUP_MISMATCH", **rollback)
            backup.write_bytes(original)
            self.assertTrue(server.rollback_evolution(**rollback)["rolled_back"])
            self.assertEqual(path.read_bytes(), original)
            applied = server.apply_evolution(py["id"], py["revision"], "同意此修改")
            rollback.update(change_id=applied["change"]["id"])
            self.assertTrue((await self.call("rollback_evolution", **rollback))["rolled_back"])
            self.assertEqual(path.read_bytes(), original)
            await self.call("rollback_evolution", "STALE_CANDIDATE", **rollback)
            await self.compare("list_evolution")
        asyncio.run(self.connect(check))

    def test_blocked_and_stale_proposals(self):
        async def check():
            await self.sign()
            args = self.proposal()
            duplicate = dict(args, independent_cases=["同一案例"] * 2)
            self.assertEqual((await self.call("propose_evolution", **duplicate))["status"],"blocked")
            skill = dict(args, layer="skill",target="booking/SKILL.md",allow_new=True,
                proposed_content="---\nname: booking\ndescription: check\n---\n预约")
            self.assertEqual((await self.call("propose_evolution", **skill))["status"],"blocked")
            self.assertFalse((server.SKILLS / "booking").exists())
            await self.call("propose_evolution","UNSAFE_PATH",**dict(args,target="../core/产品分析框架.md"))
            row=await self.call("propose_evolution",**args)
            request = dict(candidate_id=row["id"],expected_revision=row["revision"], approval_quote="同意这次调整")
            path=server.CORE / args["target"]
            original=path.read_bytes()
            path.write_bytes(b"changed")
            self.assertTrue((await self.call("list_evolution",candidate_id=row["id"]))["candidates"][0]["is_stale"])
            await self.call("apply_evolution","STALE_CANDIDATE", **request)
            path.write_bytes(original)
            self.checkpoint.write_text("待正式签发")
            await self.call("apply_evolution","STALE_CANDIDATE", **request)
            self.assertEqual(path.read_bytes(),original)
        asyncio.run(self.connect(check))

    def test_registration_failure_recovers_and_malformed_approval_fails(self):
        async def check():
            card=self.project/"项目认知卡.md"
            card.write_bytes(b"original")
            spec=self.project/"UI插件说明.md"
            spec.write_bytes(b"old spec")
            os.link(spec, self.home/"alias.md")
            await self.call("init_project","FORBIDDEN",**self.args,commit=True,overwrite_existing=True,
                            project_card_markdown="更新",ui_plugin_markdown="更新")
            self.assertEqual(card.read_bytes(),b"original")
            self.assertFalse(server.WORKSPACES_FILE.exists())
            await self.register()
            self.checkpoint.parent.mkdir()
            self.checkpoint.write_text('正式签发\n<!-- pm-gate-state: {"track":"full","status":"已通过","gate":4,"version":1,"approved_gates":{}} -->')
            await self.call("open_work","INVALID_GATE_STATE",project="Demo",task="预约")
        asyncio.run(self.connect(check))
