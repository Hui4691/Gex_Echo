"""Synthetic room booking. Exercise the production ledger without accounts or remote services."""

import json
import secrets
import unittest
import os
from contextlib import closing
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
from unittest.mock import patch
from zipfile import ZipFile
from gex_echo import board, local, delivery
from gex_echo.routes import ModelRoutes
from gex_echo.runtime import Result
from gex_echo.service import Service, sha
from gex_echo.preview import generic

RULE = "同一时段只接受首个预约"
TEST = "两人预约同一时段，后者收到冲突提示"
NEED = "访客提交预约，值班员需要避免重复占用。"
CURRENT = "现在各窗口分别登记，无法及时看到彼此的占用情况。"
BASIS = "已有共享日历，可在确认前统一核对时段。"
SCOPE = f"{NEED}\n{CURRENT}\n{BASIS}\n[B1] {RULE}"
SCENES = """| 编号 | 规则 | 角色 | 前提 | 事件 | 预期 | 影响 | 恢复 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| S1 | B1 | 访客 | 已有人预约 | 再次提交 | 提示冲突 | 保留首单 | 改选其他时段 |"""
MAP = """| 编号 | 名称 | 上级 | 类型 | 入口 | 操作 | 锚点 | 场景 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| P1 | 预约 | 服务台 | 节点 | 选时段 | 确认 | - | S1 |"""
UI = """<html><body id="room"><button data-pm="open" onclick="document.getElementById('send').hidden=false">选择</button>
<button id="send" hidden data-pm="confirm" onclick="document.body.innerText='时段已占用，请改选'">确认</button><script>void 0</script></body></html>"""
ROUTES = ModelRoutes()


class Simulated:
    supports_images = True
    decision = "proceed"
    ui = False

    def run(self, phase, prompt, binding, timeout, images=()):
        args = json.loads(prompt)
        gate = args["gate"]
        result = dict(
            verdict="PASS",
            risk=dict(count=4, object="时段", behavior="预约", impact="占用", reason="冲突"),
        )
        if phase == "W":
            files = {"scope.md": SCOPE}
            if gate == 2:
                files = {
                    "design.md": "[B1] " + RULE,
                    "sequence.md": "提交时检查。\n```mermaid\nsequenceDiagram\n  Client->>Server: book\n  Server-->>Client: conflict\n```",
                    "scenarios.md": SCENES,
                }
            if gate == 3:
                files = {
                    "map.md": MAP,
                    "controls.md": "## P1\n确认前检查时段，冲突时提示。\n[B1] " + RULE,
                }
                if self.ui:
                    files.update(
                        {
                            "prototype.html": UI,
                            "map.md": MAP.replace("节点", "页面").replace("| - |", "| #room |")
                            + "\nS1: open confirm",
                        }
                    )
                else:
                    files["demo.md"] = "S1 已有人占用，提交时拒绝，提示重新选择。"
            candidate = dict(
                summary="预约",
                files=files,
                rules=[dict(id="B1", source="row1", behavior=RULE, test=TEST)],
            )
            if gate == 4:
                candidate = dict(
                    summary="交付",
                    cases={"S1": "两名访客提交相同时间。"},
                    rollout="先启用日历检查。",
                )
            if gate == 1:
                result["disposition"] = self.decision
                if note := getattr(self, "note", None):
                    files["scope.md"] += "\n" + note
                if self.decision != "proceed":
                    files["scope.md"] += (
                        "\n建议暂缓。" if self.decision == "defer" else "\n建议不做。"
                    )
            result.update(candidate=candidate, report="完成", business_keys={}, changes={})
        elif phase == "R1":
            step = dict(id="T1", source="row1", step="预约同一时段", expected="提示冲突")
            if gate == 1:
                step.update(counterexample="同一间会议室产生重复订单")
            result.update(plan=[step])
        elif "files" in args:
            result = dict(verdict="RESTATE", behavior=RULE, open_questions=[])
        else:
            name = ["scope.md", "design.md", "controls.md", "prd.md"][gate - 1]
            observation = dict(
                id="T1",
                actual="第二单无法确认",
                evidence=[dict(rule="B1", file=name, quote="[B1] " + RULE)],
            )
            if gate == 1:
                assert "disposition" not in args
                result["disposition"] = getattr(self, "review_direction", self.decision)
                result["analysis"] = dict(
                    need=NEED,
                    current=CURRENT,
                    process=NEED,
                    feasibility=BASIS,
                    direction="[B1] " + RULE,
                )
                observation.update(decision_quote=BASIS)
            if gate == 4:
                observation["evidence"].append(
                    dict(rule="B1", file="acceptance.md", quote="[B1] " + TEST)
                )
                observation.update(scenarios=[dict(id="S1", actual="第二单未占用，首单保留。")])
            result.update(observations=[observation], decision_checks={}, report="已核对")
            if args.get("findings"):
                result["rechecks"] = {
                    key: dict(observation="T1", actual="按本期预约范围核对，第二单无法确认。")
                    for key in args["findings"]
                }
        text = json.dumps(result)
        proof = dict(
            phase=phase,
            binding=binding,
            harness=ROUTES.route(phase).harness,
            fixture_only=True,
            text_sha256=sha(text.encode()),
            prompt_sha256=sha(prompt.encode()),
            run_id=secrets.token_hex(16),
        )
        if images:
            proof.update(image_sha256=[sha(i) for i in images])
        return Result(text, proof)


class Booking(unittest.TestCase):
    def setUp(self):
        root = Path(self.enterContext(TemporaryDirectory()))
        self.enterContext(patch.dict(os.environ, HOME=str(root)))
        self.path = local.initialize(root, "Rooms", "out", workflow="v2")
        self.model = Simulated()

        def offline(db, routes, profile, sources):
            return Service(db, routes, dict(profile, scope="offline/" + profile["scope"]), sources)

        self.enterContext(patch.object(board, "Service", offline))
        self.call("new")

    def call(self, action, st=None, text="通过"):
        args = SimpleNamespace(
            action=action,
            title="预约",
            body=NEED,
            file=None,
            text=text,
            card=st and st["card"],
            rev=st and st["rev"],
        )
        with closing(
            board.Project(
                self.path, routes=ROUTES, preview_factory=lambda s: generic.BoardPreview()
            )
        ) as p:
            return local.execute(p, args, self.model)

    def test_approval(self):
        st = self.call("run")
        for gate in range(1, 5):
            self.assertEqual((st["gate"], st["state"]), (gate, "HUMAN"), st)
            st = self.call("reply", st)
        self.assertEqual(st["state"], "CLOSED")
        archive = next(Path(st["folder"]).glob("*.zip"))
        delivery.verify(archive, sha(archive.read_bytes()), render=True)
        with ZipFile(archive) as z:
            self.assertIn(RULE, z.read("prd.md").decode())
            self.assertIn(TEST, z.read("acceptance.md").decode())

    @unittest.skipUnless(os.getenv("PM_VERIFY_BROWSER") == "1", "local Ego Browser")
    def test_interface(self):
        self.model.ui = True
        self.test_approval()

    def test_defer(self):
        self.model.decision = "defer"
        st = self.call("reply", self.call("run"))
        self.assertEqual(st["state"], "DEFERRED")
        self.model.decision = "proceed"
        self.assertEqual(self.call("reply", st, "恢复：条件已满足")["gate"], 1)

    def test_stop(self):
        self.model.decision = "stop"
        self.assertEqual(self.call("reply", self.call("run"))["state"], "CANCELLED")

    def test_correction(self):
        st = self.call("reply", self.call("run"))
        self.assertEqual(self.call("reply", st, "更正G1：仅限会议室")["gate"], 1)

    def test_prose_does_not_cancel(self):
        self.model.note = "不建议终止，二期建议暂缓。"
        st = self.call("run")
        self.assertEqual(st["disposition"], "proceed")
        self.assertEqual(self.call("reply", st)["gate"], 2)

    def test_independent_review_conflict(self):
        self.model.review_direction = "defer"
        st = self.call("run")
        self.assertEqual((st["state"], st["gate"]), ("ARBITRATION", 1))
