"""Stage a scoped correction beside the approved chain, then accept or restore atomically."""

import json

from . import flow as f


def _records(candidate):
    from .assembly import _sections, pages, scenarios

    files = candidate["files"]
    records = {rule["id"]: rule for rule in candidate["rules"]}
    if "scenarios.md" in files:
        records.update(scenarios(files["scenarios.md"]))
    if "controls.md" in files:
        descriptions = _sections(files["controls.md"], "P")
        records.update(
            {p: (page, descriptions.get(p)) for p, page in pages(files["map.md"]).items()}
        )
    return records


def impact(kind, items, rows, current):
    """Resolve display numbers against this task's original gate, then walk rule → scene → page."""
    from .assembly import _ids, pages, scenarios

    first = dict(goal=1, scope=1, permission=2, rule=2, path=3, copy=current)
    f.require(
        kind in first
        and isinstance(items, list)
        and items
        and all(isinstance(k, str) and k for k in items),
        "BAD_CHANGE",
    )
    earliest = first[kind]
    f.require(earliest <= current, "BAD_GATE")
    affected = set(items)
    known, rules, scenes, page_map = {}, set(), {}, {}
    decisions = {}
    for gate, (draft, candidate) in rows.items():
        for key in _records(candidate):
            known.setdefault(key, gate)
        for key in draft["changes"]:
            known.setdefault(key, gate)
            identity = draft.get("business_keys", {}).get(key)
            links = identity.get("rules") if isinstance(identity, dict) else None
            decisions[key] = set(links or [r["id"] for r in candidate["rules"]])
        rules.update(r["id"] for r in candidate["rules"])
        files = candidate["files"]
        if "scenarios.md" in files:
            scenes.update(scenarios(files["scenarios.md"]))
        if "controls.md" in files:
            page_map.update(pages(files["map.md"]))
    f.require(affected <= known.keys(), "UNKNOWN_CONTENT")
    expanded = kind in ("goal", "scope", "permission")
    if expanded:
        affected.update(k for k, gate in known.items() if gate >= earliest)
    elif kind == "rule":
        for key in items:
            affected.update(decisions.get(key, ()))
        affected.update(k for k, links in decisions.items() if links & set(items))
        affected.update(k for k, record in scenes.items() if set(_ids(record[0])) & affected)
        affected.update(k for k, record in page_map.items() if set(_ids(record[-1])) & affected)
    if kind == "copy":
        earliest = known[items[0]]
    if kind in ("path", "copy"):
        f.require(all(known[k] == earliest for k in items), "WRONG_CONTENT_GATE")
    if kind == "rule":
        f.require(set(items) <= rules | decisions.keys() | scenes.keys(), "WRONG_CONTENT_GATE")
        earliest = min(earliest, *(known[k] for k in items))
    return dict(
        kind=kind,
        items=items,
        earliest=earliest,
        affected=sorted(affected),
        preserved=sorted(known.keys() - affected),
        expanded=expanded,
    )


def start(service, status, args):
    task, db = status["task_id"], service.db
    f.require(
        not db.execute("SELECT 1 FROM amendment WHERE task=?", (task,)).fetchone(),
        "AMENDMENT_ACTIVE",
    )
    f.require(
        status["workflow"] == "v2"
        and not status["trial_g2"]
        and status["state"] in ("HUMAN", "CLOSED", "NEEDS_INPUT"),
        "NOT_READY",
    )
    rows = {}
    for row in db.execute("SELECT * FROM attempt WHERE task=? AND valid=1 ORDER BY gate", (task,)):
        draft = json.loads(row["body"]).get("W", {})
        if not draft.get("candidate"):
            continue
        rows[row["gate"]] = (draft, service.vault.get(draft["candidate"]))
    detail = impact(args["kind"], args["items"], rows, status["gate"])
    detail["changed_from"] = detail["earliest"]
    detail["earliest"] = f.group_start(db, task, detail["earliest"])
    if detail["expanded"]:
        db.execute("UPDATE review_path SET required=4 WHERE task=?", (task,))
        if status["review_gates"]:
            detail["earliest"] = min(detail["earliest"], status["review_gates"][0])
    detail["baseline"] = [
        dict(
            gate=row["gate"],
            generation=row["generation"],
            candidate=row["candidate"],
            packet=row["packet"],
            approval_gates=row["approval_gates"],
        )
        for row in service._manifest(task)
        if row["packet"]
    ]
    # Hashes help compare unchanged content. Each new gate snapshot is signed as a whole.
    detail["unchanged"] = {}
    for version in detail["baseline"]:
        gate = version["gate"]
        if gate < detail["earliest"]:
            continue
        draft, candidate = rows[gate]
        entries = {**_records(candidate), **draft["changes"]}
        keep = (
            entries.keys()
            if gate < detail["changed_from"]
            else entries.keys() & set(detail["preserved"])
        )
        detail["unchanged"][str(gate)] = {k: f.digest(entries[k]) for k in sorted(keep)}
    detail["reason"] = args["reason"]
    detail["previous_count"] = status["review_count"]
    db.execute(
        "INSERT INTO amendment VALUES(?,?,?,?)",
        (task, status["version"], status["generation"], f.encode(detail)),
    )
    db.execute(
        """INSERT INTO retained_attempt SELECT task,gen FROM attempt
                  WHERE task=? AND valid=1 AND gate>=?""",
        (task, detail["earliest"]),
    )
    source = service.vault.get(status["version"])
    source["revision"] = True
    source.setdefault("clarifications", []).append(
        dict(question="复核 " + "、".join(args["items"]), answer=args["reason"])
    )
    service._replace(task, detail["earliest"], source)


def context(service, task, gate, phase):
    row = service.db.execute(
        """SELECT b.detail,a.body,a.packet FROM amendment b JOIN retained_attempt r USING(task)
           JOIN attempt a USING(task,gen) WHERE b.task=? AND a.gate=?""",
        (task, gate),
    ).fetchone()
    if not row:
        return None
    detail = json.loads(row["detail"])
    if phase != "R1" and json.loads(row["body"]).get("W", {}).get("candidate"):
        draft = json.loads(row["body"])["W"]
        detail.update(
            previous=service.vault.get(draft["candidate"]),
            changes=draft["changes"],
            approval=row["packet"],
        )
    return detail


def check(detail, candidate, changes):
    if not detail:
        return
    if "previous" not in detail:
        return
    old = {**_records(detail["previous"]), **detail["changes"]}
    for key in set(detail["preserved"]) & detail["changes"].keys():
        changes.setdefault(key, detail["changes"][key])
    new = {**_records(candidate), **changes}
    for key in set(detail["preserved"]) & old.keys():
        f.require(old[key] == new.get(key), f"OUTSIDE_AMENDMENT {key}")


def reject(service, task):
    db = service.db
    old = service.one("SELECT * FROM amendment WHERE task=?", task)
    db.execute("UPDATE job SET status='VOID' WHERE task=? AND status='OPEN'", (task,))
    db.execute("UPDATE attempt SET valid=0,head=0 WHERE task=? AND gen>?", (task, old["prior_gen"]))
    db.execute(
        """UPDATE attempt SET valid=1,head=(gen=?),rev=rev+1
                  WHERE task=? AND gen IN (SELECT gen FROM retained_attempt WHERE task=?)""",
        (old["prior_gen"], task, task),
    )
    db.execute("UPDATE task SET version=?,paused=NULL WHERE id=?", (old["source"], task))
    db.execute(
        "UPDATE review_path SET required=? WHERE task=?",
        (json.loads(old["detail"])["previous_count"], task),
    )
    db.execute("DELETE FROM amendment WHERE task=?", (task,))


def finish(service, task, gen):
    db = service.db
    target = db.execute(
        """SELECT b.detail FROM amendment b JOIN attempt a ON b.task=a.task AND b.prior_gen=a.gen
           JOIN attempt candidate ON candidate.task=b.task AND candidate.gen=?
           WHERE b.task=? AND candidate.gate>=a.gate""",
        (gen, task),
    ).fetchone()
    if not target:
        return False
    preserved = set(json.loads(target["detail"])["preserved"])
    # Other tasks may have superseded a staged selection during downstream review.
    for chosen in db.execute(
        """SELECT i.business_key,i.replaces FROM memory m JOIN memory_identity i USING(version)
           JOIN attempt a USING(task,gen) JOIN amendment b USING(task)
           WHERE m.task=? AND a.valid=1 AND m.gen>b.prior_gen""",
        (task,),
    ):
        current = f._latest(db, chosen["business_key"])
        f.require((current[0] if current else None) == chosen["replaces"], "MEMORY_CONFLICT")
    for item in db.execute(
        """SELECT m.version,m.k,n.gen FROM published_memory p JOIN memory m USING(version)
           JOIN attempt old ON old.task=m.task AND old.gen=m.gen
           JOIN attempt n ON n.task=old.task AND n.gate=old.gate AND n.valid=1
           WHERE m.task=? AND old.valid=0""",
        (task,),
    ).fetchall():
        if item["k"] in preserved:
            db.execute(
                "INSERT OR REPLACE INTO memory_carry VALUES(?,?,?)",
                (item["version"], task, item["gen"]),
            )
    db.execute("DELETE FROM amendment WHERE task=?", (task,))
    return True
