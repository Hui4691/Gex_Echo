"""Adapt only the generated responses in a disposable v0.0.2 simulator."""
import sys
from pathlib import Path

p = Path(sys.argv[1]) / "tests/test_rust_engine.py"
s = p.read_text()
marker = 'text=(folder/key).read_text()'
assert s.count(marker) == 1
s = s.replace(marker, marker + r'''
if request.get("contract") and "files" not in request and text.startswith("{"):
    r=json.loads(text)
    if r.get("verdict")=="PASS":
        # The old simulator has no project evidence. Use explicitly conditional
        # premises in its booking fixture, including the human-visible prose.
        def conditions(body):
            return body.replace("现在各窗口分别登记，","若各窗口分别登记，").replace("已有共享日历，","若已有共享日历，")
        if key=="1W" and "qualifications" in request["contract"]:
            body=r["candidate"]["files"]["scope.md"]
            r["candidate"]["files"]["scope.md"]=conditions(body)
            r["qualifications"]=[dict(claim=conditions(v),kind="conditional") for v in body.splitlines() if v.startswith(("现在各窗口分别登记，","已有共享日历，"))]
        if key.endswith("R1") and request.get("prior_rules") and "covers" in request["contract"]:
            r["plan"][0]["covers"]=["G%d/%s"%(n,rule["id"]) for n,rules in enumerate(request["prior_rules"],1) for rule in rules]
        if key.endswith("R2") and "additional_checks" in request["contract"]:
            if key=="4R2":
                r["handoff_checks"]={row["id"]:dict(quote=request["restatement"]["behavior"],status="match",reason="已核对规则") for row in request["candidate"]["rules"]}
            if key=="1R2":
                r["analysis"]={k:conditions(v) for k,v in r["analysis"].items()}
                for obs in r["observations"]:
                    if "decision_quote" in obs:
                        obs["decision_quote"]=conditions(obs["decision_quote"])
            r["additional_checks"]=[dict(v,id="A%d"%n,base=r["observations"][0]["id"],step="取消假设",expected="仍可串行处理",actual="首单保留",impact="需人工核对",verify="查预约台账") for n,v in enumerate(request.get("qualifications",[]),1)]
        text=json.dumps(r)
''')
p.write_text(s)
