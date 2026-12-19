"""Concurrent scheduling fixture, only in deployment()'s disposable local DB.

Local intake normally serializes parents. Park and restore just their card
links to reproduce overlapping work. Do not synthesize signatures, attempts,
memory, projections or conclusions. Every transition uses the public CLI.
"""
import sqlite3
from contextlib import closing

from paired_cli import inspect_request
from shadow_fixture import shadow_answers


def journey(cli, source, project, servers, check_branches, extra_rules):
    worker, reviewer = servers["worker"], servers["reviewer"]
    del worker.answers[1:]
    del reviewer.answers[2:]
    worker.inspect = reviewer.inspect = lambda role,i,req: inspect_request(role,0 if role=="worker" else i%2,req)
    def family(*args, **kw):
        return cli("family",source,*args,**kw)
    rows, before = check_branches(family)
    db = project / ".gex/board.sqlite"
    def park(card):
        with closing(sqlite3.connect(db)) as conn, conn:
            row = conn.execute("SELECT * FROM board_link WHERE card=?", (card,)).fetchone()
            assert row and conn.execute("DELETE FROM board_link WHERE card=?", (card,)).rowcount == 1
            return row
    def restore(*links):
        with closing(sqlite3.connect(db)) as conn, conn:
            for row in links:
                conn.execute("INSERT INTO board_link VALUES("+",".join("?" for _ in row)+")",row)
    def feed(parent=False, publish=None):
        need, w, r = shadow_answers(False)
        if parent:
            extra_rules(w[0],r[1])
        if publish:
            key, value = publish
            w[0]["changes"] = {key:value}
            w[0]["business_keys"] = {key:{"object":"访客预约","meaning":value}}
            r[1]["decision_checks"] = {key:"已核验保留范围。"}
        worker.answers.append(w[0])
        reviewer.answers.extend(r[:2])
        return need
    def split(tag):
        cli("new",feed(parent=True))
        card = cli("run")["card"]
        offer = cli("family",card,"offer",data=rows)
        cli("family",card,"split",offer["binding"]["parent"]["candidate"],offer["id"],tag,data=rows)
        return card
    def sign(card, key, tag, publish=None):
        feed(publish=publish)
        st = cli("family",card,"run",key)
        assert (st["state"],st["gate"]) == ("HUMAN",1), str(st)[:200]
        message = "通过，复用 "+publish[0] if publish else "通过"
        cli("family",card,"reply",key,st["view"],tag,message)

    original = park(source)
    partial = split("first-consumer")
    sign(partial,"c","untouched")
    reader = park(partial)
    restore(original)
    sign(source,"a","publish-1",("D1","冲突保留首单"))
    original = park(source)
    restore(reader)
    sign(partial,"a","publish-2",("D2","显示改期入口"))
    untouched = cli("family",partial,"list")["members"]["c"]
    reader = park(partial)
    whole = split("second-consumer")
    last = park(whole)
    restore(original,reader,last)

    preview = family("impact","B1")
    assert preview["review_order"] == [partial,whole]
    first = preview["related_groups"][partial]
    second = preview["related_groups"][whole]
    assert first["parent"]["projected_versions"] is None and first["outside"].keys()=={"c"}
    assert first["affected"]["a"]["projected_versions"] == [1]
    assert first["affected"]["b"]["via"] == ["a"]
    assert second["parent"]["projected_versions"] == [1,2] and not second["outside"], (second["parent"]["projected_versions"],preview["published_versions"])
    assert len(preview["published_versions"]) == 2
    grants = preview["confirmations"]
    def commit(data, **kw):
        return family("revise","B1",preview["binding"],"multi-1","修改冲突提示","--upstream",source,data=data,**kw)
    for bad in ({partial:grants[partial]}, {whole:grants[whole]},
                {partial:grants[whole],whole:grants[partial]}):
        commit(bad,error="RELATED_REVIEW_REQUIRED")
    with closing(sqlite3.connect(db)) as conn:
        def old_state():
            return tuple(conn.execute("SELECT id,paused,version FROM task ORDER BY id")),conn.execute("SELECT count(*) FROM outbox").fetchone()
        def prior_approval():
            return conn.execute("""SELECT gen,packet,seal FROM attempt WHERE valid=1
                      AND gate=1 AND state='APPROVED' AND task=?""",(untouched["task"],)).fetchall()
        prior = prior_approval()
        assert len(prior) == 1 and all(prior[0])
        pristine = old_state()
        conn.execute("""CREATE TRIGGER fail_source BEFORE UPDATE OF version ON task
                         WHEN OLD.id=(SELECT task FROM board_link ORDER BY rowid LIMIT 1)
                         BEGIN SELECT RAISE(ABORT,'synthetic fault'); END""")
        commit(grants,error="INVALID_SNAPSHOT")
        conn.execute("DROP TRIGGER fail_source")
        assert pristine == old_state() and family("impact","B1")==preview
        receipt = commit(grants)
        assert receipt == commit(grants) and receipt["review_order"] == [partial,whole]
        assert cli("status")["card"] == source
        assert conn.execute("SELECT count(*) FROM published_memory").fetchone()==(0,)
        assert conn.execute("""SELECT card,t.paused FROM board_link JOIN task t ON task=t.id
                             ORDER BY board_link.rowid""").fetchall()==[
            (source,None),(partial,"WAIT_RELATED"),(whole,"WAIT_RELATED")]
        assert conn.execute("""SELECT version,packet,gate FROM task t JOIN attempt a ON t.id=a.task
                              WHERE t.id=? AND a.head=1""",(untouched["task"],)).fetchone()==(
            untouched["version"],untouched["packet"],untouched["gate"])
        assert conn.execute("SELECT max(seq) FROM event WHERE task=?",(untouched["task"],)).fetchone()==(untouched["rev"],)
        assert prior_approval()==prior
        assert before["parent"]["task"] == receipt["root"]
    assert not worker.errors and not reviewer.errors
    assert (len(worker.calls),len(reviewer.calls)) == (6,12)
    print("PASS selective cross-group impact, unrelated signature retained, two consumers queued and fault rolled back",flush=True)
