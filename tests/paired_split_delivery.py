"""Synthetic Multica cards remain on the same board through both deliveries."""
import json
import sqlite3
import sys
from contextlib import closing
from pathlib import Path

from paired_cli import booking, inspect_request
from paired_split import native_intake

CLIENT = r"""
import json, os, sys
from pathlib import Path
from uuid import uuid4
db = Path.home() / "remote.json"
s = json.loads(db.read_text())
native = "MULTICA_TOKEN" in os.environ
a = sys.argv[1:] if native else sys.argv[7:]
cards = s["children"]
def val(k): return a[a.index("--" + k)+1]
def done(result):
    db.write_text(json.dumps(s))
    print(json.dumps(result))
    sys.exit(0)
if a[:2] == ["issue", "list"]:
    done(dict(issues=list(cards.values()),has_more=False))
if a[:2] == ["attachment","download"]:
    path = Path(val("output-dir"))/"payload"
    assert path.parent.resolve().is_relative_to(Path.home())
    data = bytes.fromhex(s["uploads"][a[2]])
    if s.pop("damage", False):
        data = bytes([data[0]^1])+data[1:]
    path.write_bytes(data)
    done({})
if a[0]=="issue":
    key = a[3] if a[1]=="comment" else a[2]
    row = cards[key]
    if a[1]=="get":
        done(row)
    if a[1]=="runs":
        done([])
    if a[1]=="update":
        assert "--no-start" in a
        row.update(title=val("title"))
        if "--status" in a:
            row.update(status=val("status"))
        done(row)
    if a[1:3]==["comment","list"]:
        done([c for c in s["comments"] if c["issue_id"]==key])
    if a[1:3]==["comment","add"]:
        token=val("idempotency-key")
        if token in s["sent"]:
            done(dict(id=s["sent"][token]))
        cid=s["sent"][token]=str(uuid4())
        actor=row["assignee_id"] if native else s["login"]
        at=f"2025-01-01T00:{len(s['sent']):02}:00+00:00"
        files=[]
        for i,v in enumerate(a):
            if v!="--attachment":
                continue
            path=Path(a[i+1])
            data=path.read_bytes()
            uid=str(uuid4())
            s["uploads"][uid]=data.hex()
            files.append(dict(id=uid,filename=path.name,issue_id=key,comment_id=cid,
                workspace_id=row["workspace_id"],uploader_id=actor,size_bytes=len(data)))
        s["comments"].append(dict(id=cid,issue_id=key,author_id=actor,
            author_type="agent" if native else "member",type="comment",revision=1,
            created_at=at,updated_at=at,content=sys.stdin.read(),attachments=files,parent_id=None))
        done(dict(id=cid))
    raise AssertionError(a)
single=str(Path.home()/".local/bin/single")
os.execv(single,[single,*sys.argv[1:]])
"""


def verify_deliveries(w, servers, stack, native):
    _, worker, reviewer = booking(1)
    assert [len(s.calls) for s in servers.values()] == [1, 2]
    servers["worker"].answers[1:] = worker * 2
    servers["reviewer"].answers[2:] = reviewer * 2
    for path in [w.fx.bin/"multica", w.home/".local/bin/multica"]:
        path.write_text("#!"+sys.executable+"\n"+CLIENT)
    w.state["uploads"] = {}
    w.save()
    archives = []
    original = w.issue
    ids = list(w.state["children"])
    assert len(ids)==2
    for pos, issue in enumerate(ids):
        w.issue = issue
        current, other = ("ALPHA", "BETA")[::1 if pos==0 else -1]
        starts = {k:len(s.calls) for k,s in servers.items()}

        def inspect(role, index, request):
            i = index - starts[role]
            payload = inspect_request(role, i, request)
            assert other not in repr(payload) and "GOAL_SENTINEL" not in repr(payload)
            if i == 0:
                assert current in repr(payload)

        for server in servers.values():
            server.inspect = inspect
        if native:
            proc = native_intake(w, stack, existing=True)
        for gate in range(1,5):
            for _ in range(12):
                st = w.cli()
                if st["state"]=="HUMAN" and w.state["children"][issue]["status"]=="in_review":
                    break
                assert st["state"] in ("WORK","PLAN","REVIEW","HUMAN"), (st["state"], st.get("detail"))
            assert st["state"]=="HUMAN" and st["review_gates"]==[gate]
            assert st["card"]=="mc_"+issue
            if native and gate==1:
                out,err=proc.communicate(timeout=10)
                assert not err and proc.returncode==0 and json.loads(out.splitlines()[-1])["subtype"]=="success"
                assert w.state["comments"][-1]["author_type"]=="agent"
            before = dict(w.state["sent"])
            w.comment("通过", issue_id=ids[1-pos])
            w.comment("通过", parent_id=next(c["id"] for c in w.state["comments"] if c["issue_id"]==original))
            assert w.cli()==st and w.state["sent"]==before
            w.comment("通过")
            if gate==4:
                w.state["damage"]=True
                w.save()
                w.cli(error="MULTICA_BYTES")
                sent = dict(w.state["sent"])
                assert len(sent)==len(before)+1
                after=w.cli()
                assert w.state["sent"]==sent
            else:
                after=w.cli()
            assert after["rev"]>st["rev"] and after["card"]==st["card"]
        assert after["state"]=="CLOSED" and w.state["children"][issue]["status"]=="done"
        archive = verify_archive(after["folder"],w.state["comments"][-1],issue,w.state["uploads"])
        archives.append(archive)
        assert all(not s.errors for s in servers.values())
        assert [len(s.calls)-starts[k] for k,s in servers.items()]==[4,9]
        print("PASS",current,"4+9, cross-card replies rejected, ZIP byte retry",flush=True)
    assert len(set(archives))==2 and w.state["card"]["status"]=="cancelled"
    assert w.cli()["state"]=="IDLE"
    with closing(sqlite3.connect(w.cfg.with_name("board.sqlite").as_uri()+"?mode=ro",uri=True)) as conn:
        rows=conn.execute("select card,task,settled from board_link order by rowid").fetchall()
        assert [r[0] for r in rows]==["mc_"+i for i in [original,*ids]]
        assert len({r[1] for r in rows})==3 and all(r[2]==1 for r in rows)
    print("PASS both board archives and idle queue",flush=True)


def verify_archive(folder, comment, issue_id, uploads):
    import zipfile
    archive, = Path(folder).glob("*.zip")
    attachment, = comment["attachments"]
    assert comment["issue_id"] == attachment["issue_id"] == issue_id
    assert attachment["comment_id"] == comment["id"]
    assert archive.name == attachment["filename"]
    raw = bytes.fromhex(uploads[attachment["id"]])
    assert len(raw) == attachment["size_bytes"] and raw == archive.read_bytes()
    with zipfile.ZipFile(archive) as zf:
        names = zf.namelist()
        assert names and len(names) == len(set(names)) and zf.testzip() is None
    return archive
