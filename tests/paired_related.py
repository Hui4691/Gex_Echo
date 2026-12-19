"""One signed split used a published decision from another signed split."""
from paired_cli import inspect_request
from shadow_fixture import shadow_answers


def related(cli, source, rows, worker, reviewer, path, original, project):
    import sqlite3
    from contextlib import closing
    def queued():
        db = project / ".gex/board.sqlite"
        with closing(sqlite3.connect(db.as_uri()+"?mode=ro",uri=True)) as conn:
            return conn.execute("""SELECT t.paused,a.state,j.fence FROM board_link b
                JOIN task t ON t.id=b.task JOIN attempt a ON a.task=t.id AND a.head=1
                JOIN job j ON j.task=t.id AND j.gen=a.gen AND j.status='OPEN'
                WHERE b.card=?""",(target,)).fetchone()

    start = len(reviewer.calls)
    worker.inspect = reviewer.inspect = lambda role,i,req: inspect_request(role,0 if role=="worker" else (i-start)%2,req)
    def run(change=None):
        need, w, r = shadow_answers(False)
        if change:
            w[0]["candidate"]["rules"][0]["test"] = change
        worker.answers.append(w[0])
        reviewer.answers.extend(r[:2])
        st = cli("run")
        assert st["gate"] == 1 and st["state"] == "HUMAN", str(st)[:300]
        return st["card"]

    def split(card, proposals, request):
        offer = cli("family",card,"offer",data=proposals)
        return cli("family",card,"split",offer["binding"]["parent"]["candidate"],offer["id"],request,data=proposals)

    cli("new",shadow_answers(False)[0])
    target = run()
    old = split(target, rows, "related-1")
    cli("family",source,"impact","B1",error="WRONG_CARD")
    preview = cli("family",source,"upstream","B1",target)
    assert preview == cli("family",source,"upstream","B1",target)
    group = preview["related_groups"][target]
    assert group["selection"] == old["selection"]
    assert group["parent"]["projected_versions"] == [1]
    assert all(item["basis"]=="parent_projection" for item in group["affected"].values())
    assert len(group["affected"]) == 3 and not preview["other_tasks"]
    approvals = preview["confirmations"]
    args = ("family",source,"revise","B1",preview["binding"],"cascade","更正来源的冲突提示","--upstream",target)
    for bad in ({}, {target:"wrong"}, dict(approvals, unknown="other")):
        cli(*args,data=bad,error="RELATED_REVIEW_REQUIRED")
    cli(*args[:-1],source,data=approvals,error="WRONG_CARD")
    assert preview == cli("family",source,"upstream","B1",target)
    ack = cli(*args,data=approvals)
    assert ack["related"][target]["root"] == group["parent"]["task"]
    assert queued() == ("WAIT_RELATED","WORK",0), ("dependent unexpectedly dispatchable",queued())
    assert ack == cli(*args,data=approvals)
    cli(*args,data={},error="CONFLICT")
    assert path.read_bytes() == original
    print("PASS missing, changed and extra related signatures rejected, owner replayed once",flush=True)
    change = "冲突时可重选且不重复生效。"
    assert run(change) == source
    updated = [dict(row,acceptance=change) for row in rows]
    new = split(source,updated,"cascade-source")
    assert new["selection"] != preview["selection"]
    assert queued() == ("WAIT_RELATED","WORK",0)
    assert path.read_bytes() == original
    print("PASS coordinated source G1 separately signed, original package unchanged",flush=True)
    # Complete the priority group, including both linked reviews. Only then
    # may the next card present its own G1 candidate to the owner.
    review_start = len(reviewer.calls)
    worker_start = len(worker.calls)
    original_inspect = worker.inspect
    from paired_linked import prepare
    scope = worker.answers[worker_start-1]["candidate"]["rules"][0]
    assert scope["test"] == change
    prepare({"worker":worker, "reviewer":reviewer}, approved=scope)
    check = reviewer.inspect
    worker.inspect = lambda role,i,req: check(role,i-worker_start+1,req)
    def family(*args, **kwargs):
        return cli("family",source,*args,**kwargs)
    def sign(key,gate):
        st = family("run",key)
        assert (st["state"],st["gate"]) == ("HUMAN",gate), str(st)[:350]
        family("reply",key,st["view"],f"again-{key}-{gate}","通过")
    for key in ("from","to"):
        sign(key,2)
    family("mechanism","from","to",error="UNRESOLVED_RISK")
    family("mechanism","from","to")
    for key in ("from","to"):
        sign(key,3)
        sign(key,4)
    quotes = {k:rows[0]["scope"] for k in ("from","to")}
    family("handoff","from","to",data=quotes,error="OPEN_GOAL")
    edge = family("handoff","from","to",data=quotes)
    for gate in range(1,5):
        sign("partial",gate)
    refs = [edge["receipt"]]
    assert family("review",data=refs)["stopped"] == "OPEN_GOAL"
    view = family("review",data=refs)
    assert queued() == ("WAIT_RELATED","WORK",0)
    family("confirm",view["receipt"],"finish-again")
    assert queued() == (None,"WORK",0)
    print("PASS dependent held through G1 and G4 until source approval",flush=True)
    assert len(reviewer.calls) == review_start+31
    worker.inspect = reviewer.inspect = original_inspect
    start = len(reviewer.calls)
    assert run() == target
    cli("family",target,"offer",data=rows[:2],error="SCOPE_CHANGED")
    revised = split(target,rows,"cascade-target")
    assert old["selection"] != revised["selection"]
    assert all(old["children"][k]["task"] != revised["children"][k]["task"] for k in old["children"])
    assert path.read_bytes() == original and not reviewer.errors and not worker.errors
    print("PASS source reclosed, dependent independently reviewed and signed without altering archive",flush=True)
