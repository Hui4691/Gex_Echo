"""合成入口与固定时钟，真实 SQLite 临时文件、进程退出与并发竞争。"""

import json
import sqlite3
import subprocess
import sys
import unittest
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from pathlib import Path
from tempfile import TemporaryDirectory
from threading import Barrier

from gex_echo import flow as f
from gex_echo.routes import ModelRoutes

TEST_ROUTES = ModelRoutes()

T = "sample"
OWNER = f._CONFIRM_CHANNEL


def data(phase):
    result = dict(evidence="verified-observation", verdict="PASS")
    if phase == "W":
        result.update(
            candidate="frozen-candidate",
            report="W-report",
            machine="PASS",
            check_evidence="W-checks",
            changes={"a": "yes", "b": "later"},
        )
    elif phase == "R1":
        result.update(plan="locked-plan")
    else:
        result.update(report="R-report", blockers=[], machine="PASS", check_evidence="R-checks")
    return result


def receipt(lease, output, route=None, verified=True):
    return f.Receipt(
        route or TEST_ROUTES.expected(lease.phase),
        f.binding(lease, output),
        "trace",
        verified,
        lease.routes_hash,
    )


def submit(db, lease, output=None, now=100):
    if output is None:
        output = data(lease.phase)
    return f.complete(db, lease, output, receipt(lease, output), now)


class StateMachine(unittest.TestCase):
    def setUp(self):
        d = TemporaryDirectory()
        self.addCleanup(d.cleanup)
        self.path = Path(d.name) / "trial.db"
        self.db = f.connect(self.path, TEST_ROUTES)
        self.addCleanup(self.db.close)
        f.create(self.db, T, "brief")

    def head(self):
        return f.head(self.db, T)

    def count(self, expr):
        return self.db.execute("SELECT COUNT(*) FROM " + expr).fetchone()[0]

    def run_to_human(self, task=T):
        for phase in ("W", "R1", "R2"):
            lease = f.claim(self.db, task, 100)
            self.assertEqual(lease.phase, phase)
            submit(self.db, lease)
        self.assertEqual(f.head(self.db, task)["state"], "HUMAN")

    def prepare(self, picks=None):
        return f.prepare(self.db, OWNER, T, self.head()["gen"], "APPROVE", picks or [], 100)

    def advance(self, picks=None):
        self.run_to_human()
        gen = self.head()["gen"]
        return f.decide(self.db, OWNER, "ok-" + str(gen), self.prepare(picks), 101)

    def test_four_gates_two_agents_one_task(self):
        packets = []
        for gate in range(1, 5):
            self.assertEqual(self.head()["gate"], gate)
            self.assertEqual(json.loads(self.head()["body"])["parents"], packets)
            packets.append(self.advance())
        self.assertEqual(self.head()["state"], "CLOSED")
        self.assertEqual(self.count("decision"), 4)
        self.assertEqual(self.count("job WHERE status='DONE'"), 12)
        self.assertEqual({TEST_ROUTES.expected(k)[0] for k in f.PHASE.values()}, {"W", "R"})
        with self.assertRaises(f.Blocked):
            f.claim(self.db, T, 500)

    def test_blind_plan_first_then_candidate(self):
        db = self.db
        submit(db, f.claim(db, T, 100))
        first = f.claim(db, T, 100)
        self.assertEqual(f.view(db, first, 100), {"input": "brief", "parents": []})
        submit(db, first)
        with self.assertRaises(f.Blocked):
            f.view(db, first, 101)
        second = f.claim(db, T, 100)
        self.assertEqual(
            f.view(db, second, 100),
            dict(
                input="brief",
                parents=[],
                candidate="frozen-candidate",
                plan="locked-plan",
                proposed_changes=data("W")["changes"],
            ),
        )
        with self.assertRaises(f.Blocked):
            submit(db, first, dict(data("R1"), plan="overwritten"))

    def test_receipt_replay_and_model_conflicts(self):
        db = self.db
        first = f.claim(db, T, 100)
        output = data("W")
        proof = receipt(first, output)
        submit(db, first)
        second = f.claim(db, T, 100)
        r = data("R1")
        for bad in [
            proof,
            receipt(second, r, verified=False),
            receipt(second, r, route=("R", "runner-blue", "family-red ")),
            receipt(second, r, route=("R", "runner-blue", "family-red")),
            receipt(second, r, route=("R", "runner-red", "family-blue")),
            receipt(second, r, route=("R", "runner-blue", "unknown")),
            receipt(second, dict(r, plan="different")),
        ]:
            with self.assertRaisesRegex(f.Blocked, "BAD_RECEIPT"):
                f.complete(db, second, r, bad, 100)
        self.assertEqual(self.head()["state"], "PLAN")

    def test_machine_and_evidence_mandatory(self):
        for phase, changes in [
            ("W", [dict(machine="FAIL"), dict(candidate=" "), dict(verdict="OK")]),
            ("R1", [dict(plan="")]),
            (
                "R2",
                [
                    dict(blockers=["open"]),
                    dict(check_evidence=""),
                    dict(report=""),
                    dict(machine="UNKNOWN"),
                ],
            ),
        ]:
            lease = f.claim(self.db, T, 100)
            for change in changes:
                with self.assertRaises(f.Blocked):
                    submit(self.db, lease, dict(data(phase), **change))
                with self.assertRaises(f.Blocked):
                    self.prepare()
            submit(self.db, lease)

    def test_no_text_approval_or_client_signing(self):
        self.run_to_human()
        for actor in ("不同意本关", "同意本关", "Mac", "W", "R", "Linux", "owner"):
            with self.assertRaisesRegex(f.Blocked, "FORBIDDEN"):
                f.decide(self.db, actor, "x", self.prepare(), 100)
        with self.assertRaises(f.Blocked):
            f.prepare(self.db, OWNER, T, 1, "WAIVE", [], 100)
        with self.assertRaises(f.Blocked):
            f.claim(self.db, T, 101)
        self.assertEqual(self.count("decision"), 0)

    def test_mutation_any_bound_part_rejected(self):
        self.run_to_human()
        challenge = self.prepare()
        original = self.head()["body"]
        for field in (
            "routes_hash",
            "input",
            "parents",
            "W",
            "R1",
            "R2",
            "proof_W",
            "proof_R1",
            "proof_R2",
            "base",
        ):
            body = json.loads(original)
            body[field] = "changed"
            self.db.execute("UPDATE attempt SET body=?", (f.encode(body),))
            with self.assertRaisesRegex(f.Blocked, "CHANGED"):
                f.decide(self.db, OWNER, "attempt", challenge, 101)
        self.db.execute("UPDATE attempt SET body=?", (original,))
        with self.assertRaisesRegex(f.Blocked, "INVALID_CHALLENGE"):
            f.decide(self.db, OWNER, "attempt", challenge, 220)
        self.assertEqual(self.count("decision"), 0)

    def test_change_selection_resign_and_scope(self):
        self.run_to_human()
        old = self.prepare()
        chosen = self.prepare(["a"])
        with self.assertRaisesRegex(f.Blocked, "STALE"):
            f.decide(self.db, OWNER, "old", old, 100)
        with self.assertRaisesRegex(f.Blocked, "CHANGED"):
            f.decide(self.db, OWNER, "new", (chosen[0], old[1]), 100)
        f.decide(self.db, OWNER, "new", chosen, 100)
        self.assertEqual(f.memory(self.db, T), {"a": "yes", "b": "later"})
        self.assertEqual(f.memory(self.db), {"a": "yes"})

    def test_no_project_choice(self):
        self.advance()
        self.assertEqual(f.memory(self.db), {})
        self.assertEqual(f.memory(self.db, T), {"a": "yes", "b": "later"})

    def test_simultaneous_memory_change_rejected(self):
        db = self.db
        self.run_to_human()
        c = self.prepare(["a"])
        f.create(db, "second", "brief")
        self.run_to_human("second")
        c2 = f.prepare(db, OWNER, "second", 1, "APPROVE", ["a"], 100)
        f.decide(db, OWNER, "family-blue", c2, 100)
        with self.assertRaisesRegex(f.Blocked, "MEMORY_CONFLICT"):
            f.decide(db, OWNER, "first", c, 100)
        self.assertEqual(f.memory(db, T), {})

    def test_human_return_then_late_approval(self):
        self.run_to_human()
        old = self.prepare(["a"])
        back = f.prepare(self.db, OWNER, T, 1, "RETURN", [], 100, "fix labels")
        f.decide(self.db, OWNER, "back", back, 101)
        with self.assertRaises(f.Blocked):
            f.decide(self.db, OWNER, "late", old, 102)
        self.assertEqual(self.head()["gate"], 1)
        self.assertEqual(f.memory(self.db, T), {})
        self.assertEqual(f.memory(self.db), {})
        lease = f.claim(self.db, T, 102)
        self.assertEqual(f.view(self.db, lease, 102)["feedback"], "fix labels")

    def test_rework_budget_across_generations(self):
        db = self.db
        for i in range(3):
            self.assertEqual(self.head()["retries"], i)
            submit(db, f.claim(db, T, 100))
            submit(db, f.claim(db, T, 100))
            submit(db, f.claim(db, T, 100), dict(data("R2"), verdict="REVISE", reason="wrong object"))
        self.assertEqual(self.head()["state"], "ARBITRATION")
        self.assertEqual(self.count("job WHERE phase='W'"), 3)
        with self.assertRaises(f.Blocked):
            self.prepare()
        with self.assertRaises(f.Blocked):
            f.claim(db, T, 900)

    def test_clarification_no_approval(self):
        db = self.db
        submit(db, f.claim(db, T, 100), dict(evidence="gap", verdict="NEEDS_INPUT", question="rule?"))
        self.assertEqual(self.head()["state"], "NEEDS_INPUT")
        with self.assertRaises(f.Blocked):
            self.prepare()
        f.reopen(db, OWNER, T, 1, 1, "confirmed rule")
        self.assertEqual(self.head()["retries"], 0)
        self.assertEqual(self.count("decision"), 0)

    def test_stale_generation_and_conservative_reopen(self):
        db = self.db
        self.advance(["a"])
        self.advance(["b"])
        old = f.claim(db, T, 100)
        f.reopen(db, OWNER, T, 3, 2, "updated brief")
        self.assertEqual(self.head()["gate"], 2)
        self.assertEqual(f.memory(db), {"a": "yes"})
        self.assertEqual(self.count("job WHERE status='OPEN'"), 1)
        self.assertEqual(self.count("attempt WHERE valid=1"), 2)
        with self.assertRaises(f.Blocked):
            submit(db, old)
        self.run_to_human()
        obsolete = self.prepare()
        f.reopen(db, OWNER, T, 4, 1, "new source")
        with self.assertRaises(f.Blocked):
            f.decide(db, OWNER, "late", obsolete, 100)
        self.assertEqual(f.memory(db), {})
        self.assertEqual(self.count("decision"), 2)

    def test_one_active_attempt(self):
        db = self.db
        with self.assertRaisesRegex(f.Blocked, "DUPLICATE"):
            f.create(db, T, "copy")
        with self.assertRaises(sqlite3.IntegrityError):
            db.execute("""INSERT INTO attempt(task,gen,gate,state,retries,head,valid,body,seal)
                          SELECT task,2,gate,state,retries,0,1,body,seal FROM attempt""")
        with self.assertRaisesRegex(f.Blocked, "NOT_FOUND"):
            f.claim(db, T[:3], 100)

    def race(self, fn):
        barrier = Barrier(2)

        def race_one(i):
            with closing(f.connect(self.path, TEST_ROUTES)) as db:
                barrier.wait(timeout=5)
                try:
                    return fn(db, i)
                except f.Blocked:
                    return None

        with ThreadPoolExecutor(max_workers=2) as pool:
            results = list(pool.map(race_one, [1, 2]))
        self.assertEqual(results.count(None), 1)
        return next(x for x in results if x is not None)

    def test_racing_claim_and_fence(self):
        db = self.db
        old = self.race(lambda conn, i: f.claim(conn, T, 100, ttl=10))
        with self.assertRaisesRegex(f.Blocked, "EXPIRED"):
            submit(db, old, now=110)
        new = f.claim(db, T, 110, ttl=20)
        self.assertGreater(new.fence, old.fence)
        with self.assertRaisesRegex(f.Blocked, "EXPIRED"):
            submit(db, old, now=111)
        saved = submit(db, new, now=111)
        self.assertEqual(saved, submit(db, new, now=112))
        self.assertEqual(self.count("job WHERE status='OPEN'"), 1)

    def test_renew_only_live_lease(self):
        db = self.db
        old = f.claim(db, T, 100, ttl=10)
        f.renew(db, old, 109, ttl=10)
        with self.assertRaisesRegex(f.Blocked, "NO_ACTION"):
            f.claim(db, T, 110)
        with self.assertRaisesRegex(f.Blocked, "EXPIRED"):
            f.renew(db, old, 119)
        self.assertGreater(f.claim(db, T, 119).fence, old.fence)

    def test_duplicate_callback_replays_result_only(self):
        db = self.db
        lease = f.claim(db, T, 100)
        saved = submit(db, lease)
        with closing(f.connect(self.path, TEST_ROUTES)) as again:
            self.assertEqual(saved, submit(again, lease, now=800))
            with self.assertRaisesRegex(f.Blocked, "CONFLICT"):
                submit(again, lease, dict(data("W"), candidate="changed"), now=800)
            self.assertEqual(f.head(again, T)["state"], "PLAN")
        f.reopen(db, OWNER, T, 1, 1, "changed source")
        self.assertEqual(saved, submit(db, lease, now=801))
        self.assertEqual(self.head()["state"], "WORK")
        self.assertEqual(self.count("job WHERE status='OPEN'"), 1)

    def test_racing_decisions_request_replay(self):
        self.run_to_human()
        challenge = self.prepare(["a"])
        self.race(lambda conn, i: f.decide(conn, OWNER, str(i), challenge, 101))
        req = self.db.execute("SELECT request FROM decision").fetchone()[0]
        self.assertEqual(f.decide(self.db, OWNER, req, challenge, 1000), challenge[1])
        with self.assertRaisesRegex(f.Blocked, "CONFLICT"):
            f.decide(self.db, OWNER, req, (challenge[0], "changed"), 101)
        self.assertEqual(self.count("decision"), 1)
        self.assertEqual(self.count("memory"), 1)
        self.assertEqual(self.count("job WHERE status='OPEN'"), 1)

    def test_crash_before_commit_then_after_commit(self):
        self.run_to_human()
        c = self.prepare(["a"])
        # 模拟提交中途强制退出和提交后回报丢失，子进程只接触测试库。
        script = """
from gex_echo import flow as f
import sys,os
from gex_echo.tests.test_flow import TEST_ROUTES
db = f.connect(sys.argv[1], TEST_ROUTES)
if sys.argv[2] == 'before':
    db.create_function('stop_test',0,lambda: os._exit(21))
    db.execute('CREATE TEMP TRIGGER crash BEFORE INSERT ON job BEGIN SELECT stop_test(); END')
f.decide(db,f._CONFIRM_CHANNEL,'req',(sys.argv[3],sys.argv[4]),100)
os._exit(22)
"""

        def crash(mode):
            return subprocess.run(
                [sys.executable, "-B", "-c", script, str(self.path), mode, *c],
                cwd=Path(__file__).resolve().parents[2],
                timeout=10,
            ).returncode

        self.assertEqual(crash("before"), 21)
        self.assertEqual(self.head()["state"], "HUMAN")
        self.assertEqual(self.count("decision"), 0)
        self.assertEqual(f.memory(self.db), {})
        self.assertEqual(crash("after"), 22)
        with closing(f.connect(self.path, TEST_ROUTES)) as db:
            self.assertEqual(f.decide(db, OWNER, "req", c, 200), c[1])
            self.assertEqual(f.head(db, T)["gate"], 2)
            self.assertEqual(f.claim(db, T, 200).phase, "W")
        self.assertEqual(self.count("decision"), 1)
        self.assertEqual(self.count("memory"), 1)
        self.assertEqual(self.count("job WHERE status='OPEN'"), 1)


if __name__ == "__main__":
    unittest.main()
