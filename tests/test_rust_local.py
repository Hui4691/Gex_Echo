"""Exercise the installed-style launcher against an isolated local project."""
import fcntl
import json
import os
import sqlite3
import subprocess
import unittest
from contextlib import closing
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
from unittest.mock import patch

from gex_echo import board, catalog, engine, evolution, local, project_files
from gex_echo.tests.test_reservation import Simulated, NEED
from test_rust_compat import RUST


class Intake(unittest.TestCase):
    def setUp(self):
        self.home = Path(self.enterContext(TemporaryDirectory())).resolve()
        self.enterContext(patch.dict(os.environ, HOME=str(self.home)))
        self.enterContext(patch.object(evolution, "_HOME", self.home / ".local/share/gex-echo-community/methods"))
        self.root = self.home / "预约 项目"
        self.cfg = self.root / ".gex/project.json"
        self.index = self.cfg.with_name("knowledge.json")
        self.db = self.cfg.with_name("board.sqlite")

    def cli(self, *args, error=None, git=False):
        result = subprocess.run(
            [RUST, "--project", self.root, *args], capture_output=True, text=True, timeout=12,
            cwd=self.home, env={"HOME":str(self.home), "PATH":os.environ["PATH"] if git else "/nonexistent"},
        )
        self.assertEqual(result.returncode, 1 if error else 0, result.stderr)
        self.assertEqual(result.stderr.strip(), error or "")
        if error:
            self.assertFalse(result.stdout)
            return
        if args[0] == "init":
            self.assertEqual(Path(result.stdout.strip()), self.cfg)
            self.scope = "project/" + json.loads(self.cfg.read_text())["project"]["key"]
            return
        return json.loads(result.stdout)

    def frozen(self):
        with closing(board.Project(self.cfg)) as p:
            self.assertEqual(p.s.scope, self.scope)
            cid = p.active()["card"]
            st = p.status(cid)
            self.assertEqual(p.s.pin, p.db.execute("SELECT policy FROM task").fetchone()[0])
            return p.s.vault.get(st["version"])

    def test_v2_roundtrip(self):
        self.cli("init")
        self.assertEqual(self.cli("status"), {"project":self.root.name, "state":"IDLE"})
        new = self.cli("new", "预约 & 变更", "--body", NEED)
        self.assertEqual(new, self.cli("status"))
        self.cli("new", "其他", error="ACTIVE_TASK")
        frozen = self.frozen()
        source, _ = project_files.brief(dict(title="预约 & 变更",body=NEED),project_name=self.root.name)
        source.update(workflow="v2", method_versions=engine.policy_versions("v2"),
                      library=catalog.snapshot(self.root, self.scope),preferences=[],
                      review_count=4, revision=False, trial_g2=False)
        self.assertEqual(frozen, source)
        with closing(board.Project(self.cfg)) as p:
            self.assertEqual(local.execute(p, SimpleNamespace(action="status")),new)
            cid = new["card"]
            project_files.deliver(p.s, "local", p.status(cid),p.output,new["title"],cid)
            # Only this test host may accept a fixture receipt. Keep the original
            # fixture marker in the ledger and verify rejection outside this scope.
            with patch.object(p.s, "scope", "offline/" + p.s.scope):
                for _ in range(3):
                    p.step(cid,Simulated())
            expected = p.describe(p.board.card(cid))
        self.assertEqual(expected["state"],"HUMAN")
        self.assertEqual(self.cli("status"), expected)
        with closing(board.Project(self.cfg)) as p:
            project_files.deliver(p.s, "local", p.status(cid),p.output,new["title"],cid)
            self.assertEqual(p.link(cid)["notified"],expected["rev"])
        path = Path(new["folder"]) / "G1-V1"
        file = next(path.glob("*.md"))
        file.write_text("已手改")
        self.cli("status",error="OUTPUT_CONFLICT")
        self.assertEqual(file.read_text(),"已手改")

    def test_v1_both_directions(self):
        self.cli("init","--workflow","v1")
        self.cli("new","预约","--trial-g2",error="V2_REQUIRED")
        new = self.cli("new","预约","--body",NEED)
        with closing(board.Project(self.cfg)) as p:
            self.assertEqual(p.describe(p.board.card(new["card"])),new)
            p.step(new["card"],Simulated())
            expected = p.describe(p.board.card(new["card"]))
            self.assertEqual(expected["state"], "RUN_MISMATCH")
        self.assertEqual(self.cli("status"),expected)

    def test_from_legacy(self):
        local.initialize(self.root,"示例","out",workflow="v2",review_count=2)
        with closing(board.Project(self.cfg)) as p:
            expected = local.execute(p,SimpleNamespace(action="new",title="预约",body=NEED,file=None))
        self.assertEqual(self.cli("status"),expected)

    def test_binding_and_mutex(self):
        self.cli("init")
        with self.cfg.with_name("watch.lock").open("a") as lock:
            fcntl.flock(lock,fcntl.LOCK_EX)
            self.cli("new","预约",error="PROJECT_BUSY")
        self.assertFalse(self.db.exists())
        self.cli("new","预约")
        old = json.loads(self.cfg.read_text())
        old["project"]["name"]="另一项目"
        self.cfg.write_text(json.dumps(old))
        self.cli("status",error="BOARD_CHANGED")

    def test_grants_and_hashes(self):
        self.cli("init","--reviews","2")
        self.index.write_text(json.dumps(dict(project=self.scope,entries=[
            dict(id="A",type="constraint",summary="同一时段不可重复",source="说明.md"),
            dict(type="ui",title="界面清单",path="页面.txt",lines=[1,2]),
            dict(id="P",type="preference",summary="结论优先",source="本人"),
            dict(id="missing",type="observation",path="记录.md",title="观察"),
            dict(id="old",status="expired",summary="原规则",source="历史.md"),
            dict(id="I",type="fact",path="code.rs",lines=[2,2],purpose="占用检查",detail="未授权细节"),
            dict(id="wiki",type="history",path="Repo_Wiki.md",title="旧说明"),
        ])))
        (self.root/"code.rs").write_bytes("行外\r\n指定内容\r\n其他".encode())
        (self.root/"页面.txt").write_bytes(b"\xef\xbb\xbfone\ntwo\nthree")
        (self.root/"Repo_Wiki.md").symlink_to(self.home/"outside")
        brief = self.home/"说明.md"
        brief.write_bytes(b"\xef\xbb\xbfbody")
        self.cli("new","预约","--implementation","wiki",error="UNSAFE_PATH")
        self.cli("new","预约","--implementation","x",error="MISSING_IMPLEMENTATION")
        self.cli("new","预约","--implementation","I","--frame-trial","--file",brief,"--revision","--trial-g2")
        frozen=self.frozen()
        self.assertTrue(frozen["revision"] and frozen["trial_g2"])
        self.assertEqual(frozen["entries"]["row1"], "预约\nbody")
        expected=catalog.snapshot(self.root,self.scope,implementation=["I"],frame_trial=True)
        self.assertEqual(frozen["library"],expected)
        self.assertNotIn("wiki",expected["entries"])
        self.assertEqual(expected["entries"]["I"]["evidence"],"指定内容")
        self.assertNotIn("未授权细节",str(frozen))
        (self.root/"code.rs").write_text("改变后")
        self.assertEqual(frozen,self.frozen())

    def test_ungranted_paths_and_source_errors(self):
        self.cli("init")
        self.cli("new","预约","--body","https://example.org",error="LINK_TEXT_REQUIRED")
        self.index.write_text(json.dumps(dict(project="project/other",entries=[])))
        self.cli("new","预约",error="WRONG_PROJECT")
        for path in ["../source.txt",".git/config",".gex/project.json","/etc/example"]:
            self.index.write_text(json.dumps(dict(entries=[dict(path=path,title="外部")])))
            self.cli("new","预约",error="UNSAFE_PATH")
        rows=[dict(path="a.py",title="检查",id=key) for key in ["one","two"]]
        self.index.write_text(json.dumps(dict(entries=rows)))
        self.cli("new","预约","--implementation","a.py",error="AMBIGUOUS_IMPLEMENTATION")
        (self.root/"a.py").symlink_to(self.home/"outside")
        self.cli("new","预约")
        self.assertEqual(self.frozen()["library"]["entries"],{})

    def test_intake_rolls_back_on_error(self):
        self.cli("init")
        self.cli("status")
        with closing(sqlite3.connect(self.db)) as db:
            db.execute("CREATE TRIGGER fail BEFORE INSERT ON board_link BEGIN SELECT RAISE(ABORT,'failed'); END")
        self.cli("new","预约",error="INVALID_SNAPSHOT")
        with closing(sqlite3.connect(self.db)) as db:
            for table in ["task","binding","board_link","object","attempt","request","event","outbox"]:
                self.assertEqual(db.execute(f"SELECT count(*) FROM {table}").fetchone()[0],0)

    def test_reject_ledger_symlink(self):
        self.cli("init")
        original=self.home/"unrelated"
        original.write_text("private")
        self.db.symlink_to(original)
        self.cli("status",error="UNSAFE_PATH")
        self.assertEqual(original.read_text(),"private")

    def test_project_overrides_at_one_git_revision(self):
        self.cli("init")
        method = dict(title="预约冲突", trigger="同一时段", exclude="查询", detail="独立复验")
        records = {"*": {"R/room": {"method": dict(method,detail="共用")}},
                   self.scope: {"R/room": {"method":method},"W/batch":{"method":None}},
                   "project/other": {"W/other": {"method":dict(method,detail="其他项目")}}}
        evolution._commit("", records, dict(scope=self.scope,name="R/room",action="test"))
        self.cli("new","预约",error="METHODS_UNAVAILABLE")
        self.cli("new","预约",git=True)
        actual = self.frozen()["library"]["pack"]
        self.assertEqual(actual,catalog.specialties(self.scope))
        self.assertEqual(actual["methods"]["R/room"],method)
        self.assertNotIn("W/other",actual["methods"])
        self.assertNotIn("W/batch",actual["methods"])
