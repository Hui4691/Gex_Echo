"""Optional local outbox helpers. Call from the current run, without a daemon."""

from .flow import tx


def notify(service, publish):
    """Call with one publisher. The consumer must deduplicate task+seq+destination."""
    row = service.db.execute(
        """SELECT e.seq,e.task,e.state,o.destination,o.tries FROM outbox o
       JOIN event e ON e.seq=o.event WHERE delivered IS NULL AND due<=? AND tries<4
       ORDER BY e.seq LIMIT 1""",
        (service.now(),),
    ).fetchone()
    if not row:
        return False
    msg = {k: row[k] for k in ("seq", "task", "state", "destination")}
    try:
        accepted = publish(msg)
    except (TimeoutError, ConnectionError, OSError):
        accepted = False
    with tx(service.db):
        due = service.now() + (5, 30, 120, 120)[row["tries"]]
        service.db.execute(
            """UPDATE outbox SET tries=tries+1, due=?, delivered=?
             WHERE event=? AND destination=? AND delivered IS NULL AND tries=?""",
            (
                due,
                service.now() if accepted is True else None,
                row["seq"],
                row["destination"],
                row["tries"],
            ),
        )
    return True


def inbox(service, msg):
    """Durable notifications are read through poll_review on the original task."""
    with tx(service.db):
        service.db.execute("""CREATE TABLE IF NOT EXISTS inbox(seq INTEGER NOT NULL REFERENCES event,
                    actor TEXT NOT NULL, PRIMARY KEY(seq,actor))""")
        service.db.execute(
            "INSERT OR IGNORE INTO inbox VALUES(?,?)", (msg["seq"], msg["destination"])
        )
    return True
