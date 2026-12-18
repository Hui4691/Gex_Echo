import sqlite3
import unittest

from paired_outbox import verify

SCHEMA = """
create table event(seq integer primary key,task text,gen int,gate int,state text,created int,detail text);
create table outbox(event int,destination text,tries int,due int,delivered int);
create table attempt(task text,gen int,gate int,head int,state text,seal text,valid int);
"""
EV0 = [
    (1, "A", 1, 2, "HUMAN", 100, "i"),
    (2, "B", 1, 3, "REVIEW", 101, "i"),
    (3, "C", 1, 4, "CLOSED", 102, "i"),
]
OB0 = [
    (1, "local", 0, 100, 100),
    (1, "local", 0, 100, 100),
    (2, "remote", 1, 101, None),
]
AT0 = [
    ("A", 0, 2, 0, "HUMAN", "a0", 1),
    ("A", 1, 2, 1, "HUMAN", "a1", 1),
    ("B", 1, 3, 1, "REVIEW", "b1", 1),
    ("C", 0, 4, 0, "CLOSED", "c0", 1),
    ("C", 1, 4, 1, "CLOSED", "c1", 1),
]
EV1 = EV0 + [(4, "A", 2, 2, "PLAN", 200, "n"), (5, "B", 2, 3, "PLAN", 201, "n")]
OB1 = OB0 + [(4, "local", 0, 200, None), (5, "local", 0, 201, None)]
AT1 = [
    ("A", 0, 2, 0, "HUMAN", "a0", 1),
    ("A", 1, 2, 0, "HUMAN", "a1", 0),
    ("A", 2, 2, 1, "PLAN", "a2", 1),
    ("B", 1, 3, 0, "REVIEW", "b1", 0),
    ("B", 2, 3, 1, "PLAN", "b2", 1),
    ("C", 0, 4, 0, "CLOSED", "c0", 1),
    ("C", 1, 4, 1, "CLOSED", "c1", 1),
]


def mk(ev, ob, at):
    c = sqlite3.connect(":memory:")
    c.executescript(SCHEMA)
    c.executemany("insert into event values(?,?,?,?,?,?,?)", ev)
    c.executemany("insert into outbox values(?,?,?,?,?)", ob)
    c.executemany("insert into attempt values(?,?,?,?,?,?,?)", at)
    return c


class OutboxTests(unittest.TestCase):
    def db(self, *rows):
        conn = mk(*rows)
        self.addCleanup(conn.close)
        return conn

    def test_duplicate_notification(self):
        self.bad(ob=OB1 + [OB1[-1]])

    def bad(self, ev=EV1, ob=OB1, at=AT1):
        with self.assertRaises(ValueError):
            verify(self.db(EV0, OB0, AT0), self.db(ev, ob, at))

    def test_valid(self):
        verify(self.db(EV0, OB0, AT0), self.db(EV1, OB1, AT1))

    def test_old_event_changed(self):
        self.bad(ev=[(1, "A", 1, 2, "HUMAN", 999, "i")] + EV1[1:])

    def test_old_outbox_duplicate_lost(self):
        self.bad(ob=OB1[:1] + OB1[2:])

    def test_orphan_notification(self):
        self.bad(ob=OB1[:-1] + [(99, "local", 0, 200, None)])

    def test_notification_fields(self):
        self.bad(ob=OB1[:-1] + [(5, "local", 1, 201, None)])

    def test_missing_new_head(self):
        self.bad(at=[r for r in AT1 if r != ("A", 2, 2, 1, "PLAN", "a2", 1)])

    def test_extra_new_head(self):
        self.bad(at=AT1 + [("A", 2, 2, 1, "PLAN", "dup", 1)])

    def test_old_head_still_head(self):
        self.bad(
            at=[
                ("A", 1, 2, 1, "HUMAN", "a1", 0)
                if r == ("A", 1, 2, 0, "HUMAN", "a1", 0)
                else r
                for r in AT1
            ]
        )

    def test_old_head_still_valid(self):
        self.bad(
            at=[
                ("A", 1, 2, 0, "HUMAN", "a1", 1)
                if r == ("A", 1, 2, 0, "HUMAN", "a1", 0)
                else r
                for r in AT1
            ]
        )

    def test_closed_gate4_changed(self):
        self.bad(
            at=[
                ("C", 0, 4, 0, "CLOSED", "cX", 1)
                if r == ("C", 0, 4, 0, "CLOSED", "c0", 1)
                else r
                for r in AT1
            ]
        )

    def test_closed_new_event(self):
        self.bad(ev=EV1[:-1] + [(5, "C", 1, 4, "CLOSED", 201, "x")])

    def test_new_head_wrong_gen(self):
        self.bad(
            at=[
                ("A", 3, 2, 1, "PLAN", "a2", 1)
                if r == ("A", 2, 2, 1, "PLAN", "a2", 1)
                else r
                for r in AT1
            ]
        )


if __name__ == "__main__":
    unittest.main()
