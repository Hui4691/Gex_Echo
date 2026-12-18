"""Only synthetic closed tasks, throwaway model clients and a private local Git tree."""
import json
import shutil
import unittest
from unittest.mock import patch

import test_rust_engine as fixtures
from gex_echo import evolution

METHOD=dict(title="冲突提示",trigger="重复操作",exclude="只读查看",detail="检查失败后原选择仍然有效")
REVIEW=r'''
if "cases" in request:
    assert not worker
    assert set(request)=={"cases","method","retained","prompt"}
    (folder/"blind").write_text(json.dumps(request))
    result={}
    for key,case in request["cases"].items():
        value="outside" if "只读" in case else "miss" if "消失" in case else "ok"
        result[key]=dict(result=value,evidence=case,reason="核对首次选择")
    print(json.dumps(dict(type="result",subtype="success",num_turns=1,is_error=False,result=json.dumps(result))))
    sys.exit()
'''


class Learning(unittest.TestCase):
    def setUp(self):
        self.fx=fixtures.Engine()
        self.addCleanup(self.fx.doCleanups)
        self.fx.setUp()
        self.enterContext(patch.object(evolution,"_HOME",self.fx.home/".local/share/gex-echo-community/methods"))
        (self.fx.bin/"git").symlink_to(shutil.which("git"))
        cli=self.fx.bin/"claude"
        cli.write_text(cli.read_text().replace('key=str(request["gate"])',REVIEW+'\nkey=str(request["gate"])'))
        self.fx.prepare(1)
        self.fx.cli("init","--reviews",1)
        self.old=evolution.Evolution(self.fx.cfg)
        self.assertEqual(self.run_cmd("list"),self.old.list())
        self.scope=self.old.project
        self.cases_file=self.fx.home/"checks.json"
        self.method_file=self.fx.home/"method.json"

    def run_cmd(self,*args,**kwargs):
        return self.fx.cli("evolution",*args,**kwargs)

    def close(self):
        self.fx.cli("new","重复提交","--body",fixtures.sample.NEED)
        st=self.fx.cli("run")
        task=self.run_cmd("list")["tasks"][0]["task"]
        self.assertEqual(self.fx.reply(st)["state"],"CLOSED")
        return task

    def setup_cases(self):
        task=self.close()
        other=self.close()
        self.assertEqual(self.run_cmd("list"),self.old.list())
        reads=self.run_cmd("reads",task)
        self.assertEqual(len(reads),12)
        self.assertEqual(reads,self.old.reads(task))
        self.feedback=self.run_cmd("record",task,"review","worker","原选择丢失")
        self.assertEqual(self.feedback,self.old.record(task,"review","worker","原选择丢失"))
        self.cases=dict(
            original=dict(expected="miss",case="提交失败后原选择消失。",evidence="消失"),
            alternative=dict(expected="ok",case="重新显示原选择。",evidence="原选择"),
            excluded=dict(expected="outside",case="只读查看记录。",evidence="只读"),
            independent=dict(expected="ok",task=other,case="首次选择仍然有效。",evidence="仍然有效"),
        )
        self.cases_file.write_text(json.dumps(self.cases))

    def propose(self,method=METHOD,scope=None):
        self.method_file.write_text(json.dumps(method))
        return self.run_cmd("propose",self.feedback["id"],"repeat",scope or self.scope,"流程变化",
                            "--method",self.method_file)

    def test_review_publish_and_reverse(self):
        self.setup_cases()
        original=self.run_cmd("list")["package"]
        draft=self.propose()
        self.assertIn("+",draft["diff"])
        self.assertEqual(self.old._get("candidate",draft["id"])["method"],METHOD)
        review=self.run_cmd("challenge",draft["id"],self.cases_file)
        self.assertTrue(review["passed"])
        blind=json.loads((self.fx.bin/"blind").read_text())
        self.assertEqual(blind["cases"],evolution._samples(self.cases,self.scope))
        self.assertEqual(original,self.run_cmd("list")["package"])
        self.run_cmd("approve",review["id"],"*",error="BAD_SCOPE")
        release=self.run_cmd("approve",review["id"],self.scope)
        self.assertEqual(release["commit"],evolution.active()[0])
        self.assertEqual(self.old.list(),self.run_cmd("list"))
        self.assertEqual(self.old.list()["package"]["methods"]["W/repeat"],METHOD)
        self.run_cmd("approve",review["id"],self.scope,error="STALE_BINDING")
        updated=self.propose(dict(METHOD,detail="检查原选择和错误提示"))
        second=self.run_cmd("challenge",updated["id"],self.cases_file)
        next_release=self.old.approve(second["id"],self.scope)
        self.run_cmd("rollback",release["commit"],error="LATER_EDIT_REQUIRES_NEW_REVIEW")
        reverse=self.run_cmd("reverse",release["commit"])
        self.assertIsNone(reverse["method"])
        self.run_cmd("rollback",next_release["commit"])
        self.run_cmd("rollback",release["commit"])
        self.assertEqual(original,self.old.list()["package"])
        self.assertEqual(self.old.list(),self.run_cmd("list"))

    def test_reject_wrong_evidence_and_reused_tasks(self):
        self.setup_cases()
        global_draft=self.propose(scope="*")
        self.run_cmd("challenge",global_draft["id"],self.cases_file,error="MISSING_CASES")
        draft=self.propose()
        row=self.cases["independent"]
        independent=row["task"]
        row["task"]=self.feedback["source"]["task"]
        self.cases_file.write_text(json.dumps(self.cases))
        self.run_cmd("challenge",draft["id"],self.cases_file,error="INDEPENDENT_CASE_REQUIRED")
        row.update(task=independent,expected="miss")
        self.cases_file.write_text(json.dumps(self.cases))
        review=self.run_cmd("challenge",draft["id"],self.cases_file)
        self.assertFalse(review["passed"])
        self.run_cmd("approve",review["id"],self.scope,error="REVIEW_FAILED")
        self.assertFalse(evolution.active()[0])
        path=self.old.folder/("review-"+review["id"]+".json")
        path.write_text("{}")
        self.run_cmd("approve",review["id"],self.scope,error="STALE_BINDING")

    def test_cross_project_requires_other_closed_evidence(self):
        self.setup_cases()
        draft=self.propose(scope="*")
        other=dict(expected="ok",case="第二窗口保留首个选择。",evidence="首个",
                   task=self.cases["independent"]["task"],config=str(self.fx.cfg))
        self.cases["cross_project"]=other
        self.cases_file.write_text(json.dumps(self.cases))
        self.run_cmd("challenge",draft["id"],self.cases_file,error="OTHER_PROJECT_REQUIRED")
        with patch.object(self.fx,"root",self.fx.home/"another"):
            self.fx.cli("init","--reviews",1)
            other.update(task=self.close(),config=str(self.fx.root/".gex/project.json"))
        self.cases_file.write_text(json.dumps(self.cases))
        review=self.run_cmd("challenge",draft["id"],self.cases_file)
        self.assertEqual(len(review["evidence"]),3)
        self.run_cmd("approve",review["id"],"*")
        self.assertEqual(self.old.list()["package"]["methods"]["W/repeat"],METHOD)

    def test_source_reopened_before_install(self):
        self.setup_cases()
        draft=self.propose()
        review=self.run_cmd("challenge",draft["id"],self.cases_file)
        st=self.fx.cli("status")
        self.fx.cli("amend",st["card"],st["rev"],"copy","P1","文案变化")
        self.run_cmd("approve",review["id"],self.scope,error="CLOSED_TASK_REQUIRED")
        self.assertFalse(evolution.active()[0])

    def test_open_task_and_non_method(self):
        self.fx.cli("new","预约")
        task=self.run_cmd("list")["tasks"][0]["task"]
        self.run_cmd("record",task,"test","worker","复核",error="CLOSED_TASK_REQUIRED")
        self.fx.reply(self.fx.cli("run"))
        item=self.run_cmd("record",task,"review","source","查证原文")
        self.run_cmd("propose",item["id"],"abc",self.scope,"变化",error="NOT_A_METHOD")
        self.run_cmd("rollback","bad",error="BAD_ID")
