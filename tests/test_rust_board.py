"""Run the actual Rust watcher against isolated process-based fixture boards."""
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import time
import unittest
from contextlib import closing
from uuid import uuid4
from gex_echo import board, mc_report, multica
from test_rust_compat import RUST
import test_rust_engine as fixtures


class Watcher(unittest.TestCase):
    def setUp(self):
        self.fx = fx = fixtures.Engine()
        self.addCleanup(fx.doCleanups)
        fx.setUp()
        fx.root.mkdir()
        self.home = fx.home
        self.folder = self.home / ".local/share/gex-echo-community/board"
        self.folder.mkdir(mode=0o700, parents=True)
        self.cfg = self.folder / "board.json"
        self.data = self.home / "remote.json"
        (fx.home / ".local/bin").mkdir()
        self.env = dict(HOME=str(fx.home), PATH=str(fx.bin), TMPDIR=str(fx.home), MULTICA_OTHER="fixture")
        for path in (fx.bin/"multica", fx.bin/"alma", fx.home/".local/bin/multica"):
            path.write_text("#!" + sys.executable + "\n" + Path(__file__).with_name("board_client.py").read_text())
            path.chmod(0o700)
        self.owner, self.ws, self.pid, self.issue = (str(uuid4()) for _ in range(4))
        self.config = dict(workflow="v2", review_count=4,
            project=dict(name="Demo", root=str(fx.root),key="demo"),
            channels=dict(multica=dict(profile="local",workspace=self.ws,project=self.pid,owner=self.owner)))
        self.state = dict(login=self.owner,comments=[], blobs={}, sent={},
            board=dict(id=self.pid, workspace_id=self.ws,visibility="private",creator_id=self.owner),
            card=dict(id=self.issue, number=2, creator_id=self.owner,creator_type="member",workspace_id=self.ws,
                project_id=self.pid, title="预约", description=fixtures.sample.NEED, status="todo"))
        self.save()

    def save(self):
        self.cfg.write_text(json.dumps(self.config))
        self.data.write_text(json.dumps(self.state))

    def cli(self,*args,error="",warn=""):
        result=subprocess.run([RUST,"board",*map(str,args or ("watch","--once"))],
            env=self.env, cwd=self.home,capture_output=True,text=True,timeout=90)
        self.state=json.loads(self.data.read_text())
        self.assertEqual(result.returncode,1 if error else 0,result.stderr+result.stdout[:120])
        self.assertEqual(result.stderr.strip(),error or warn)
        if not error:
            return json.loads(result.stdout)

    def wait(self):
        for i in range(18):
            st=self.cli()
            if st["state"] in ("HUMAN","NEEDS_INPUT","ARBITRATION","CLOSED","DEFERRED","CANCELLED"):
                if self.state["card"].get("column")=="review" or self.state["card"].get("status") in ("in_review","blocked","done","cancelled"):
                    return st
        self.fail(st)

    def comment(self,message,**fields):
        at=f"2025-01-01T00:{len(self.state['sent']):02}:10+00:00"
        c=dict(id=str(uuid4()),issue_id=self.issue,author_id=self.owner,author_type="member",type="comment",
            content=message,revision=1,created_at=at,updated_at=at,parent_id=list(self.state["sent"].values())[-1])
        c.update(fields)
        self.state["comments"].append(c)
        self.save()
        return c

    def compare(self,st):
        with closing(board.Project(self.cfg)) as p:
            cid=st["card"]
            row=p.link(cid)
            self.assertEqual(row["notified"],st["rev"])
            self.assertEqual(p.describe(dict(id=cid,chat=dict(paneId=row["pane"]))), st)
            content,paths=mc_report.render(st, st["folder"])
            comment=self.state["comments"][-1]
            self.assertEqual(comment["content"],content)
            self.assertEqual(sorted(a["filename"] for a in comment["attachments"]),sorted(p.name for p in paths))
            notice=p.db.execute("SELECT * FROM mc_notice WHERE card=? AND rev=?",(cid,st["rev"])).fetchone()
            self.assertEqual(notice["signature"], multica._signature(comment))

    def test_multica_full_roundtrip(self):
        for gate in range(1,5):
            st=self.wait()
            self.assertEqual((st["state"],st["gate"]),("HUMAN",gate))
            self.compare(st)
            if gate==1:
                self.assertEqual(len(self.state["comments"][-1]["attachments"]),1)
                self.comment("通过",author_id=str(uuid4()))
                self.comment("通过",revision=2)
                self.comment("通过",source_task_id="tool")
                self.comment("通过",parent_id=None)
                self.comment("V1 R0 通过",parent_id=None)
                self.comment("通过",attachments=[{"id":"x"}])
                self.assertEqual(self.cli(),st)
                self.assertEqual(len(self.state["sent"]),1)
            self.comment(f"V{st['generation']} R{st['rev']} 通过",parent_id=None)
            after=self.cli()
            self.assertGreater(after["rev"],st["rev"])
        self.assertEqual(after["state"],"CLOSED")
        self.compare(after)
        self.assertEqual(self.cli()["state"],"IDLE")

    def test_material_and_receipt(self):
        st=self.wait()
        previous=self.state["comments"][0]["content"]
        self.state["comments"][0]["content"]="changed"
        self.save()
        self.cli(error="MULTICA_NOTICE_CHANGED")
        self.state["comments"][0]["content"]=previous
        self.state["card"]["description"]+="\n限工作日"
        self.comment("通过")
        self.cli(error="SOURCE_CHANGED")
        self.comment("更新材料")
        restarted=self.cli()
        self.assertEqual(restarted["state"],"WORK")
        self.assertGreater(restarted["generation"],st["generation"])
        self.assertEqual(self.wait()["gate"],1)

    def test_scope_bytes_and_recovery(self):
        self.state["login"]=str(uuid4())
        self.save()
        self.cli(error="MULTICA_OWNER")
        self.state.update(login=self.owner,corrupt=True)
        self.save()
        for _ in range(3):
            self.cli()
        self.cli(error="MULTICA_BYTES")
        with closing(sqlite3.connect(self.cfg.with_name("board.sqlite"))) as db:
            self.assertIsNone(db.execute("SELECT notified FROM board_link").fetchone()[0])
            self.assertFalse(db.execute("SELECT * FROM mc_notice").fetchall())
        self.state.update(corrupt=False)
        self.save()
        self.compare(self.cli())
        self.assertEqual(len(self.state["comments"]),1)
        self.config["channels"]["multica"]["owner"]=str(uuid4())
        self.save()
        self.cli(error="MULTICA_CHANGED")

    def test_alma_scope_pane_and_stale(self):
        root=str(self.fx.root)
        self.config["channels"]=dict(alma=dict(id="b_demo"))
        self.state.update(board=dict(id="b_demo",cwd=root,parallel=0,agent="codex"),
            card=dict(id="c_test",boardId="b_demo",column="todo",title="预约",body=fixtures.sample.NEED), sent=[])
        self.save()
        st=self.wait()
        self.assertEqual(st,self.cli("status"))
        self.assertEqual(len(self.state["sent"]),1)
        self.state["card"]["column"]="done"
        self.save()
        self.assertEqual(self.cli()["state"],"HUMAN")
        self.assertEqual(self.state["card"]["column"],"review")
        self.state["card"]["chat"]["paneId"]="wrong"
        self.save()
        self.cli("status",error="WRONG_PANE")
        self.state["card"]["chat"]["paneId"]="pane"
        self.save()
        req=("reply","c_test",st["generation"],st["rev"],"通过")
        self.assertEqual(self.cli(*req)["gate"],2)
        self.cli(*req,error="STALE")
        self.state["board"]["parallel"]=1
        self.save()
        self.cli(error="ALMA_AUTO_RUN")

    def test_native_bridge_routed_project(self):
        key="branch"
        target=self.home/"project-b"
        target.mkdir()
        self.config["issue_projects"]=[dict(key=key,root=str(target),name="B",issues=[self.issue])]
        agent=str(uuid4())
        self.config["channels"]["multica"]["agent"]=agent
        self.state["card"].update(assignee_type="agent",assignee_id=agent)
        self.save()
        folder=self.home/".multica"
        folder.mkdir()
        (folder/"daemon_task_context.json").write_text(json.dumps(dict(managed_by="multica-daemon-task",
            agent_id=agent,issue_id=self.issue)))
        req='{"type":"control_request","request_id":"start"}\n{"type":"user"}\n'
        env=dict(self.env,MULTICA_TOKEN="fixture",MULTICA_WORKSPACE_ID=self.ws)
        p=subprocess.Popen([RUST,"--output-format","stream-json"],stdin=subprocess.PIPE,stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,cwd=self.home,env=env,text=True)
        with p:
            try:
                p.stdin.write(req)
                p.stdin.flush()
                ticket=self.folder/"inbox"/(self.issue+".ready")
                for _ in range(150):
                    if ticket.exists() or p.poll() is not None:
                        break
                    time.sleep(.05)
                self.assertTrue(ticket.exists(),p.poll())
                st=self.wait()
                self.assertTrue(Path(st["folder"]).is_relative_to(target))
                self.assertTrue((self.folder/"projects"/key/"board.sqlite").exists())
                self.assertEqual(self.state["comments"][-1]["author_type"],"agent")
                out,err=p.communicate(timeout=8)
                self.assertEqual((p.returncode,err),(0,""))
                self.assertEqual(json.loads(out.splitlines()[0])["type"],"control_response")
                self.assertEqual(json.loads(out.splitlines()[-1])["subtype"],"success")
                self.assertFalse(ticket.exists())
            finally:
                if p.poll() is None:
                    p.terminate()

    def test_attachment_intake(self):
        self.fx.prepare(2)
        self.config["review_count"]=2
        aid=str(uuid4())
        payload="可提前预约".encode()
        self.state["blobs"][aid]=payload.hex()
        self.state["card"]["attachments"]=[dict(issue_id=self.issue,id=aid,filename="note.txt",uploader_type="member",
            uploader_id=str(uuid4()),workspace_id=self.ws,size_bytes=len(payload))]
        self.save()
        self.assertEqual(self.cli(warn="CARD_INPUT ATTACHMENT_SCOPE")["state"],"IDLE")
        self.state["card"]["attachments"][0]["uploader_id"]=self.owner
        self.save()
        # The fixture worker accounts for row1 only. Ignoring this attachment must stop approval.
        self.assertIn("MISSING_SOURCE",self.cli()["feedback"])
        with closing(board.Project(self.cfg)) as p:
            st=p.status("mc_"+self.issue)
            source=p.s.vault.get(st["version"])
            self.assertEqual(source["entries"]["row2"],"附件 · note.txt\n可提前预约")

    def test_grouped_reviews(self):
        self.fx.prepare(2)
        self.config["review_count"]=2
        self.save()
        st=self.wait()
        self.assertEqual(st["review_gates"],[1,2])
        self.compare(st)
        self.comment("退回：请澄清预约角色")
        self.assertEqual(self.cli()["gate"],1)

    def test_one_review(self):
        self.fx.prepare(1)
        self.config["review_count"]=1
        self.save()
        st=self.wait()
        self.assertEqual(st["review_gates"],[1,2,3,4])
        self.compare(st)
        self.comment("通过")
        self.compare(self.cli())
