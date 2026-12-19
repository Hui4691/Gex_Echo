"""Single short-file read in each independent phase using the paired fixture."""
import json
import sqlite3
from contextlib import closing
from paired_fixture import ToolCall


def short_read(server):
    check = server.inspect
    def inspect(role,index,request):
        group,slot = divmod(index,3)
        old = group*4 + (0,2,3)[slot]
        check(role,old,request)
        if slot == 0:
            call = server.answers[old]
            assert call.name.endswith("search_code")
            server.answers[index] = ToolCall(call.name.replace("search_code","read_source"),
                {"items":[{"code":"booking"}],"purpose":"查证预约代码"},call.namespace)
        else:
            server.answers[index] = server.answers[old]
    server.inspect = inspect


def check_short(project,usage):
    assert usage["totals"]["snapshot_reads"] == 3
    path = project/".gex/board.sqlite"
    with closing(sqlite3.connect(path.as_uri()+"?mode=ro",uri=True)) as db:
        body=json.loads(db.execute("SELECT body FROM attempt WHERE head=1").fetchone()[0])
        proof=body["R2"]["check_evidence"]["independent"]["A1"]
        refs=set()
        originals=set()
        for phase in ("W","R1","R2"):
            trace=json.loads(db.execute("SELECT content FROM object WHERE hash=?",
                             (body[phase]["evidence"],)).fetchone()[0])
            assert [t["tool"] for t in trace["tools"]]==["read_source","submit_gate"]
            row,=trace["disclosures"]
            assert row["phase"] == phase and trace["evidence_refs"]==[row["ref"]]
            original,=row["sources"]
            assert original["id"]=="C1" and original["start"]==original["end"]==1
            assert "excerpt" not in original
            refs.add(row["ref"])
            originals.add(original["hash"])
            assert (proof["receipt"]==row["ref"]) == (phase=="R2")
        assert len(refs)==3 and len(originals)==1
    print("PASS short original, three independent receipts, R2 bound",flush=True)
