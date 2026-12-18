import sqlite3
from collections import Counter

_GATES = {2: "HUMAN", 3: "REVIEW", 4: "CLOSED"}
_EVENT = "select seq,task,gen,gate,state,created,detail from event"
_OUTBOX = "select event,destination,tries,due,delivered from outbox"
_ATTEMPT = "select task,gen,gate,head,state,seal,valid from attempt"


def _q(db, sql):
    cur = db.cursor()
    try:
        cur.row_factory = None
        return cur.execute(sql).fetchall()
    finally:
        cur.close()


def _need(ok, msg):
    if not ok:
        raise ValueError(msg)


def _compare(old, new):
    oe, ne = _q(old, _EVENT), _q(new, _EVENT)
    oo, no = _q(old, _OUTBOX), _q(new, _OUTBOX)
    oa, na = _q(old, _ATTEMPT), _q(new, _ATTEMPT)
    tasks = {r[1] for r in oe} | {r[0] for r in oa}
    ntasks = {r[1] for r in ne} | {r[0] for r in na}
    _need(len(tasks) == 3 and ntasks == tasks, "tasks differ or not three")

    heads = {}
    for a in oa:
        if a[3] == 1:
            _need(a[6] == 1 and a[0] not in heads, "bad old head")
            _need(_GATES.get(a[2]) == a[4], "bad old head gate/state")
            heads[a[0]] = a
    _need(len(heads) == 3 and set(heads) == tasks, "missing/extra old heads")
    _need(
        Counter((a[2], a[4]) for a in heads.values()) == Counter(_GATES.items()),
        "old head gates",
    )
    closed = next(t for t, a in heads.items() if a[2] == 4)
    open_tasks = sorted(t for t, a in heads.items() if a[2] in (2, 3))
    _need(len(open_tasks) == 2, "nonclosed tasks")

    oec, nec = Counter(oe), Counter(ne)
    _need(not (oec - nec), "old event row changed or missing")
    added_ev = list((nec - oec).elements())
    _need(len(added_ev) == 2, "need exactly two new events")
    old_max = max((r[0] for r in oe), default=None)
    _need(
        all(old_max is None or r[0] > old_max for r in added_ev),
        "new event seq not above old max",
    )
    by_task = {}
    for r in added_ev:
        _need(
            r[1] in open_tasks and r[1] not in by_task,
            "new event task duplicate or closed",
        )
        by_task[r[1]] = r
    _need(set(by_task) == set(open_tasks), "new events not one per nonclosed task")

    ooc, noc = Counter(oo), Counter(no)
    _need(not (ooc - noc), "old outbox row changed or missing")

    def c4(rows):
        return Counter(r for r in rows if r[0] == closed and r[2] == 4)

    _need(c4(oa) == c4(na), "closed gate4 attempts changed")

    base = Counter(oa)
    for t in open_tasks:
        h = heads[t]
        base[h] -= 1
        base[(t, h[1], h[2], 0, h[4], h[5], 0)] += 1
    nac = Counter(na)
    _need(not (base - nac), "old attempt row changed or missing")
    added_at = list((nac - base).elements())
    _need(len(added_at) == 2, "need exactly two new attempt rows")
    new_heads = {}
    for a in added_at:
        _need(
            a[0] in open_tasks
            and a[0] not in new_heads
            and a[3] == 1
            and a[6] == 1
            and a[4] == "PLAN",
            "bad new head",
        )
        h = heads[a[0]]
        _need(a[1] == h[1] + 1 and a[2] == h[2], "new head gen/gate")
        new_heads[a[0]] = a
    _need(set(new_heads) == set(open_tasks), "missing/extra new heads")
    actual_heads = [a for a in na if a[3] == 1]
    _need(Counter(a[0] for a in actual_heads) == Counter(tasks), "missing/extra heads")
    _need(all(a[6] == 1 for a in actual_heads), "invalid head")

    for t in open_tasks:
        e, h, a = by_task[t], heads[t], new_heads[t]
        _need(
            e[2] == a[1] and e[3] == a[2] == h[2] and e[4] == "PLAN",
            "new event/head mismatch",
        )

    expected_ob = Counter(
        (by_task[t][0], "local", 0, by_task[t][5], None) for t in open_tasks
    )
    _need(Counter(noc - ooc) == expected_ob, "new/orphan notifications")


def verify(old: sqlite3.Connection, new: sqlite3.Connection):
    try:
        _compare(old, new)
    except (sqlite3.Error, TypeError) as e:
        raise ValueError(f"invalid outbox state: {e}") from e
