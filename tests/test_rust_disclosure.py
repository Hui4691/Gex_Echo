"""Compare every visible field and READ transition against the baseline."""
import json
import os
import unittest
from copy import deepcopy
from datetime import datetime
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from gex_echo import catalog, disclosure, evolution, flow
from gex_echo.tests import test_reservation as booking
from test_rust_compat import BIN, run

TOOL = BIN / "examples/disclose"


class Disclosure(unittest.TestCase):
    def setUp(self):
        self.root=Path(self.enterContext(TemporaryDirectory())).resolve()
        self.enterContext(patch.dict(os.environ,HOME=str(self.root)))
        self.enterContext(patch.object(evolution,"_HOME",self.root/"methods"))
        (self.root/".gex").mkdir()

    def context(self, gate=1, phase="W", version="v2"):
        cat=catalog.Catalog(gate,phase,version)
        ctx=dict(workflow=version, gate=gate, phase=phase, scope="样例", required="要求",
                 contract="约定",entries={"row1":"预约"},clarifications=[],
                 effective_decisions={},prior_rules=[],media=[],skill_directory=cat.list(),
                 methods=[cat.read(e["id"],e["version"]) for e in cat.list()],references={})
        return ctx

    def library(self,trial=False):
        rows=[dict(id="rule",type="constraint",source="条款",summary="不得重复"),
              dict(id="historical",type="history",source="历史",summary="旧设计"),
              dict(id="worker",type="preference",source="偏好",summary="仅起草端"),
              dict(id="query",type="fact",source="说明",summary="摘要",detail="详述",evidence="凭据"),
              dict(id="impl",type="implementation",source="a.rs",summary="实现",detail="存储事实"),
              dict(id="gone",type="observation",source="旧文档",status="expired",summary="禁止引用")]
        (self.root/".gex/knowledge.json").write_text(json.dumps(dict(entries=rows)))
        return catalog.snapshot(self.root,"project/test",implementation=["impl"],frame_trial=trial)

    def compare(self,ctx,turns=()):
        actual=run(self.root,TOOL,request=dict(context=ctx,turns=turns))
        scope=disclosure.Scope(ctx)
        self.assertEqual(len(actual),len(turns)+1)
        for i,row in enumerate(actual):
            if i:
                action=deepcopy(turns[i-1])
                answer=action.get("finish")
                error=None
                try:
                    if answer is None:
                        scope.expand(action)
                    else:
                        scope.finish(answer)
                except flow.Blocked as exc:
                    error=str(exc)
                self.assertEqual(row["error"],error)
                self.assertEqual(row["answer"],answer)
            self.assertEqual(row["max"],scope.max_turns)
            self.assertEqual(row["payload"],scope.render())
            expected=scope.usage
            for stats in [expected,row["usage"]]:
                for item in stats.get("reads",[]):
                    self.assertIsNotNone(datetime.fromisoformat(item.pop("read_at")).tzinfo)
            self.assertEqual(row["usage"],expected)
        return actual

    def test_legacy_batch_aliases_and_blind_plan(self):
        ctx=self.context(2,"R1","v1")
        ctx.update(references={f"资料/{i}#1":str(i) for i in range(16)},
                   feedback="仅供起草",preferences=["个人偏好"],candidate={"files":{"draft":"不应显示"}},
                   clarifications=[{"question":"候选稿","answer":"独立答复"}])
        ctx["references"].update({"ui":"不应显示","说明#whole":"不应显示"})
        first=disclosure.Scope(ctx).render()
        keys=[v[0] for v in first["directory"]]
        history=self.compare(ctx,[dict(verdict="READ",ids=keys[:9]),
                                  dict(verdict="READ",ids=keys[:8]),dict(verdict="READ",ids=keys[8:])])
        self.assertNotIn("不应显示",str(history))
        self.assertNotIn("候选稿",str(history[0]["payload"]["clarifications"]))
        self.assertNotIn("preferences",first)

    def test_atomic_grants_by_question_and_level(self):
        ctx=self.context()
        ctx.update(library=self.library(),preferences=["常用"],references={"index":"索引"})
        scope=disclosure.Scope(ctx)
        def pick(prefix):
            return next(x for x in scope.render()["directory"] if x["title"].startswith(prefix))
        item=pick("当前实现事实")
        fact=pick("摘要")
        self.assertNotIn("禁止引用",str(scope.render()))
        first=dict(verdict="READ",ids=[item["id"],fact["id"]])
        ok=dict(first,purpose="怎样保证唯一")
        scope.expand(ok)
        detail=pick("摘要 · 规则")
        second=dict(verdict="READ",items=[dict(id=detail["id"],version=detail["version"])])
        scope.expand(second)
        third=dict(verdict="READ",ids=[pick("摘要 · 原始依据")["id"]])
        history=self.compare(ctx,[first,dict(verdict="READ",ids=[fact["id"],"unknown"]),
                                  dict(verdict="READ",items=[dict(id=fact["id"],version="wrong")]),
                                  ok,ok,second,third,dict(verdict="READ",ids=[pick("index")["id"]])])
        self.assertEqual(history[0]["payload"],history[3]["payload"])
        self.assertEqual(history[1]["error"],"IMPLEMENTATION_QUESTION_REQUIRED")
        self.assertEqual(history[-1]["error"],"DISCLOSURE_BUDGET")
        self.assertEqual(history[-1]["usage"]["expanded"],4)

    def test_frame_and_roles(self):
        ctx=self.context(2,"R1")
        ctx.update(library=self.library(True),preferences=["仅本人"],references={"资料#1":"旧记录"},
                   prior=[{"files":{"scope.md":"上次设计"}}],
                   amendment={"kind":"path","reason":"修订","draft":"原稿"})
        frame=dict(verdict="FRAME",frame="先看谁预约")
        history=self.compare(ctx,[frame,frame])
        self.assertNotIn("旧设计",str(history[0]))
        self.assertIn("旧设计",str(history[1]))
        self.assertEqual(history[2]["error"],"FRAME_CLOSED")
        for term in ("仅本人","仅起草端","原稿","上次设计"):
            self.assertNotIn(term,str(history))
        ctx["revision"]=True
        self.assertIn("旧设计",str(self.compare(ctx)[0]["payload"]["knowledge"]))

    def test_stale_input_and_oversize(self):
        ctx=self.context()
        ctx["library"]=self.library()
        ctx["library"]["pack"]["version"]="stale"
        run(self.root,TOOL,request=dict(context=ctx,turns=[]),error="STALE_BINDING")
        ctx=self.context()
        ctx["methods"][0]+="!"
        run(self.root,TOOL,request=dict(context=ctx,turns=[]),error="STALE_BINDING")
        ctx=self.context()
        ctx["references"]["large"]="a"*(2*1024*1024)
        key=disclosure.Scope(ctx).render()["directory"][0]["id"]
        history=self.compare(ctx,[dict(verdict="READ",ids=[key])])
        self.assertEqual(history[-1]["error"],"DISCLOSURE_BUDGET")
        self.assertEqual(history[-1]["usage"],history[0]["usage"])

    def test_every_phase_and_delivery_restatement(self):
        # Capture actual host contexts from the synthetic, fully offline workflow.
        fixture=booking.Booking()
        fixture.setUp()
        self.addCleanup(fixture.doCleanups)
        contexts=[]
        original=disclosure.Scope
        def record(ctx):
            contexts.append(deepcopy(ctx))
            return original(ctx)
        with patch.object(disclosure,"Scope",record):
            fixture.test_approval()
        self.assertEqual(len(contexts),12)
        for ctx in contexts:
            with self.subTest(gate=ctx["gate"],phase=ctx["phase"]):
                self.compare(ctx)
        ctx=contexts[-1]
        turns=[dict(finish=dict(verdict="PASS")),
               dict(verdict="RESTATE",behavior="避免冲突",open_questions=["失败如何处理"]),
               dict(finish=dict(verdict="PASS")),
               dict(finish=dict(verdict="PASS",question_checks={"Q1":dict(status="resolved",reason="无此依据")})),
               dict(finish=dict(verdict="PASS",question_checks={"Q1":dict(status="resolved",reason=booking.RULE)}))]
        actual=self.compare(ctx,turns)
        self.assertEqual(set(actual[0]["payload"]),{"files","gate","phase","contract"})
        self.assertEqual(actual[-2]["error"],"RESTATE_QUOTE_MISMATCH")
        self.assertEqual(actual[-1]["answer"],{"verdict":"PASS"})
