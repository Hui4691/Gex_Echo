"""Independent read-only checks on the three synthetic SQLite images."""

import sqlite3
from contextlib import closing

from paired_outbox import verify


def audit(root):
    def image(label):
        path = root / (label + ".sqlite")
        return closing(
            sqlite3.connect(path.as_uri() + "?mode=ro&immutable=1", uri=True)
        )

    with image("old") as old, image("new") as new, image("reviewed") as reviewed:
        verify(old, new)
        verify_seals(old, new, reviewed)
        verify_faults(old, new, reviewed)
        old_rev, task = old.execute(
            "SELECT notified,task FROM board_link WHERE card='mc_sample' AND rendered=notified"
        ).fetchone()
        assert new.execute("SELECT rendered,notified,settled FROM board_link").fetchall() == [
            (None, None, 0)
        ]
        final_rev, = reviewed.execute(
            "SELECT max(seq) FROM event WHERE task=?", (task,)
        ).fetchone()
        assert final_rev > old_rev
        assert reviewed.execute("SELECT rendered,notified,settled FROM board_link").fetchall() == [
            (final_rev, final_rev, 0)
        ]
        notices = "SELECT rev,comment,signature FROM mc_notice WHERE card='mc_sample' ORDER BY rev"
        original = [(old_rev, "old-comment", "old-signature")]
        assert old.execute(notices).fetchall() == new.execute(notices).fetchall() == original
        assert reviewed.execute(notices).fetchall() == original + [
            (final_rev, "new-comment", "new-signature")
        ]
        for db in (new, reviewed):
            assert db.execute("PRAGMA integrity_check").fetchall() == [("ok",)]
            assert db.execute("PRAGMA foreign_key_check").fetchall() == []
            assert db.execute("SELECT count(*) FROM reviewer_restart").fetchone() == (
                2,
            )
            assert db.execute(
                "SELECT count(*) FROM event WHERE detail=?", ("独立验收重新制定计划",)
            ).fetchone() == (2,)
        for db in (old, new, reviewed):
            rows = db.execute(
                "SELECT * FROM attempt WHERE task IN "
                "(SELECT task FROM attempt WHERE head=1 AND state='CLOSED') ORDER BY gen"
            ).fetchall()
            if db is old:
                history = rows
                assert len(history) == 4
            else:
                assert rows == history
        assert reviewed.execute(
            "SELECT gate, state FROM attempt WHERE head=1 ORDER BY gate"
        ).fetchall() == [(2, "HUMAN"), (3, "HUMAN"), (4, "CLOSED")]
    print("Two review restarts, two local outbox rows, no archive changes")


def verify_seals(old, new, reviewed):
    """Check the mixed fixture with one historic unanswered G2 challenge."""
    def seals(db):
        return (
            db.execute("SELECT * FROM challenge ORDER BY nonce").fetchall(),
            db.execute("SELECT * FROM decision ORDER BY request").fetchall(),
        )

    original = seals(old)
    if not original[1] or seals(new) != original or seals(reviewed) != original:
        raise ValueError("changed signoff history")
    for db in (old, new, reviewed):
        signed = db.execute(
            "SELECT count(*) FROM decision d JOIN challenge c USING(nonce,packet) "
            "JOIN attempt a USING(task,gen,packet) WHERE a.valid=1 AND c.action='APPROVE'"
        ).fetchone()
        if signed != (len(original[1]),):
            raise ValueError("broken approval binding")
        unsigned = db.execute(
            "SELECT c.nonce, a.gate, a.valid, a.state FROM challenge c "
            "LEFT JOIN decision d USING(nonce) LEFT JOIN attempt a USING(task,gen) "
            "WHERE d.nonce IS NULL"
        ).fetchall()
        if unsigned != [("pending", 2, int(db is old), "HUMAN")]:
            raise ValueError("stale challenge still active")


def verify_faults(old, new, reviewed):
    # Corrupt disposable copies only, never the sealed inputs.
    changes = [
        "UPDATE challenge SET reason='different' WHERE nonce='pending'",
        "DELETE FROM challenge WHERE nonce='pending'",
        "INSERT INTO decision VALUES('forged','pending','pending-packet')",
        "UPDATE attempt SET head=1,valid=1 WHERE (task,gen) IN (SELECT task,gen FROM challenge WHERE nonce='pending')",
        "UPDATE decision SET request='different' WHERE rowid=(SELECT min(rowid) FROM decision)",
    ]
    for change in changes:
        with closing(sqlite3.connect(":memory:")) as copy:
            reviewed.backup(copy)
            if change.startswith("UPDATE attempt"):
                # Respect one_valid_gate while simulating rollback to a stale head.
                assert copy.execute(
                    "UPDATE attempt SET head=0,valid=0 WHERE gate=2 AND head=1 AND valid=1"
                ).rowcount == 1
            assert copy.execute(change).rowcount == 1
            try:
                verify_seals(old, new, copy)
            except ValueError:
                continue
            raise AssertionError(change)
    print("signed rows preserved, unsigned challenge retired, 5 mutations rejected")
