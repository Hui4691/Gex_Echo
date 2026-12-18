"""Exercise the native transaction engine with deterministic, host-checked fixtures."""
import sqlite3
import unittest
from contextlib import closing
from dataclasses import asdict
from pathlib import Path
from tempfile import TemporaryDirectory

from gex_echo import flow, catalog, engine, project_files, delivery
from gex_echo.tests.test_reservation import Simulated, NEED, SCENES, MAP
from gex_echo.service import Service
from gex_echo.tests.test_mc_reply import comment, pick_reply, OWNER, ROOT, NOW
from test_rust_compat import BIN, ROUTES, RUST, run

DRIVER = BIN / "examples/workflow"
PROFILE = {"scope": "offline/workflow", "actors": ["local", "guest"]}
BOOT = Path("/proc/sys/kernel/random/boot_id").read_text().strip()
RISK = dict(object="时段", behavior="预约", impact="占用", reason="仅本地", count=1)


class Workflow(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(TemporaryDirectory())).resolve()
        self.db = self.root / "fixture.sqlite"
        self.task = ""
        self.seq = 0
        self.profile = PROFILE
        self.boot = BOOT

    def call(self, action, error=None, **params):
        request = dict(action=action, profile=self.profile, routes=asdict(ROUTES), task=self.task,
                       actor="local", now=100, boot=self.boot)
        request.update(params)
        return run(self.root, DRIVER, request=request, error=error)

    def create(self, count=4, trial=False, key="job"):
        source = dict(entries={"row1": "场地预约"}, scope="test")
        if count:
            source.update(workflow="v2", review_count=count, trial_g2=trial)
        status = self.call("create", request_id=key, source=source)
        self.task = status["task_id"]
        self.assertEqual(status, self.call("create", request_id=key, source=source))
        return status

    def result(self, issued, risk=1, disposition="proceed", changes=None, **extra):
        lease = flow.Lease(**issued["lease"])
        phase = lease.phase
        harness = ROUTES.expected(phase)[1]
        proof = dict(source=issued["source"], phase=phase, harness=harness,
                     fixture_only=True, run_id=flow.digest(issued))
        objects = [proof]
        output = dict(evidence=flow.digest(proof), verdict="PASS", risk=dict(RISK, count=risk))
        if phase == "W":
            candidate = dict(summary="会议室", files={"demo.md": "预约"}, rules=[])
            if issued["gate"] == 1:
                candidate["rules"] = [{"id": "B1", "behavior": "同一时段一个预约"}]
            if issued["gate"] == 2:
                candidate["files"]["scenarios.md"] = SCENES
            if issued["gate"] == 3:
                candidate["files"].update({"map.md": MAP, "controls.md": "## P1\n选择时段"})
            objects.append(candidate)
            output.update(candidate=flow.digest(candidate), report="已设计", machine="PASS",
                          check_evidence="check", changes=changes or {},
                          business_keys={k: {"object": "会议室", "meaning": k} for k in changes or {}})
        elif phase == "R1":
            self.assertEqual(set(issued["view"]) - {"amendment"}, {"input", "parents"})
            output.update(plan=["同一房间重复预约"])
        else:
            self.assertEqual(set(issued["view"]) - {"amendment"}, {"input", "parents", "plan", "candidate",
                                                    "proposed_changes"})
            output.update(blockers=[], report="独立核对", machine="PASS", check_evidence="check",
                          decision_checks={k: "已核验" for k in issued["view"]["proposed_changes"]})
            if issued["gate"] == 3:
                playback = {"fixture_only": True, "observed": "预约冲突"}
                objects.append(playback)
                output["check_evidence"] = {"interaction": flow.digest(playback)}
        if issued["gate"] == 1 and phase != "R1":
            output["disposition"] = disposition
        output.update(extra)
        receipt = flow.Receipt(ROUTES.expected(phase), flow.binding(lease, output),
                               flow.digest(proof), True, ROUTES.fingerprint)
        return dict(lease=asdict(lease), objects=objects, output=output, receipt=asdict(receipt))

    def step(self, **kwargs):
        data = self.result(self.call("issue"), **kwargs)
        self.assertEqual(self.call("complete", **data), data["receipt"]["binding"])
        return self.call("status")

    def gate(self, **kwargs):
        for _ in range(3):
            status = self.step(**kwargs)
        return status

    def reply(self, st, message="通过", answer=False, **params):
        self.seq += 1
        args = dict(generation=st["generation"], rev=st["rev"], request_id=f"r{self.seq}",
                    message=message)
        args.update(params)
        return self.call("answer" if answer else "reply", **args)

    def verify_python(self, expected):
        with closing(Service(self.db, ROUTES, PROFILE, {})) as service:
            self.assertEqual(expected, service.call("local", "open_work", {"task_id": self.task}))
            if expected["state"] == "HUMAN":
                service._inspect(self.task)
            if expected["state"] == "CLOSED":
                self.assertEqual(len(service._manifest(self.task)), 4)
        run(self.root, RUST, "inspect", self.db)

    def cycle(self, reviews, board=False):
        self.verify_python(self.create(reviews))
        for gate in range(1, 5):
            st = self.gate()
            self.verify_python(st)
            if gate % (4 // (reviews or 4)):
                self.assertEqual((st["gate"], st["state"]), (gate+1, "WORK"))
                continue
            self.assertEqual((st["gate"], st["state"]), (gate, "HUMAN"))
            self.call("issue", error="NO_ACTION")
            text = "通过"
            if board:
                label = f"第 {gate} 关 · 评审 V{st['generation']} R{st['rev']}，请回复本条通知。"
                notice = comment(label, id=ROOT, parent_id=None, created_at=NOW)
                stale = comment(f"V{gate} R0 通过", parent_id=None)
                self.assertIsNone(pick_reply([notice, stale], notice, OWNER, "HUMAN", gate=gate))
                action, text, _ = pick_reply([notice, comment(text)], notice, OWNER, "HUMAN", gate=gate)
                self.assertEqual(action, "reply")
            after = self.reply(st, text)
            self.assertEqual(self.reply(st, text, request_id=f"r{self.seq}"), after)
            self.reply(st, text, error="STALE")
            self.verify_python(after)
        self.assertEqual(after["state"], "CLOSED")

    def test_v1(self):
        self.cycle(None)

    def test_final(self):
        self.cycle(1)

    def test_pairs(self):
        self.cycle(2)

    def test_each(self):
        self.cycle(4)

    def test_board_adapter(self):
        for count in (1, 2, 4):
            with self.subTest(count=count), TemporaryDirectory() as d:
                self.root = Path(d)
                self.db = self.root / "fixture.sqlite"
                self.cycle(count, True)

    def test_risk_escalation(self):
        self.create(1)
        self.assertEqual(self.gate()["gate"], 2)
        st = self.gate(risk=4)
        self.assertEqual((st["state"], st["gate"], st["review_count"]), ("WORK", 1, 4))
        self.assertEqual(self.gate()["state"], "HUMAN")

    def test_return_restarts_group_and_preserves_older_decisions(self):
        self.create(2)
        self.gate()
        self.reply(self.gate())
        self.gate()
        old = self.gate()
        st = self.reply(old, "退回：修正时段")
        self.assertEqual((st["gate"], st["revisions"]), (3, 1))
        self.verify_python(st)
        self.assertEqual(len(self.call("issue")["view"]["parents"]), 2)

    def test_correction_reopens_whole_approved_group(self):
        self.create(2)
        self.gate()
        self.reply(self.gate())
        self.gate()
        st = self.gate()
        self.reply(st, "更正G2：增加候补", actor="guest", error="NOT_AVAILABLE")
        after = self.reply(st, "更正G2：增加候补")
        self.assertEqual((after["gate"], after["review_count"]), (1, 4))
        self.verify_python(after)

    def test_question_target_and_plain_answer(self):
        self.create()
        st = self.step(verdict="NEEDS_INPUT", question="预约时间？")
        self.reply(st, "通过", error="NOT_READY")
        st = self.reply(st, "通过", answer=True)
        self.assertEqual((st["state"], st["gate"]), ("WORK", 1))
        self.reply(self.gate())
        st = self.step(verdict="NEEDS_INPUT", question="预约时段？", reopen_gate=1)
        self.assertEqual(st["reopen_gate"], 1)
        self.assertEqual(self.reply(st, "早上", answer=True)["gate"], 1)

    def test_disagreement_and_arbitration(self):
        self.create()
        for _ in range(3):
            self.step()
            self.step()
            st = self.step(disposition="stop")
        self.assertEqual(st["state"], "ARBITRATION")
        self.reply(st, error="BAD_ACTION")
        st = self.reply(st, "调整范围：只做登记")
        self.assertEqual((st["state"], st["revisions"]), ("WORK", 0))

    def test_stop_defer_resume(self):
        self.create(1)
        st = self.gate(disposition="defer")
        self.assertEqual(st["state"], "HUMAN")
        self.reply(st, "下期建议终止", error="AMBIGUOUS_REPLY")
        st = self.reply(st)
        self.assertEqual(st["state"], "DEFERRED")
        self.reply(st, "通过", error="REASON_REQUIRED")
        self.reply(st, "恢复：资源已就绪")
        self.assertEqual(self.reply(self.gate(disposition="stop"))["state"], "CANCELLED")

    def test_evidence_receipt_and_replay(self):
        self.create()
        issued = self.call("issue")
        packet = self.result(issued)
        self.call("complete", **dict(packet, receipt=dict(packet["receipt"], verified=False)),
                  error="BAD_RECEIPT")
        self.call("complete", **self.result(issued, machine="FAIL"), error="CHECK_FAILED")
        self.call("complete", **packet)
        before = self.call("status")
        self.call("complete", **packet)
        self.assertEqual(self.call("status"), before)
        self.call("complete", **self.result(issued, report="changed"), error="CONFLICT")
        self.call("complete", **self.result(self.call("issue"), plan=[]), error="MISSING_EVIDENCE")

    def test_expired_and_reboot_fence(self):
        self.create()
        first = self.call("issue")
        self.call("renew", lease=first["lease"], now=120)
        self.call("issue", now=170, error="NO_ACTION")
        self.call("renew", lease=first["lease"], now=180, error="EXPIRED")
        self.boot = "new-boot"
        self.call("complete", **self.result(first), error="EXPIRED")
        self.assertGreater(self.call("issue")["lease"]["fence"], first["lease"]["fence"])

    def test_conflicting_reuse_and_trial(self):
        self.create()
        old = self.gate(changes={"D1": "first"})
        original = self.task
        self.create(key="second")
        st = self.gate(changes={"D1": "second"})
        self.verify_python(st)
        self.reply(st, "通过，复用 D1")
        self.task = original
        self.reply(old, "通过，复用 D1", error="MEMORY_CONFLICT")
        self.assertEqual(self.call("status")["state"], "HUMAN")
        self.reply(old)
        self.create(trial=True, key="third")
        st = self.gate(changes={"D1": "third"})
        self.reply(st, "通过，复用 D1", error="TRIAL_ONLY")
        self.reply(st)
        self.assertEqual(self.reply(self.gate())["state"], "TRIAL_ENDED")
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("select v from published_memory").fetchall(), [("second",)])

    def test_rust_signatures_export_with_python_workers(self):
        self.profile = dict(PROFILE, skills=engine.policy_versions())
        source, _ = project_files.brief(dict(title="预约", body=NEED))
        source.update(workflow="v2", preferences=[], library=catalog.snapshot(self.root, PROFILE["scope"]),
                      method_versions=engine.policy_versions("v2"), review_count=4,
                      revision=False, trial_g2=False)
        st = self.call("create", request_id="booking", source=source)
        self.task = st["task_id"]
        for gate in range(1, 5):
            with closing(Service(self.db, ROUTES, self.profile, {})) as service:
                worker = engine.Engine(service, Simulated())
                for _ in range(3):
                    st = worker.step(self.task)
                self.assertEqual((st["gate"], st["state"]), (gate, "HUMAN"))
            self.assertEqual(self.call("status"), st)
            st = self.reply(st)
        self.assertEqual(st["state"], "CLOSED")
        with closing(Service(self.db, ROUTES, self.profile, {})) as service:
            archive = self.root / "delivery.zip"
            report = delivery.export(service, "local", self.task, archive)
            self.assertEqual(delivery.verify(archive, report["archive_sha256"], render=True), dict(report, rendered_diagrams=2))

    def maintain(self, st, command, error=None, **extra):
        self.seq += 1
        args = dict(task_id=self.task, generation=st["generation"], rev=st["rev"],
                    request_id=f"m{self.seq}", reason="调整预约规则", **extra)
        return self.call("maintain", command=command, args=args, error=error)

    def test_scoped_amendment_and_restore(self):
        self.create()
        for _ in range(4):
            closed = self.reply(self.gate())
        self.maintain(closed, "reopen_content", kind="rule", items=["unknown"], error="UNKNOWN_CONTENT")
        staged = self.maintain(closed, "reopen_content", kind="rule", items=["B1"])
        self.assertEqual(staged["gate"], 1)
        self.assertEqual(staged["revision"]["affected"], ["B1", "P1", "S1"])
        self.verify_python(staged)
        lease = self.call("issue")
        self.assertIn("previous", lease["view"]["amendment"])
        restored = self.maintain(staged, "reject_change")
        self.assertEqual(restored["packet"], closed["packet"])
        self.assertEqual(restored["delivery_rev"], closed["delivery_rev"])
        self.assertGreater(restored["rev"], closed["rev"])
        self.call("complete", **self.result(lease), error="STALE")
        self.verify_python(restored)
        revised = self.maintain(restored, "reopen_content", kind="path", items=["P1"])
        self.assertEqual((revised["gate"], revised["generation"]), (3, 6))
        self.reply(self.gate())
        post = self.reply(self.gate())
        self.assertIsNone(post["revision"])
        self.verify_python(post)

    def test_grouped_amendment_reuses_frozen_drafts(self):
        self.create(1)
        for _ in range(4):
            st = self.gate()
        closed = self.reply(st)
        revised = self.maintain(closed, "reopen_content", kind="path", items=["P1"])
        self.assertEqual((revised["gate"], revised["state"]), (1, "PLAN"))
        for _ in range(2):
            issued = self.call("issue")
            self.assertNotIn("previous", issued["view"]["amendment"])
            self.call("complete", **self.result(issued))
            self.step()
        self.gate()
        self.verify_python(self.reply(self.gate()))

    def test_revoke_reopens_dependent_and_fences_old_worker(self):
        self.create()
        st = self.reply(self.gate(changes={"D1": "first"}), "通过，复用 D1")
        original = self.task
        self.create(key="another")
        other = self.task
        old = self.call("issue")
        self.task = original
        self.maintain(st, "revoke_memory", memory_version=1)
        self.task = other
        new = self.call("status")
        self.assertEqual(new["generation"], 2)
        self.call("complete", **self.result(old), error="STALE")
        self.verify_python(new)
