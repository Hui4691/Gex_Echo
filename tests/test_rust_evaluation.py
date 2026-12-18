"""Synthetic scoring receipts exercise logic only, never a real holdout."""
import json
import secrets
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

import test_rust_engine as fixtures
from gex_echo import evaluation as ref
from gex_echo.documents import sha
from gex_echo.routes import ModelRoutes
from gex_echo.runtime import Result

BODY=dict(decision="作者：样例\n决策：确认 S4 后处理 S2",
          rules="规则：S2 --> S4\n| 用户 | 内容 |\n|---|---|\nS4 本身保留",
          boundary="边界：编号 XS2 和 S2A 不替换",recovery="重新提交 S4")
STUB=r'''
if "instruction" in request:
    with (folder/"requests").open("a") as out:
        out.write(json.dumps([worker,request])+"\n")
    inst=request["instruction"]
    if '"plan"' in inst:
        data=dict(plan="检查冲突")
    elif '"feedback"' in inst:
        if (folder/"fail").exists():
            sys.exit(1)
        data=dict(feedback="应保留首单")
    elif '"frame"' in inst:
        data=dict(frame="检查占用",read=list(request["index"])[:1])
    else:
        data=json.loads((folder/"body").read_text())
    text=json.dumps(data)
    if worker:
        print(json.dumps(dict(type="item.completed",item=dict(type="agent_message",text=text))))
        print(json.dumps(dict(type="turn.completed")))
    else:
        print(json.dumps(dict(type="result",subtype="success",num_turns=1,is_error=False,result=text)))
    sys.exit()
'''

class Evaluation(unittest.TestCase):
    def setUp(self):
        self.fx=fixtures.Engine()
        self.addCleanup(self.fx.doCleanups)
        self.fx.setUp()
        self.out=self.fx.home/"trial"
        self.fx.set("body",BODY)
        for key in ("codex","claude"):
            file=self.fx.bin/key
            file.write_text(file.read_text().replace('key=str(request["gate"])',STUB+'\nkey=str(request["gate"])'))
        self.rubric={str(i):"判据"+str(i) for i in range(5)}
        self.cases=[dict(id=f"x{i}",g1=f"独立需求{i}",materials=["原始提问","未整理附件"],
                         rubric=self.rubric,severe=["1"],topic="version",unseen=True,
                         approval="测试桩",materials_authorization="测试桩",materials_origin="样例1",
                         noise_preserved=True,alternatives=["合理方案"],exclusions=["其他流程"])
                    for i in (1,2)]
        self.setup=dict(families=dict(worker="one",reviewer="two",judge="three"),before_tuning=True,
                        owner="sample",judge_authorization="sample",model_config="sample",
                        isolation_declaration="sample",isolation_evidence="sample",
                        limits=dict(agreement=.85,miss_drop=.2,severe_drop=.2,max_false_positives=1,max_call_ratio=1.5),
                        gold=[dict(kind=k,g1="金标需求",rubric=self.rubric,
                                   met={key: k!="defect" or key!="1" for key in self.rubric},
                                   answer=dict(BODY,recovery="恢复"+str(i))) for i,k in enumerate(("correct","defect","alternative"))])

    def load(self,name):
        return ref._read(self.out/(name+".json"))

    def store(self,name,data):
        ref._write(self.out/(name+".json"),data)

    def cmd(self,action,*args,error=None):
        return self.fx.cli("evaluate",action,self.out,*args,error=error)

    def freeze(self):
        self.fx.set("setup",self.setup)
        self.fx.set("cases",self.cases)
        return self.cmd("freeze",self.fx.bin/"cases","--holdout","--setup",self.fx.bin/"setup","--materials-first")

    def calibrate(self,success=True):
        gold=self.load("answers")["gold"]
        reviews={k:dict(met={n:b==success for n,b in v["met"].items()},evidence="依据") for k,v in gold.items()}
        self.store("calibration-results",dict(family="three",receipt="test-receipt",reviews=reviews))
        return self.cmd("calibrate")

    def test_qualification_and_calibration(self):
        result=self.freeze()
        self.assertEqual(result["mode"],"holdout")
        pack,answers,pin=ref._load(self.out)
        self.assertEqual(pin,result["pin"])
        with TemporaryDirectory() as d:
            path=Path(d)/"control"
            ref.freeze(path,self.cases,setup=self.setup,holdout=True,materials_first=True)
            self.assertEqual(pack,ref._load(path)[0])
        self.assertNotIn("rubric",json.dumps(pack))
        self.cmd("run",error="CALIBRATION_REQUIRED")
        self.cmd("run","--repeats",1,error="REPEATS")
        result=self.calibrate()
        self.assertEqual(result,ref.calibrate(self.out))
        self.assertTrue(result["passed"])
        packet=self.load("calibration-results")
        packet["receipt"]="different"
        self.store("calibration-results",packet)
        self.cmd("run",error="CALIBRATION_REQUIRED")
        self.assertFalse(self.calibrate(False)["passed"])
        self.assertEqual(ref._load(self.out)[0]["mode"],"regression")
        self.cmd("calibrate",error="CALIBRATION_CLOSED")

    def test_housekeeping_and_unseen(self):
        self.cases[1]["unseen"]=False
        result=self.freeze()
        self.assertEqual(result["reason"],ref._eligibility(self.cases,self.setup))
        self.assertEqual(result["mode"],"regression")
        self.assertEqual(self.cmd("retire","保留用作反例")["mode"],"regression")
        pack=self.load("inputs")
        pack["cases"][0]["materials"].append("new")
        self.store("inputs",pack)
        self.cmd("report",error="FROZEN_INPUT_CHANGED")

    def test_python_freeze_resume_and_score(self):
        ref.freeze(self.out,self.cases[:1])
        self.fx.set("fail",True)
        self.cmd("run","--repeats",1,error="BLOCKED_RUNTIME")
        log=self.load("runs")
        trial=next(iter(log["trials"].values()))
        self.assertEqual(set(trial["calls"]),{"A","D-frame","D","A+-plan"})
        (self.fx.bin/"fail").unlink()
        result=self.cmd("run","--repeats",1)
        self.assertEqual((result["outputs"],result["calls"]),(3,13))
        current=self.load("runs")
        self.assertEqual(self.cmd("run","--repeats",1),result)
        self.assertEqual(current,self.load("runs"))
        result=self.cmd("run","--repeats",1,"--full")
        self.assertEqual((result["outputs"],result["calls"]),(7,16))
        self.cmd("run","--repeats",2,error="TRIAL_CHANGED")
        requests=[json.loads(s) for s in (self.fx.bin/"requests").read_text().splitlines()]
        self.assertEqual(len(requests),16)
        planner=[r for worker,r in requests if not worker and '"plan"' in r["instruction"]]
        self.assertEqual(len(planner),1)
        self.assertNotIn("draft",planner[0])
        self.assertNotIn("rubric",json.dumps(requests))
        self.assertEqual(self.cmd("report"),ref.report(self.out))
        blind=self.load("blind")
        for row in blind:
            self.assertEqual(row["answer"],ref.normalize(BODY))
            self.assertEqual(self.cmd("readback",row["id"]),ref.readback(self.out,row["id"]))
        scores={row["id"]:dict(met={k:k!="1" for k in self.rubric},evidence="核对",false_positives=["x","x"]) for row in blind}
        self.store("scores",dict(reviews=scores))
        t=dict(background=5,coordination=3,review=8,rework=5,waiting=3,away=1)
        before=dict(task="x1",missed=["遗漏"],minutes=t,corrections=1,new_scope=0,severe=[])
        after=dict(before,task="x2",minutes=dict(t,review=4))
        self.store("practice",dict(owner="sample",comparable="similar",before=before,after=after))
        self.assertEqual(self.cmd("report"),ref.report(self.out))
        blind[0]["answer"]["decision"]="changed"
        self.store("blind",blind)
        self.cmd("report",error="BALLOT_CHANGED")
        self.cmd("readback",blind[0]["id"],error="BALLOT_CHANGED")

    def test_contamination(self):
        ref.freeze(self.out,self.cases[:1])
        self.fx.set("body",dict(BODY,rules=self.load("answers")["marker"]))
        self.cmd("run","--repeats",1,error="CONTAMINATED_SAMPLE")
        self.assertEqual(self.load("invalid")["reason"],"marker")
        self.cmd("report",error="CONTAMINATED_SAMPLE")

    def test_isolation_evidence_is_required(self):
        self.freeze()
        self.calibrate()
        result=self.cmd("run")
        self.assertEqual(result["mode"],"regression")
        self.assertEqual(result["calls"],72)
        self.assertIn("隔离",result["reason"])
        self.assertEqual(self.cmd("report"),ref.report(self.out))


    def test_historical_scoring_receipts(self):
        # A test-only Python ledger models the old receipt contract, including
        # evidence unavailable from either real command-line client.
        class Oracle:
            routes=ModelRoutes()
            def run(self,phase,prompt,binding,timeout):
                data=json.loads(prompt)
                instruction=data["instruction"]
                body=BODY
                if '"frame"' in instruction:
                    body=dict(frame="检查冲突",read=[])
                elif '"plan"' in instruction:
                    body=dict(plan="检查冲突")
                elif '"feedback"' in instruction:
                    body=dict(feedback="保留首单")
                raw=json.dumps(body)
                return Result(raw,dict(phase=phase,harness=self.routes.route(phase).harness,
                    prompt_sha256=sha(prompt.encode()),text_sha256=sha(raw.encode()),binding=binding,
                    isolation=dict(home=secrets.token_hex(12),loaded=["prompt"],isolated=True,evidence="synthetic")))
        ref.freeze(self.out,self.cases,holdout=True,setup=self.setup)
        self.calibrate()
        self.assertEqual(ref.run(self.out,Oracle())["mode"],"holdout")
        result=self.cmd("report")
        self.assertEqual(result,ref.report(self.out))
        self.assertEqual(result["cases"],{})
        scores={}
        for trial in self.load("runs")["trials"].values():
            for arm,key in trial["ids"].items():
                scores[key]=dict(met={k:arm=="F" or k!="1" for k in self.rubric},
                                 false_positives=[],evidence="核对结果")
        self.store("scores",dict(family="three",receipt="synthetic",reviews=scores))
        self.assertEqual(self.cmd("report")["missing"],["待本人抽检"])
        first=next(iter(scores))
        self.store("owner",dict(reviewer="sample",reviews={first:scores[first]}))
        result=self.cmd("report")
        self.assertEqual(result,ref.report(self.out))
        self.assertTrue(result["f_vs_e"]["gain"])
        scores[first]["blind_limit"]="格式可辨识"
        self.store("scores",dict(family="three",receipt="synthetic",reviews=scores))
        result=self.cmd("report")
        self.assertEqual(result,ref.report(self.out))
        self.assertEqual(result["cases"],{})
        self.assertEqual(result["blind_limits"],[first])
