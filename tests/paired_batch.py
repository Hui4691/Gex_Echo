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
