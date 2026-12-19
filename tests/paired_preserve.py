"""Prove immutable delivery and separate authorization for changed edges."""
from pathlib import Path

from paired_cli import inspect_request
from paired_linked import prepare
from shadow_fixture import shadow_answers


def preserve(family, cli, servers, extra_rules):
    rows = [dict(id=name, rules=[f"B{i}"], requires=["from"] if name == "to" else [],
                 track="standard", independent=True, result="改期提示"+name,
                 owner="访客", success="可按提示改选时段")
            for i,name in enumerate(("from","to","partial"),1)]

    def split(request):
        offer = family("offer", data=rows)
        return family("split",offer["binding"]["parent"]["candidate"],offer["id"],request,data=rows)

    initial = split("initial")
    worker, reviewer, start = prepare(servers)
    inspect = reviewer.inspect
    work, checks = list(worker.answers), list(reviewer.answers)
    del worker.answers[1:]
    del reviewer.answers[start:]

    def feed(w, r, wi, ri):
        offset = len(worker.calls), len(reviewer.calls)
        def validate(role, index, request):
            i = index - offset[role == "reviewer"]
            if wi == 0:
                inspect_request(role,i,request)
            else:
                inspect(role,(wi if role=="worker" else ri)+i,request)
        worker.inspect = reviewer.inspect = validate
        worker.answers.extend(w)
        reviewer.answers.extend(r)

    def sign(key, gate, tag):
        st = family("run",key)
        assert st["state"]=="HUMAN" and st["gate"]==gate, str(st)[:380]
        return family("reply",key,st["view"],f"{key}-{gate}-{tag}","通过")

    def local(key,tag):
        _, w, r = shadow_answers(False)
        feed(w[:1],r[:2],0,0)
        sign(key,1,tag)

    def design(key,tag):
        i=int(key=="to")
        pos=start+2*i
        feed(work[1+i:2+i],checks[pos:pos+2],1+i,pos)
        sign(key,2,tag)

    def finish(key,tag):
        i=int(key=="to")
        pos=start+7+5*i
        feed(work[3+2*i:5+2*i],checks[pos:pos+5],3+2*i,pos)
        sign(key,3,tag)
        return Path(sign(key,4,tag)["archive"])

    def mechanism():
        feed([],checks[start+4:start+7],1,start+4)
        family("mechanism","from","to",error="UNRESOLVED_RISK")
        return family("mechanism","from","to")

    def handoff():
        feed([],checks[start+17:start+19],1,start+17)
        family("handoff","from","to",data=quotes,error="OPEN_GOAL")
        return family("handoff","from","to",data=quotes)

    for kid in ("from","to"):
        local(kid,1)
        design(kid,1)
    ready=mechanism()
    archives=[finish(k,1) for k in ("from","to")]
    originals=[p.read_bytes() for p in archives]
    quotes={k:work[1]["candidate"]["rules"][0]["behavior"] for k in ("from","to")}
    old=handoff()
    before=family("list")["members"]
    _, w, r=shadow_answers(False)
    extra_rules(w[0],r[1])

    def change(i):
        key=f"B{i}"
        impact=family("impact",key)
        family("revise",key,impact["binding"],"rev-"+key,"扩充冲突后说明的验收条件")
        w[0]["candidate"]["rules"][i-1]["test"]+="再次查看仍可见。"
        feed(w[:1],r[:2],0,0)
        assert cli("run")["state"]=="HUMAN"
        return split("new-"+key)

    assert change(3)["selection"]!=initial["selection"]
    after=family("list")["members"]
    assert all(after[k]==before[k] for k in ("from","to"))
    assert after["partial"]["task"]!=before["partial"]["task"]
    count=len(reviewer.calls)
    assert ready==family("mechanism","from","to")
    assert old==family("handoff","from","to",data=quotes)
    assert len(reviewer.calls)==count
    print("PASS unrelated change retains approved G2, G4 and immutable joint receipts",flush=True)
    change(2)
    assert before["from"]==family("list")["members"]["from"]
    family("mechanism","from","to",error="MECHANISM_REQUIRED")
    local("to",2)
    design("to",2)
    assert ready!=mechanism()
    updated=finish("to",2)
    assert updated!=archives[1]
    assert old["receipt"]!=handoff()["receipt"]
    assert [p.read_bytes() for p in archives]==originals
    assert not worker.errors and not reviewer.errors
    print("PASS adjacent change requires fresh mechanism and delivery, old archives byte identical",flush=True)


def projected_decision(family, project, servers, check_branches):
    import sqlite3
    from contextlib import closing
    worker, reviewer = servers["worker"], servers["reviewer"]
    del worker.answers[1:]
    del reviewer.answers[2:]
    worker.inspect = reviewer.inspect = lambda role,i,req: inspect_request(role,0 if role=="worker" else i%2,req)
    _, initial = check_branches(family)
    db = project / ".gex/board.sqlite"
    for kid in ("a","c"):
        _, w, r = shadow_answers(False)
        if kid == "a":
            w[0]["changes"] = {"D1":"冲突保留首单"}
            w[0]["business_keys"] = {"D1":{"object":"访客预约","meaning":"冲突处理"}}
            r[1]["decision_checks"] = {"D1":"已核验保留范围。"}
        worker.answers.append(w[0])
        reviewer.answers.extend(r[:2])
        st = family("run",kid)
        assert st["state"] == "HUMAN", str(st)[:300]
        family("reply",kid,st["view"],"ok-"+kid,"通过，复用 D1" if kid=="a" else "通过")
    with closing(sqlite3.connect(db.as_uri()+"?mode=ro",uri=True)) as conn:
        source = initial["members"]["a"]["task"]
        consumer = initial["members"]["c"]["task"]
        assert conn.execute("select task,version from published_memory").fetchall()==[(source,1)]
        assert conn.execute("select task,version from projection").fetchall()==[(consumer,1)]
        impact = family("impact","B1")
        assert set(impact["affected"]) == {"a","b","c"} and impact["outside"]=={}
        assert impact["published_versions"] == [{"task":source,"gate":1,"version":1}]
        c = impact["affected"]["c"]
        assert c["basis"]=="projected_memory" and c["projected_versions"]==[1] and c["earliest"]==1
        args = ("revise","B1",impact["binding"],"redo","核实冲突规则")
        receipt = family(*args)
        assert receipt["state"]=="REVIEW_REQUESTED" and family(*args)==receipt
        assert receipt["retired"]==impact["published_versions"]
        assert conn.execute("select * from published_memory").fetchall()==[]
        assert conn.execute("select version from memory").fetchall()==[(1,)]
        notices = conn.execute("""select e.task,count(*) from event e join outbox o on e.seq=o.event
                           where e.detail='PARENT_RULE_REVIEW' and o.destination='local' group by e.task""")
        assert dict(notices)=={row["task"]:1 for row in initial["members"].values()}
        for row in initial["members"].values():
            assert not conn.execute("select 1 from job where task=? and status='OPEN'",(row["task"],)).fetchall()
    assert len(worker.calls)==3 and len(reviewer.calls)==6 and not worker.errors and not reviewer.errors
    print("PASS publication retired, projection distinguished from use, old rows preserved, one notice per child",flush=True)
