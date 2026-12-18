"""Offline cross-language tests. All writes occur inside a new temporary project."""

import json
import os
import random
import sqlite3
import subprocess
import unittest
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from dataclasses import asdict
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from gex_echo import engine, flow, replies
from gex_echo.routes import ModelRoutes
from gex_echo.service import Service
from gex_echo.tests import test_reservation as reservation
from gex_echo.tests.test_flow import submit

ROOT = Path(__file__).resolve().parents[1]
BIN = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve() / "debug"
RUST = BIN / "gex-rs"
ORACLE = BIN / "examples/compat"
ROUTES = ModelRoutes()


def run(root, *args, request=None, error=None):
    result = subprocess.run(
        args, cwd=root, capture_output=True, text=True, timeout=15,
        input=json.dumps(request) if request is not None else None,
    )
    if result.returncode != (1 if error else 0) or result.stderr.strip() != (error or ""):
        raise AssertionError((result.returncode, result.stderr, error))
    if error:
        if result.stdout:
            raise AssertionError("partial output on failure")
        return None
    return json.loads(result.stdout)


class Contracts(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(TemporaryDirectory())).resolve()

    def test_json_producers(self):
        rng = random.Random(17)
        numbers = [rng.uniform(-1, 1) * 10.0 ** rng.randint(-290, 290) for _ in range(300)]
        for value in [
            asdict(ROUTES), ["\x1b\n\\\x7f", {"𐅀": "😀", "中文": [1, True, None]}],
            [1234567890123456789012345, -0.0, 1e-5, 1e+100] + numbers,
        ]:
            result = run(self.root, ORACLE, request=dict(action="wire", input=value))
            self.assertEqual(result, [flow.encode(value), json.dumps(value, sort_keys=True),
                                      engine.serialize(value)])

    def test_explicit_replies(self):
        keys = ["D1", "D2"]
        for text in ["通过", "批准。", "通过，复用 D2、D1", "通过，复用 D1,D1", "通过，复用 D3",
                     "退回：说明\n依据", "暂缓：", "不建议终止", "例子：通过", "  更正g1: 修改  ",
                     "调整范围: 仅本期", "确认通过", "终止：不做", "😀" * 8001]:
            with self.subTest(text=text[:20]):
                try:
                    parsed = replies.parse(text, keys)
                except flow.Blocked as exc:
                    parsed = str(exc)
                result = run(self.root, ORACLE, request=dict(action="reply", text=text, changes=keys))
                self.assertEqual(result, json.loads(json.dumps([parsed, replies.correction(text)])))


class Snapshots(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(TemporaryDirectory())).resolve()
        self.path = self.root / "fixture.sqlite"
        self.profile = dict(scope="offline/rust-compat", actors=["local"], label="合成样本🚀")
        self.sources = {"sample": dict(entries={}, note="do-not-disclose", price=1.2e-5)}
        self.service = self.open()

    def open(self):
        return self.enterContext(closing(Service(self.path, ROUTES, self.profile, self.sources)))

    def create(self, reviews=None):
        key = str(reviews)
        if reviews:
            self.sources["sample"].update(workflow="v2", review_count=reviews)
        args = dict(external_id=key, source_ref="sample", request_id=key)
        status = self.service.call("local", "create_task", args)
        self.assertEqual(status, self.service.call("local", "create_task", args))
        return status

    def backup(self):
        path = self.root / "测试 100%?#.sqlite"
        with closing(sqlite3.connect(path)) as target:
            self.service.db.backup(target)
            target.execute("PRAGMA journal_mode=DELETE")
        return path

    def test_read_only_and_versions(self):
        statuses = [self.create(count) for count in (None, 1, 2, 4)]
        self.service.db.execute("UPDATE attempt SET rev=1234")
        path = self.backup()
        before = path.read_bytes(), set(self.root.iterdir())
        report = run(self.root, RUST, "inspect", path)
        self.assertEqual(before, (path.read_bytes(), set(self.root.iterdir())))
        keys = ("task_id", "generation", "rev", "gate", "state")
        expected = [{k: s[k] for k in keys} for s in statuses]
        self.assertEqual(report["tasks"], sorted(expected, key=lambda s: s["task_id"]))
        self.assertEqual(report["attempts"], 4)
        self.assertNotIn("do-not-disclose", json.dumps(report))

    def test_unsafe_paths(self):
        self.create()
        path = self.backup()
        link = self.root / "link"
        link.symlink_to(path)
        for bad in (self.path, link, self.root, self.root / "absent"):
            code = "INCOMPLETE_SNAPSHOT" if bad == self.path else "UNSAFE_PATH"
            run(self.root, RUST, "inspect", bad, error=code)
        self.assertFalse((self.root / "absent").exists())
        Path(str(path) + "-journal").touch()
        run(self.root, RUST, "inspect", path, error="INCOMPLETE_SNAPSHOT")

    def test_tampered_snapshots(self):
        self.create()
        for sql, error in [
            ("UPDATE deployment SET routes=lower(hex(zeroblob(32)))", "ROUTES_CHANGED"),
            ("UPDATE task SET policy='invalid'", "WRONG_DEPLOYMENT"),
            ("UPDATE object SET content=x'00'", "CHANGED"),
            ("UPDATE event SET gate=2", "CHANGED"),
            ("UPDATE attempt SET seal='invalid'", "CHANGED"),
            ("UPDATE attempt SET head=0", "INVALID_SNAPSHOT"),
        ]:
            with self.subTest(sql=sql):
                path = self.backup()
                with closing(sqlite3.connect(path, isolation_level=None)) as db:
                    db.execute(sql)
                run(self.root, RUST, "inspect", path, error=error)

    def test_other_namespace_cannot_claim(self):
        with patch.object(flow, "SCOPE", "unrelated/v1"):
            task = self.create()["task_id"]
        run(self.root, RUST, "inspect", self.backup(), error="CHANGED")
        run(self.root, ORACLE, request=self.claim(task), error="CHANGED")
        self.assertEqual(tuple(self.service.one("SELECT fence,deadline FROM job")), (0, 0))

    def claim(self, task, now=100):
        return dict(action="claim", task=task, routes=ROUTES.fingerprint, now=now)

    def test_python_rust_python(self):
        task = self.create()["task_id"]
        request = self.claim(task)
        run(self.root, ORACLE, request=dict(request, routes="wrong"), error="WRONG_DEPLOYMENT")
        self.service.close()
        first = flow.Lease(**run(self.root, ORACLE, request=request))
        run(self.root, ORACLE, request=request, error="NO_ACTION")
        self.service = self.open()
        with self.assertRaisesRegex(flow.Blocked, "NO_ACTION"):
            flow.claim(self.service.db, task, 159)
        second = flow.Lease(**run(self.root, ORACLE, request=self.claim(task, 160)))
        self.assertEqual(second.fence, first.fence + 1)
        with self.assertRaisesRegex(flow.Blocked, "EXPIRED"):
            flow.view(self.service.db, first, 161)
        with flow.tx(self.service.db):
            submit(self.service.db, second, now=161)
            self.service._event(task)
        report = run(self.root, RUST, "inspect", self.backup())
        self.assertEqual(report["tasks"][0]["state"], "PLAN")
        self.assertEqual(flow.claim(self.service.db, task, 162).phase, "R1")

    def test_transaction_failure_leaves_job_available(self):
        task = self.create()["task_id"]
        db = self.service.db
        db.execute("""CREATE TRIGGER fail_write AFTER UPDATE ON job
                   BEGIN SELECT RAISE(FAIL,'interrupted test'); END""")
        run(self.root, ORACLE, request=self.claim(task), error="INVALID_SNAPSHOT")
        self.assertEqual(tuple(self.service.one("SELECT fence,deadline FROM job")), (0, 0))
        db.execute("DROP TRIGGER fail_write")
        self.assertEqual(flow.claim(db, task, 100).fence, 1)

    def test_paused_job_must_not_resume(self):
        task = self.create()["task_id"]
        with flow.tx(self.service.db):
            self.service.db.execute("UPDATE task SET paused='BLOCKED_RUNTIME'")
            self.service._event(task)
        run(self.root, ORACLE, request=self.claim(task), error="NO_ACTION")
        self.assertEqual(tuple(self.service.one("SELECT fence,deadline FROM job")), (0, 0))

    def test_v1_signed_gate(self):
        task = self.create()["task_id"]
        db = self.service.db
        with flow.tx(db):
            for _ in range(3):
                submit(db, flow.claim(db, task, 100))
                self.service._event(task)
            challenge = flow.prepare(db, flow._CONFIRM_CHANNEL, task, 1, "APPROVE", [], 100)
            flow.decide(db, flow._CONFIRM_CHANNEL, "confirmed", challenge, 101)
            self.service._event(task)
        status = run(self.root, RUST, "inspect", self.backup())["tasks"][0]
        self.assertEqual((status["gate"], status["state"]), (2, "WORK"))

    def test_concurrent_claim(self):
        task = self.create()["task_id"]
        def contender(_):
            return subprocess.run([ORACLE], cwd=self.root, input=json.dumps(self.claim(task)),
                                  capture_output=True, text=True, timeout=15)
        with ThreadPoolExecutor(4) as pool:
            results = list(pool.map(contender, range(4)))
        self.assertEqual(sorted((p.returncode, p.stderr.strip()) for p in results),
                         [(0, "")] + [(1, "NO_ACTION")] * 3)
        self.assertEqual(tuple(self.service.one("SELECT fence,deadline FROM job")), (1, 160))


class ClosedTasks(unittest.TestCase):
    def exercise(self, reviews):
        init = reservation.local.initialize
        simulate = reservation.Simulated.run

        def initialize(*args, **kw):
            return init(*args, **kw, review_count=reviews)

        def model(*args, **kw):
            result = simulate(*args, **kw)
            body = json.loads(result.text)
            if "risk" in body:
                body["risk"]["count"] = reviews
            text = json.dumps(body)
            proof = dict(result.evidence, text_sha256=reservation.sha(text.encode()))
            return reservation.Result(text, proof)

        case = reservation.Booking("test_approval")
        self.addCleanup(case.doCleanups)
        with patch.object(reservation.local, "initialize", initialize), patch.object(
            reservation.Simulated, "run", model
        ):
            case.setUp()
            st = case.call("run")
            for gate in range(4 // reviews, 5, 4 // reviews):
                self.assertEqual((st["state"], st["gate"]), ("HUMAN", gate))
                st = case.call("reply", st)
            self.assertEqual(st["state"], "CLOSED")
        path = case.path.parent / "board.sqlite"
        report = run(case.path.parent, RUST, "inspect", path)
        self.assertEqual(report["attempts"], 4)
        self.assertEqual(report["tasks"][0]["state"], "CLOSED")
        with closing(sqlite3.connect(path, isolation_level=None)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM decision").fetchone()[0], reviews)
        for sql in [
            "UPDATE challenge SET reason='changed'",
            "UPDATE attempt SET seal='changed' WHERE gate=1",
            "UPDATE attempt SET valid=0 WHERE gate=1",
            "UPDATE attempt SET packet=(SELECT packet FROM attempt WHERE gate=4) WHERE gate=1"
            if reviews > 1 else "UPDATE attempt SET packet='changed' WHERE gate=1",
        ]:
            with self.subTest(sql=sql):
                copy = path.with_name("damaged.sqlite")
                with closing(sqlite3.connect(path)) as original, closing(
                    sqlite3.connect(copy, isolation_level=None)
                ) as db:
                    original.backup(db)
                    db.execute(sql)
                    self.assertGreater(db.total_changes, 0)
                run(case.path.parent, RUST, "inspect", copy, error="CHANGED")

    def test_single_review(self):
        self.exercise(1)

    def test_two_reviews(self):
        self.exercise(2)

    def test_each_gate(self):
        self.exercise(4)
