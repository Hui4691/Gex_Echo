"""Local, synthetic owner command. No shared board, provider or user files."""
from contextlib import closing
import json
import sqlite3
from pathlib import Path
import zipfile


def verify_separation(db, stop, local, rejected, expected):
    command = ("separate", stop["card"], str(stop["rev"]))

    def rows():
        with closing(sqlite3.connect(db.as_uri() + "?mode=ro", uri=True)) as conn:
            return list(conn.iterdump())

    first = rows()
    if expected != "separate":
        rejected(*command)
        assert first == rows()
        return
    offer = json.loads(local(*command))
    assert offer["items"] == stop["intake_preview"]["items"]
    assert "GOAL_SENTINEL" in offer["original"] and "GOAL_SENTINEL" in str(offer["unassigned"])
    assert offer == json.loads(local(*command))
    binding = offer["binding"]
    rejected("separate", stop["card"], str(stop["rev"]-1), "--confirm", binding)
    rejected(*command, "--confirm", "0"*64)
    rejected("separate", "mc_invalid", str(stop["rev"]), "--confirm", binding)
    assert first == rows()

    with closing(sqlite3.connect(db)) as conn:
        conn.execute("""CREATE TRIGGER fail_second BEFORE INSERT ON board_link
                     WHEN (SELECT count(*) FROM board_link)=2
                     BEGIN SELECT RAISE(ABORT,'synthetic split interruption'); END""")
        conn.commit()
        before = rows()
        rejected(*command, "--confirm", binding)
        assert before == rows()
        conn.execute("DROP TRIGGER fail_second")
        conn.commit()
    assert first == rows()
    result = json.loads(local(*command, "--confirm", binding))
    assert result["original"] == stop["card"] and result["binding"] == binding
    assert [c["title"] for c in result["created"]] == offer["items"]
    cards = [c["card"] for c in result["created"]]
    assert len(set(cards)) == len(cards)
    assert "已终止" in (Path(stop["folder"]) / "进度与决策.md").read_text()
    saved = rows()
    assert result == json.loads(local(*command, "--confirm", binding))
    rejected(*command, "--confirm", "1"*64)
    rejected("reply", stop["card"], str(stop["rev"]), "通过")
    assert saved == rows()
    status = json.loads(local("status"))
    assert status["card"] == cards[0] and status["gate"] == 1 and status["state"] == "WORK"
    with closing(sqlite3.connect(db.as_uri()+"?mode=ro",uri=True)) as conn:
        assert conn.execute("select count(*) from decision").fetchone() == (1,)
        assert conn.execute("select action from challenge").fetchall() == [("CANCEL",)]
        tasks = conn.execute("""select b.card,a.state,b.settled,o.content
           from board_link b join task t on t.id=b.task join attempt a on a.task=t.id and a.head=1
           join object o on o.hash=t.version order by b.rowid""").fetchall()
        assert tasks[0][:3] == (stop["card"],"CANCELLED",1)
        assert len(tasks)==len(cards)+1
        original = json.loads(tasks[0][3])
        for index, (card,state,settled,raw) in enumerate(tasks[1:]):
            assert (card,state,settled)==(cards[index],"WORK",0)
            source = json.loads(raw)
            assert source["entries"] == {"row1":offer["items"][index]}
            assert "GOAL_SENTINEL" not in source["scope"]
            assert source["separated_from"]["index"] == index
            for key in ("library","method_versions","preferences","review_count"):
                assert source[key] == original[key]
    print("PASS atomic separate, rollback, replay, fresh G1", flush=True)
    return result["created"]


def verify_queue(cards, local, servers):
    from paired_cli import booking, inspect_request

    _, worker, reviewer = booking(1)
    # Replace unused F2 simulation responses. Both new tasks start at G1.
    assert [len(s.calls) for s in servers.values()] == [1, 2]
    servers["worker"].answers[1:] = worker * 2
    servers["reviewer"].answers[2:] = reviewer * 2
    archives = []
    for offset, row in enumerate(cards):
        card = row["card"]
        other = ("ALPHA", "BETA")[1-offset]
        current = ("ALPHA", "BETA")[offset]
        starts = {k:len(s.calls) for k,s in servers.items()}

        def inspect(role, index, request):
            i = index - starts[role]
            payload = inspect_request(role, i, request)
            assert other not in repr(payload) and "GOAL_SENTINEL" not in repr(payload)
            if i == 0:
                assert current in repr(payload)

        for server in servers.values():
            server.inspect = inspect
        assert json.loads(local("status"))["card"] == card
        status = json.loads(local("run"))
        for gate in range(1,5):
            assert status["state"] == "HUMAN", (status["state"], status.get("detail"))
            assert status["card"] == card and status["review_gates"] == [gate]
            status = json.loads(local("reply", card, str(status["rev"]), "通过"))
        assert status["state"] == "CLOSED"
        archive, = Path(status["folder"]).glob("*.zip")
        with zipfile.ZipFile(archive) as bundle:
            assert bundle.namelist() and bundle.testzip() is None
        archives.append(archive)
        assert all(not s.errors for s in servers.values())
        assert [len(s.calls)-starts[k] for k,s in servers.items()] == [4,9]
    assert len(set(archives)) == 2
    print("PASS separate queue, isolated requests, two closed archives", flush=True)
