"""Drive the Rust executable with two throwaway CLI protocol simulators."""
import base64
import json
import os
import sqlite3
import subprocess
import sys
import unittest
from contextlib import closing
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from gex_echo import board,delivery,evolution,project_files,flow,checks
from gex_echo.tests import test_reservation as sample
from test_rust_compat import RUST
from gex_echo.documents import sha

STUB=r'''
import json,sys
from pathlib import Path
folder=Path(__file__).parent
worker=sys.argv[1]=="exec"
if sys.argv[1]=="mcp":
    sys.exit()
request=json.load(sys.stdin)
if not worker:
    request=json.loads(request["message"]["content"][-1]["text"])
key=str(request["gate"])+request["phase"]
assert worker==(request["phase"]=="W")
if "files" in request:
    key+="-restate"
with (folder/"seen").open("a") as stream:
    stream.write(json.dumps(request)+"\n")
text=(folder/key).read_text()
if request.get("findings"):
    answer=json.loads(text)
    answer["rechecks"]={k:dict(observation="T1",actual="已复验仍有分歧") for k in request["findings"]}
    text=json.dumps(answer)
if worker:
    print(json.dumps(dict(type="item.completed",item=dict(type="agent_message",text=text))))
    print(json.dumps(dict(type="turn.completed")))
else:
    print(json.dumps(dict(type="result",subtype="success",num_turns=1,is_error=False,result=text)))
'''


class Engine(unittest.TestCase):
    def setUp(self):
        self.home=Path(self.enterContext(TemporaryDirectory())).resolve()
        self.root=self.home/"work"
        self.cfg=self.root/".gex/project.json"
        self.bin=self.home/"bin"
        self.bin.mkdir()
        self.search_path=str(self.bin)
        self.enterContext(patch.dict(os.environ,HOME=str(self.home)))
        self.enterContext(patch.object(evolution,"_HOME",self.home/"methods"))
        for name in ["codex","claude"]:
            path=self.bin/name
            path.write_text("#!"+sys.executable+"\n"+STUB)
            path.chmod(0o700)
        self.model=sample.Simulated()
        self.prepare()

    def prepare(self,risk=4):
        for g in range(1,5):
            for phase in ("W","R1","R2"):
                result=json.loads(self.model.run(phase,json.dumps(dict(gate=g)),"fixture",30).text)
                result["risk"]["count"]=risk
                self.set(str(g)+phase,result)
        self.set("4R2-restate",dict(verdict="RESTATE",behavior=sample.RULE,open_questions=[]))

    def set(self,key,data):
        (self.bin/key).write_text(json.dumps(data))

    def cli(self,*args,error=None):
        result=subprocess.run([RUST,"--project",self.root,*map(str,args)],
                              env={"HOME":str(self.home),"PATH":self.search_path},
                              capture_output=True,timeout=180,text=True,cwd=self.home)
        self.assertEqual(result.returncode,1 if error else 0,result.stderr)
        self.assertEqual(result.stderr.strip(),error or "")
        if error:
            self.assertFalse(result.stdout)
        elif args[0]!="init":
            return json.loads(result.stdout)

    def start(self,reviews=4,*extra):
        self.cli("init","--reviews",reviews)
        self.cli("new","预约","--body",sample.NEED,*extra)
        return self.cli("run")

    def reply(self,st,text="通过",error=None):
        return self.cli("reply",st["card"],st["rev"],text,error=error)

    def assert_pending(self,st,gate):
        self.assertEqual((st["gate"],st["state"]),(gate,"HUMAN"),st)
        with closing(board.Project(self.cfg)) as p:
            cid=st["card"]
            self.assertEqual(p.describe(p.board.card(cid)),st)
            project_files.deliver(p.s,"local",p.status(cid),p.output,st["title"],cid)

    def test_full_client_roundtrip(self):
        st=self.start()
        for gate in range(1,5):
            self.assert_pending(st,gate)
            old=st
            st=self.reply(st)
            if gate<4:
                self.reply(old,error="STALE")
        self.assertEqual(st["state"],"CLOSED")
        prompts=[json.loads(line) for line in (self.bin/"seen").read_text().splitlines()]
        self.assertEqual(len(prompts),13)
        for row in prompts:
            if row["phase"]=="R1":
                for key in ["candidate","feedback","disposition","preferences","findings","returned"]:
                    self.assertNotIn(key,row)
        self.assertEqual(set(prompts[-2]),{"gate","phase","files","contract"})
        with closing(board.Project(self.cfg)) as p:
            self.assertEqual(p.db.execute("SELECT count(*) FROM invocation").fetchone()[0],12)
            self.assertEqual(p.db.execute("SELECT count(*) FROM call_record").fetchone()[0],13)
            archive=self.home/"python.zip"
            summary=delivery.export(p.s,"local",p.status(st["card"])["task_id"],archive)
            expected=delivery.verify(archive,summary["archive_sha256"],render=True)
            self.assertEqual(expected["rendered_diagrams"],2)
            native=next(Path(st["folder"]).glob("*.zip"))
            self.assertEqual(native.read_bytes(),archive.read_bytes())
            self.assertEqual(self.cli("verify","--archive",archive,"--sha256",summary["archive_sha256"],"--render"),expected)
            self.assertEqual(delivery.verify(native,summary["archive_sha256"]),summary)
            self.cli("verify","--archive",archive,"--sha256","0"*64,error="ARCHIVE_CHANGED")
            project_files.deliver(p.s,"local",p.status(st["card"]),p.output,st["title"],st["card"])
        reopened=self.cli("amend",st["card"],st["rev"],"copy","P1","更新提示")
        self.assertEqual((reopened["state"],reopened["gate"]),("WORK",3))
        restored=self.cli("restore",st["card"],reopened["rev"],"撤销调整")
        self.assertEqual(restored["state"],"CLOSED")
        self.assertEqual(native.read_bytes(),archive.read_bytes())
        self.assertEqual(self.cli("new","下一条")["state"],"WORK")

    def test_trials_and_grouped_approvals(self):
        self.prepare(risk=1)
        st=self.start(1,"--trial-g2")
        self.assert_pending(st,1)
        st=self.reply(st)
        self.assert_pending(st,2)
        st=self.reply(st)
        self.assertEqual(st["state"],"TRIAL_ENDED")
        self.assertFalse(list(self.root.rglob("*.zip")))
        self.cli("new","合并验收","--body",sample.NEED)
        st=self.cli("run")
        self.assert_pending(st,4)
        self.assertEqual(st["review_gates"],[1,2,3,4])
        self.assertEqual(len(st["included"]),3)
        st=self.reply(st)
        native=next(Path(st["folder"]).glob("*.zip"))
        self.assertEqual(delivery.verify(native,sha(native.read_bytes()))["approvals"],1)

    def test_wait_for_human_then_retry(self):
        self.set("1W",dict(verdict="NEEDS_INPUT",question="是否允许重复预约？"))
        st=self.start()
        self.assertEqual(st["state"],"NEEDS_INPUT")
        self.assertEqual(self.cli("run"),st)
        self.assertEqual(len((self.bin/"seen").read_text().splitlines()),1)
        (self.bin/"1W").write_text("invalid")
        paused=self.reply(st,"补充：不允许")
        self.assertEqual(paused["state"],"BLOCKED_RUNTIME")
        self.prepare()
        current=self.reply(paused,"重试")
        self.assert_pending(current,1)
        self.assertGreater(current["rev"],paused["rev"])
        seen = [json.loads(line) for line in (self.bin/"seen").read_text().splitlines()]
        self.assertIn("不允许", str(seen[-1]["clarifications"]))

    def test_local_readback_and_approval_binding(self):
        st=self.start()
        self.assert_pending(st,1)
        draft=Path(st["folder"])/"G1-V1"/"scope.md"
        data=draft.read_bytes()
        draft.write_text("changed")
        self.reply(st,error="OUTPUT_CONFLICT")
        draft.write_bytes(data)
        with closing(sqlite3.connect(self.cfg.with_name("board.sqlite"))) as db:
            db.execute("UPDATE board_link SET notified=NULL")
            db.commit()
        self.reply(st,error="NOT_NOTIFIED")
        self.assertEqual(self.cli("status"),st)
        stopped=self.reply(st,"终止：重复")
        self.assertEqual(stopped["state"],"CANCELLED")

    def test_v1_archive_roundtrip(self):
        head=dict(deployment_scope="offline/fixture",source="brief",source_ids=["row1"],
                  version=flow.digest("v1 input"),task_id="job",state="CLOSED",generation=4,
                  gate=4,rev=18)
        rule=dict(id="B1",source="row1",behavior=sample.RULE,test=sample.TEST)
        originals={}
        rows=[]
        for gate in range(1,5):
            files={name:"[B1] "+sample.RULE for name in checks.FILES[gate]}
            if gate==4:
                files["acceptance.md"]="[B1] "+sample.TEST
            original=dict(summary="预约",files=files,rules=[rule])
            originals[gate]=original
            rows.append(dict(gate=gate,generation=gate,packet=flow.digest(["packet",gate]),
                             candidate=flow.digest(original),review="已核对"))
        head.update({k:rows[-1][k] for k in ["packet","candidate"]})
        data,report=delivery._build(head,rows,lambda row: originals[row["gate"]])
        archive=self.home/"archive.zip"
        archive.write_bytes(data)
        self.assertEqual(self.cli("verify","--archive",archive,"--sha256",sha(data)),report)
        archive.write_bytes(data+b"garbage")
        self.cli("verify","--archive",archive,"--sha256",sha(archive.read_bytes()),error="INVALID_ARCHIVE")

    def test_split_and_risk_escalation(self):
        self.prepare(risk=2)
        st=self.start(1)
        self.assert_pending(st,2)
        self.assertEqual(st["review_gates"],[1,2])
        st=self.reply(st)
        self.assert_pending(st,4)
        self.assertEqual(st["review_gates"],[3,4])
        result=self.reply(st)
        archive=next(Path(result["folder"]).glob("*.zip"))
        self.assertEqual(delivery.verify(archive,sha(archive.read_bytes()))["approvals"],2)

    def test_g1_disagreement(self):
        self.model.review_direction="stop"
        self.prepare()
        st=self.start()
        self.assertEqual(st["state"],"ARBITRATION")
        self.assertFalse(list(Path(st["folder"]).rglob("scope.md")))
        self.assertEqual(self.reply(st,"终止：暂不实施")["state"],"CANCELLED")

    def enable_browser(self):
        self.model.ui=True
        self.prepare()
        self.search_path=os.pathsep.join([str(self.bin),os.environ["PATH"]])

    @unittest.skipUnless(os.getenv("PM_VERIFY_BROWSER")=="1","isolated Ego Browser")
    def test_offline_interaction(self):
        self.enable_browser()
        st=self.reply(self.reply(self.start()))
        self.assert_pending(st,3)
        seen=[json.loads(row) for row in (self.bin/"seen").read_text().splitlines()]
        r2=seen[-1]
        actual=r2["interaction"]
        self.assertEqual(actual["external_requests"],0)
        self.assertEqual([c["step"] for c in actual["clicks"]],["S1:open","S1:confirm"])
        self.assertEqual(actual["after"]["text"],"时段已占用，请改选")
        self.assertEqual(r2["prototype_screenshot"]["sha256"],actual["screenshot"])
        with closing(board.Project(self.cfg)) as p:
            body=json.loads(p.db.execute("SELECT body FROM attempt WHERE head=1").fetchone()[0])
            receipt=body["R2"]["check_evidence"]
            self.assertEqual(p.s.vault.get(receipt["interaction"]),actual)
            files=p.s.vault.get(receipt["files"])
            for key in ("trace","screenshot"):
                self.assertEqual(sha(base64.b64decode(files[key],validate=True)),actual[key])
            record=json.loads(base64.b64decode(files["trace"]))
            self.assertEqual(record["binding"]["candidate"],actual["digest"])
            self.assertEqual(record["binding"]["plan"],actual["plan"])
            proof=p.s.vault.get(body["R2"]["evidence"])
            self.assertEqual(proof["preview"]["capture"],receipt["files"])
            self.assertEqual(proof["image_sha256"],[actual["screenshot"]])
        result=self.reply(self.reply(st))
        self.assertEqual(result["state"],"CLOSED")
        archive=next(Path(result["folder"]).glob("*.zip"))
        self.assertEqual(delivery.verify(archive,sha(archive.read_bytes()))["approvals"],4)

    @unittest.skipUnless(os.getenv("PM_VERIFY_BROWSER")=="1","isolated Ego Browser")
    def test_dead_control_returns_to_worker(self):
        self.enable_browser()
        answer=json.loads((self.bin/"3W").read_text())
        answer["candidate"]["files"]["prototype.html"]=sample.UI.replace("hidden=false","hidden=true")
        self.set("3W",answer)
        st=self.reply(self.reply(self.start()))
        self.assertEqual((st["gate"],st["state"]),(3,"ARBITRATION"),st)
        self.assertIn("点击后无可见",st["feedback"])
        with closing(board.Project(self.cfg)) as p:
            refs=p.db.execute("SELECT feedback FROM invocation WHERE feedback IS NOT NULL").fetchall()
            self.assertEqual(len(refs),3)
            for row in refs:
                c=p.s.vault.get(row[0])["result"]["clicks"][0]
                self.assertEqual(c["before"],c["after"])
        seen=[json.loads(row) for row in (self.bin/"seen").read_text().splitlines()]
        self.assertFalse(any(row["gate"]==3 and row["phase"]=="R2" for row in seen))

    def test_pause_instead_of_simulated_browser_result(self):
        self.model.ui=True
        self.prepare()
        st=self.start()
        st=self.reply(self.reply(st))
        self.assertEqual((st["gate"],st["state"]),(3,"PREVIEW_UNAVAILABLE"))
        self.assertFalse(list(self.root.rglob("*.zip")))
