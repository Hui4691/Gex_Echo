"""Inject a committed change from a second connection in a disposable G1 lab."""

import sqlite3
from contextlib import closing
from pathlib import Path


def withdraw(root: Path, mode: str) -> None:
    if mode not in ("revoked", "invalidated"):
        raise ValueError("unsupported fault")
    if root.is_symlink():
        raise ValueError("unexpected test root")
    root = root.resolve(strict=True)
    db, = root.glob("*/trial.sqlite")
    if db.is_symlink() or db.parent.is_symlink() or not db.is_file():
        raise ValueError("expected a regular lab file")
    db = db.resolve(strict=True)
    if not db.is_relative_to(root) or db.stat().st_nlink != 1:
        raise ValueError("invalid database path")
    with closing(sqlite3.connect(db.as_uri() + "?mode=rw", uri=True)) as con, con:
        con.execute("BEGIN IMMEDIATE")
        if con.execute("SELECT scope FROM deployment").fetchall() != [("offline/g1",)]:
            raise ValueError("not an offline G1 fixture")
        (task,), = con.execute("SELECT id FROM task")
        binding, = con.execute("SELECT task FROM binding WHERE actor='local'")
        pending, = con.execute(
            "SELECT task FROM invocation WHERE phase='R1' AND feedback IS NULL"
        )
        if binding != (task,) or pending != binding:
            raise ValueError("expected one local task with one pending plan")
        if mode == "revoked":
            cur = con.execute("DELETE FROM binding WHERE actor='local' AND task=?", (task,))
        else:
            cur = con.execute(
                "UPDATE invocation SET feedback='VOID' WHERE task=? AND phase='R1' AND feedback IS NULL",
                (task,),
            )
        if cur.rowcount != 1:
            raise ValueError("expected exactly one mutated row")
