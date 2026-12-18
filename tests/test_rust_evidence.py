"""Paired evidence and assembly tests, including intentionally inconsistent inputs."""
import json
import unittest
from copy import deepcopy
from pathlib import Path
from tempfile import TemporaryDirectory

from gex_echo import assembly, checks, flow
from gex_echo.tests import test_reservation as sample
from gex_echo.preview import generic
from test_rust_compat import BIN, run


class Evidence(unittest.TestCase):
    def setUp(self):
        self.root=Path(self.enterContext(TemporaryDirectory())).resolve()
        self.prior=[]
        self.delta={}
        for gate in range(1,5):
            draft=self.sample("W",gate)["candidate"]
            if gate==4:
                self.delta=draft
            else:
                self.prior.append(draft)

    def sample(self,phase,gate,**extra):
        prompt=json.dumps(dict(gate=gate,**extra))
        return json.loads(sample.Simulated().run(phase,prompt,"local",30).text)

    def call(self,action,data,context=None,error=None):
        request=dict(action=action,data=data,context=context or dict(prior=self.prior))
        return run(self.root,BIN/"examples/evidence",request=request,error=error)

    def compose(self,**extra):
        delta=dict(self.delta,**extra)
        expected=assembly.compose(self.prior,delta)
        actual=self.call("compose",delta)
        self.assertEqual(expected,actual)
        assembly.verify(self.prior,actual)
        self.assertTrue(self.call("verify",actual))
        return actual

    def test_four_gates(self):
        for gate,candidate in enumerate(self.prior+[self.compose()],1):
            ctx=dict(entries={"row1":sample.NEED},gate=gate,workflow="v2",
                     prior_rules=[d["rules"] for d in self.prior[:gate-1]],candidate=candidate)
            if gate>1:
                ctx["upstream"]=self.prior[gate-2]
            expected=checks.candidate(candidate,gate,{"row1"},ctx["prior_rules"],
                                      workflow="v2",upstream=ctx.get("upstream"))
            self.assertEqual(self.call("candidate",candidate,ctx),expected)
            plan=self.sample("R1",gate)["plan"]
            self.assertEqual(self.call("plan",plan,ctx),checks.plan(plan,{"row1"},gate=gate))
            ctx["plan"]=plan
            result=self.sample("R2",gate)
            obs=result["observations"]
            expected=checks.review(obs,plan,candidate,gate=gate,workflow="v2")
            self.assertEqual(self.call("review",obs,ctx),expected)
            if gate==1:
                self.assertEqual(self.call("brief",candidate),checks.brief(candidate))
                self.call("analysis",result["analysis"],ctx)
                self.call("analysis",dict(result["analysis"],current="猜测现状"),ctx,"G1_ANALYSIS_EVIDENCE")
                self.call("plan",[dict(plan[0],counterexample=plan[0]["step"])],ctx,"MISSING_GOAL_CHECK")
            if gate==4:
                missing=deepcopy(obs)
                missing[0]["scenarios"]=[]
                self.call("review",missing,ctx,"UNREVIEWED_SCENARIO")
                missing=deepcopy(obs)
                missing[0]["evidence"].pop()
                self.call("review",missing,ctx,"UNREVIEWED_DELIVERY_PAIR")
            obs[0]["evidence"][0]["quote"]="自行判断"
            self.call("review",obs,ctx,"EVIDENCE_MISMATCH")

    def test_reuse_scope_and_order(self):
        self.prior[0]["files"]["scope.md"]+="\n适用范围：仅工作日\n适用范围：仅工作日"
        design=self.prior[1]["files"]
        experience=self.prior[2]["files"]
        design["scenarios.md"]+="\n| S10 | B1 | 值班员 | 空闲 | 人工 & 确认 | 成功 | 已占 | 取消 |\n| S2 | B1 | 访客 | 无效 | 提交 | 拒绝 | 无 | 返回 |"
        experience["map.md"]+="\n| P10 | 登记 | 服务台 / 预约 | 节点 | 切换 | 登记 | - | S10 |\n| P2 | 刷新 | P10 | 节点 | 打开 | 确认 | - | S2 |"
        experience["controls.md"]+="\n## P10\n登记说明\n## P2\n刷新说明\n"
        experience["demo.md"]+="\nS10 登记成功\nS2 拒绝"
        final=self.compose(guide=True)
        self.assertEqual(final["files"]["acceptance.md"].count("仅工作日"),1)
        self.assertEqual(final["files"]["prd.md"].count("[B1] "+sample.RULE),1)
        self.assertIn("guide.md",final["assembly"]["sources"]["G2/scenarios.md"]["uses"])
        self.assertEqual(final["files"]["sequence.md"],design["sequence.md"])
        old=assembly.compose(self.prior,dict(self.delta,guide=True),carry_limits=False)
        self.assertTrue(self.call("verify",old))
        final["files"]["prd.md"]+="窜改"
        self.call("verify",final,error="ASSEMBLY_MISMATCH")

    def test_legacy_flow(self):
        self.prior[0]["files"].update({"facts.md":"资料说明","flow.md":"流程\n" + chr(96)*3 + "mermaid\nflowchart LR\nA-->B\n" + chr(96)*3})
        self.compose()
        files=self.prior[0]["files"]
        files.pop("facts.md")
        files["scope.md"]+="\n"+files.pop("flow.md")
        self.compose()

    def test_missing_or_changed_source(self):
        final=self.compose()
        self.prior[0]["files"]["scope.md"]+="\n补充限制"
        self.call("verify",final,error="STALE_SOURCE")
        self.prior[1]["rules"][0]["test"]="改写验收判据"
        self.call("compose",self.delta,error="APPROVED_RULE_CHANGED")
        self.prior[1]["rules"][0]["test"]=sample.TEST
        self.prior[2]["files"]["map.md"]=sample.MAP.replace("S1","S2")
        self.call("compose",self.delta,error="SCENARIO_MISMATCH")

    def test_click_contract_and_static_ui(self):
        files=self.prior[2]["files"]
        del files["demo.md"]
        files.update({"prototype.html":sample.UI,"map.md":sample.MAP.replace("节点","页面").replace("| - |","| #room |")+"\nS1: open confirm"})
        final=self.compose(guide=True)
        self.assertEqual(final["files"]["prototype.html"],sample.UI)
        candidate=self.prior[2]
        plan=self.sample("R1",3)["plan"]
        before,opened,after=[dict(text=label,selected=[]) for label in ["选择","确认","时段已占用"]]
        clicks=[dict(step="S1:open",label="选择",before=before,after=opened),
                dict(step="S1:confirm",label="确认",before=opened,after=after)]
        interaction=dict(digest=flow.digest(candidate),plan=flow.digest(plan),before=before,after=after,
                         screenshot="a"*64,trace="b"*64,external_requests=0,clicks=clicks)
        ctx=dict(interaction=interaction,candidate=candidate,plan=plan,preview_profile=generic.PROFILE)
        checks.validate_interaction(interaction,candidate,plan,profile=generic.PROFILE)
        self.assertTrue(self.call("interaction",None,ctx))
        interaction["external_requests"]=1
        self.call("interaction",None,ctx,"INTERACTION_FAILED")
        interaction["external_requests"]=0
        clicks[1]["before"]=after
        self.call("interaction",None,ctx,"INTERACTION_FAILED")
        files["prototype.html"]=sample.UI.replace('id="send"','id="room"')
        self.call("compose",self.delta,error="INVALID_ANCHOR")
        files["prototype.html"]=sample.UI+"<img src='out.png'>"
        self.call("compose",self.delta,error="OFFLINE_HTML_ONLY")
        files["prototype.html"]=sample.UI.replace('data-pm="open"','data-pm="missing"')
        self.call("compose",self.delta,error="CHECK_CONTROLS")
