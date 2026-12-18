"""Private transaction layer. Owner replies are bound to the pending version by the service. One SQLite file per deployment, project and environment."""

import json
import secrets
import sqlite3
from contextlib import contextmanager
from dataclasses import dataclass
from hashlib import sha256
from pathlib import Path

from .routes import ModelRoutes


class Blocked(Exception):
    pass


def require(ok, code):
    if not ok:
        raise Blocked(code)


def encode(obj):
    return json.dumps(obj, sort_keys=True, allow_nan=False, separators=(",", ":"))


def digest(obj):
    return sha256(encode(obj).encode()).hexdigest()


class Store(sqlite3.Connection):
    """SQLite transaction adapter. Launcher injects the task's pinned routing policy."""

    routes: ModelRoutes


def connect(path, routes):
    require(isinstance(routes, ModelRoutes), "MISSING_ROUTES")
    db = sqlite3.connect(path, isolation_level=None, timeout=5, factory=Store)
    db.routes = routes
    db.row_factory = sqlite3.Row
    db.execute("PRAGMA foreign_keys=ON")
    db.execute("PRAGMA journal_mode=WAL")
    db.execute("PRAGMA synchronous=FULL")
    db.executescript(Path(__file__).with_name("flow.sql").read_text())
    return db


@contextmanager
def tx(db):
    if db.in_transaction:
        yield
        return
    db.execute("BEGIN IMMEDIATE")
    try:
        yield
        db.commit()
    except BaseException:
        db.rollback()
        raise


# Historical digest namespace. Changing these bytes invalidates existing signed packets.
SCOPE = "gex-community/v1"
_CONFIRM_CHANNEL = object()
PHASE = {"WORK": "W", "PLAN": "R1", "REVIEW": "R2"}


@dataclass(frozen=True)
class Lease:
    task: str
    gen: int
    phase: str
    fence: int
    context: str
    routes_hash: str


@dataclass(frozen=True)
class Receipt:
    route: tuple
    binding: str
    trace: str
    verified: bool
    routes_hash: str


def binding(lease, output):
    return digest([SCOPE, vars(lease), output])


def _seal(task, gen, gate, retries, body):
    return digest([SCOPE, task, gen, gate, retries, body])


def head(db, task):
    # 服务内部读取。绝不把 body、seal 或原始记录透传给 R1。
    row = db.execute("SELECT * FROM attempt WHERE task=? AND head=1", (task,)).fetchone()
    require(row, "NOT_FOUND")
    require(
        row["seal"]
        == _seal(task, row["gen"], row["gate"], row["retries"], json.loads(row["body"])),
        "CHANGED",
    )
    require(json.loads(row["body"]).get("routes_hash") == db.routes.fingerprint, "ROUTES_CHANGED")
    return row


def _queue(db, task, gen, state):
    if state in PHASE:
        db.execute("INSERT INTO job(task,gen,phase) VALUES(?,?,?)", (task, gen, PHASE[state]))


def path(db, task):
    return db.execute("SELECT * FROM review_path WHERE task=?", (task,)).fetchone()


def _next_generation(db, task):
    # Rejecting an amendment restores a historical head. Its successor may already exist.
    return db.execute("SELECT max(gen)+1 FROM attempt WHERE task=?", (task,)).fetchone()[0]


def group_start(db, task, gate):
    """An approved group can only be superseded in full."""
    first = db.execute(
        """SELECT min(gate) FROM attempt WHERE task=? AND valid=1 AND packet=(
               SELECT packet FROM attempt WHERE task=? AND valid=1 AND gate=? AND state IN ('APPROVED','CLOSED')
           )""",
        (task, task, gate),
    ).fetchone()[0]
    return first or gate


def _begin(db, task, gen, gate, src, retries=0, feedback=None):
    require(isinstance(src, str) and src.strip(), "MISSING_INPUT")
    route = path(db, task)
    # V2 binds each reviewed draft, including those still waiting for grouped consent.
    parents = [
        x["seal"] if route else x["packet"]
        for x in db.execute(
            """SELECT seal,packet FROM attempt WHERE task=? AND valid=1
               AND gate<? AND state IN ('APPROVED','BUNDLED','TRIAL_APPROVED') ORDER BY gate""",
            (task, gate),
        )
    ]
    require(len(parents) == gate - 1 and all(parents), "BAD_CHAIN")
    body = {"input": src, "parents": parents, "routes_hash": db.routes.fingerprint}
    state = "WORK"
    if route:
        body["workflow"] = "v2"
        revision = db.execute("SELECT detail FROM amendment WHERE task=?", (task,)).fetchone()
        if revision:
            detail = json.loads(revision[0])
            body["unchanged"] = detail["unchanged"].get(str(gate), {})
            if gate < detail["changed_from"] and str(gate) in detail["unchanged"]:
                # Keep the approved bytes and real worker receipt, rerun independent checks.
                prior = db.execute(
                    """SELECT a.gen,a.body FROM retained_attempt r JOIN attempt a USING(task,gen)
                       WHERE r.task=? AND a.gate=?""",
                    (task, gate),
                ).fetchone()
                frozen = json.loads(prior["body"])
                body.update(
                    reused_from=prior["gen"],
                    W=frozen["W"],
                    proof_W=frozen["proof_W"],
                    base=frozen["base"],
                )
                state = "PLAN"
    if feedback:
        body["feedback"] = feedback
    db.execute(
        """INSERT INTO attempt(task,gen,gate,state,retries,body,seal)
        VALUES(?,?,?,?,?,?,?)""",
        (task, gen, gate, state, retries, encode(body), _seal(task, gen, gate, retries, body)),
    )
    _queue(db, task, gen, state)


def create(db, task, source, *, review_count=None, trial=False):
    with tx(db):
        require(isinstance(task, str) and task.strip() == task and task, "BAD_TASK")
        require(
            not db.execute("SELECT 1 FROM attempt WHERE task=?", (task,)).fetchone(), "DUPLICATE"
        )
        if review_count is not None:
            require(type(review_count) is int and review_count in (1, 2, 4), "BAD_PATH")
            require(type(trial) is bool, "BAD_TRIAL")
            db.execute(
                "INSERT INTO review_path VALUES(?,?,?,?)",
                (task, review_count, 4 if trial else review_count, trial),
            )
        _begin(db, task, 1, 1, source)


def claim(db, task, now, ttl=60):
    with tx(db):
        row = head(db, task)
        phase = PHASE.get(row["state"])
        changed = db.execute(
            """UPDATE job SET deadline=?,fence=fence+1
          WHERE task=? AND gen=? AND phase=? AND status='OPEN' AND deadline<=?
          RETURNING fence""",
            (now + ttl, task, row["gen"], phase, now),
        ).fetchone()
        require(changed and ttl > 0, "NO_ACTION")
        return Lease(task, row["gen"], phase, changed[0], row["seal"], db.routes.fingerprint)


def _active(db, lease, now):
    row = head(db, lease.task)
    require(lease.routes_hash == db.routes.fingerprint, "ROUTES_CHANGED")
    require(
        (row["gen"], PHASE.get(row["state"]), row["seal"])
        == (lease.gen, lease.phase, lease.context),
        "STALE",
    )
    j = db.execute(
        """SELECT 1 FROM job WHERE task=? AND gen=? AND phase=? AND fence=?
           AND status='OPEN' AND deadline>?""",
        (lease.task, lease.gen, lease.phase, lease.fence, now),
    ).fetchone()
    require(j, "EXPIRED")
    return row


def renew(db, lease, now, ttl=60):
    """由执行器续租。过期后原领取者无法延长，也不能再交付。"""
    with tx(db):
        _active(db, lease, now)
        require(ttl > 0, "BAD_TTL")
        db.execute(
            """UPDATE job SET deadline=max(deadline,?) WHERE task=? AND gen=?
                      AND phase=? AND fence=?""",
            (now + ttl, lease.task, lease.gen, lease.phase, lease.fence),
        )


def view(db, lease, now):
    """供内部执行器构造隔离输入。lease 由执行器持有，不能传给模型。"""
    with tx(db):
        row = _active(db, lease, now)
        body = json.loads(row["body"])
        visible = {k: body[k] for k in ("input", "parents")}
        if lease.phase == "W" and body.get("feedback"):
            visible["feedback"] = body["feedback"]
        if lease.phase == "R2":
            visible.update(
                plan=body["R1"]["plan"],
                candidate=body["W"]["candidate"],
                proposed_changes=body["W"]["changes"],
            )
        return visible


def business_key(fields):
    if not isinstance(fields, dict):
        return None
    values = (fields.get("object"), fields.get("meaning"))
    if all(isinstance(v, str) and v.strip() for v in values):
        # The deployment already binds one project. A pair avoids delimiter collisions.
        return json.dumps([v.strip() for v in values], ensure_ascii=False)


def _key(body, display):
    if body.get("workflow") == "v2":
        return business_key(body["W"].get("business_keys", {}).get(display))
    return display


def project_memory(db, task, gen):
    db.execute(
        """INSERT INTO projection(task,gen,k,version)
           SELECT ?,?,k,max(version) FROM published_memory GROUP BY k""",
        (task, gen),
    )


def memory_base(db, task, gen, output):
    base = {
        r[0]: [r[1], r[2]]
        for r in db.execute(
            """SELECT p.k,p.version,m.v FROM projection p JOIN memory m USING(version)
           WHERE p.task=? AND p.gen=?""",
            (task, gen),
        )
    }
    body = {"W": output, "workflow": "v2" if path(db, task) else None}
    return {k: base.get(_key(body, k), [0, None]) for k in output["changes"]}


def _latest(db, k):
    return db.execute(
        "SELECT version,v FROM published_memory WHERE k=? ORDER BY version DESC LIMIT 1",
        (k,),
    ).fetchone()


def memory(db, task=None):
    """全部确认项本单生效，跨单只见本项目当前有效且获选的条目。"""
    if task is None:
        rows = db.execute("SELECT k,v FROM published_memory ORDER BY version")
        return {r["k"]: r["v"] for r in rows}
    rows = db.execute(
        """SELECT gate,gen,body FROM attempt WHERE task=? AND valid=1
                      AND state IN ('APPROVED','CLOSED','TRIAL_APPROVED','TRIAL_ENDED') ORDER BY gate""",
        (task,),
    )
    if path(db, task):
        return {
            name: draft["W"]["changes"][k]
            for name, (_, draft, k, _) in _display_entries(rows).items()
        }
    return {k: v for row in rows for k, v in json.loads(row["body"])["W"]["changes"].items()}


def pending(db, task):
    return db.execute(
        """SELECT * FROM attempt WHERE task=? AND valid=1
           AND state IN ('BUNDLED','HUMAN') ORDER BY gate""",
        (task,),
    ).fetchall()


def proposals(db, task):
    entries = _display_entries(pending(db, task))
    return {
        name: (gen, draft, k, key)
        for name, (gen, draft, k, key) in entries.items()
        if k not in draft.get("unchanged", {})
    }


def _display_entries(rows):
    entries = []
    seen = set()
    duplicate = set()
    for row in rows:
        body = json.loads(row["body"])
        for k in body["W"]["changes"]:
            if k in seen:
                duplicate.add(k)
            seen.add(k)
            entries.append((row, body, k))
    result = {}
    for row, body, k in entries:
        name = f"G{row['gate']}.{k}" if k in duplicate else k
        require(name not in result, "AMBIGUOUS_DECISION")
        result[name] = (row["gen"], body, k, _key(body, k))
    return result


def _review_count(risk):
    if not isinstance(risk, dict) or not all(
        isinstance(risk.get(k), str) and risk[k].strip()
        for k in ("object", "behavior", "impact", "reason")
    ):
        return 4
    count = risk.get("count")
    return count if type(count) is int and count in (1, 2, 4) else 4


def _route_review(db, row, body):
    task, gate = row["task"], row["gate"]
    route = path(db, task)
    if not route:
        return _store(db, row, "HUMAN", body)
    opinions = {
        p: body[p].get("risk") for p in ("W", "R1", "R2") if p != "R2" or body[p].get("risk")
    }
    required = max(route["required"], *map(_review_count, opinions.values()))
    if gate == 1 and body["W"].get("disposition", "proceed") != "proceed":
        required = 4
    staged = pending(db, task)
    body["review"] = dict(
        count=required,
        opinions=opinions,
        minimum=route["minimum"],
        snapshots=[[x["gate"], x["gen"], json.loads(x["body"])["W"]["candidate"]] for x in staged]
        + [[gate, row["gen"], body["W"]["candidate"]]],
    )
    if required > route["required"]:
        db.execute("UPDATE review_path SET required=? WHERE task=?", (required, task))
        missed = next((x["gate"] for x in staged if x["gate"] % (4 // required) == 0), None)
        if missed:
            # A checkpoint was missed. Only unsigned drafts need to go back.
            _store(db, row, "ESCALATED", body)
            reopen(
                db,
                _CONFIRM_CHANNEL,
                task,
                row["gen"],
                missed,
                digest([body["input"], body["review"]]),
                feedback="风险升档，补审尚未确认的内容",
            )
            return
    if gate % (4 // required) == 0:
        return _store(db, row, "HUMAN", body)
    _store(db, row, "BUNDLED", body)
    db.execute("UPDATE attempt SET head=0 WHERE task=? AND gen=?", (task, row["gen"]))
    _begin(db, task, _next_generation(db, task), gate + 1, body["input"])


def _store(db, row, state, body):
    key = (row["task"], row["gen"])
    seal = _seal(*key, row["gate"], row["retries"], body)
    db.execute(
        "UPDATE attempt SET state=?,body=?,seal=? WHERE task=? AND gen=?",
        (state, encode(body), seal, *key),
    )
    _queue(db, *key, state)


def _revise(db, row, body, reason):
    require(isinstance(reason, str) and reason.strip(), "REASON_REQUIRED")
    if row["retries"] == 2:
        body["feedback"] = reason
        _store(db, row, "ARBITRATION", body)
        return
    task, gen = row["task"], row["gen"]
    _store(db, row, "RETURNED", body)
    db.execute("UPDATE attempt SET head=0,valid=0 WHERE task=? AND gen=?", (task, gen))
    _begin(
        db, task, _next_generation(db, task), row["gate"], body["input"], row["retries"] + 1, reason
    )


def _nonempty(obj, keys):
    for k in keys:
        v = obj.get(k)
        valid = (
            isinstance(v, str)
            and bool(v.strip())
            or k == "check_evidence"
            and isinstance(v, dict)
            and bool(v)
            or k == "plan"
            and isinstance(v, list)
            and bool(v)
        )
        require(valid, "MISSING_EVIDENCE")


def _accept(db, lease, output, receipt, now):
    """output 包含冻结文件清单或摘要及报告。machine 由独立检查器填充。"""
    row = _active(db, lease, now)
    phase = lease.phase
    body = json.loads(row["body"])
    _nonempty(output, ["evidence"])
    body[phase] = output
    body["proof_" + phase] = vars(receipt)
    db.execute(
        "UPDATE job SET status='DONE',result=? WHERE task=? AND gen=? AND phase=?",
        (digest(vars(receipt)), lease.task, lease.gen, phase),
    )
    verdict = output.get("verdict")
    if verdict == "NEEDS_INPUT":
        _nonempty(output, ["question"])
        _store(db, row, "NEEDS_INPUT", body)
        return
    if verdict == "REVISE":
        _revise(db, row, body, output.get("reason"))
        return
    require(verdict == "PASS", "BAD_VERDICT")
    if phase == "W":
        _nonempty(output, ["candidate", "report", "check_evidence"])
        require(output.get("machine") == "PASS", "CHECK_FAILED")
        changes = output.get("changes")
        require(
            isinstance(changes, dict)
            and all(
                isinstance(k, str) and k.strip() and isinstance(v, str) and v.strip()
                for k, v in changes.items()
            ),
            "BAD_CHANGE",
        )
        if "memory_base" in output:
            body["base"] = output["memory_base"]
        else:
            body["base"] = {k: list(_latest(db, _key(body, k)) or (0, None)) for k in changes}
        _store(db, row, "PLAN", body)
    elif phase == "R1":
        _nonempty(output, ["plan"])
        _store(db, row, "REVIEW", body)
    else:
        _nonempty(output, ["report"])
        require(output.get("blockers") == [] and output.get("machine") == "PASS", "OPEN_BLOCKER")
        _nonempty(output, ["check_evidence"])
        _route_review(db, row, body)


def complete(db, lease, output, receipt, now):
    """重复回调仅返回其原始结果标识。需要继续执行时必须另查当前可领取动作。"""
    with tx(db):
        require(
            receipt.verified is True
            and receipt.routes_hash == lease.routes_hash == db.routes.fingerprint
            and lease.phase in PHASE.values()
            and receipt.route == db.routes.expected(lease.phase)
            and receipt.trace.strip()
            and receipt.binding == binding(lease, output),
            "BAD_RECEIPT",
        )
        prior = db.execute(
            """SELECT result FROM job WHERE task=? AND gen=? AND phase=?
                            AND status='DONE' AND fence=?""",
            (lease.task, lease.gen, lease.phase, lease.fence),
        ).fetchone()
        if prior:
            require(prior["result"] == digest(vars(receipt)), "CONFLICT")
        else:
            _accept(db, lease, output, receipt, now)
        return receipt.binding


def _packet(db, row, rev, action, picks, reason, nonce, expires, notice):
    require(row["state"] in ("HUMAN", "ARBITRATION"), "NOT_READY")
    permitted = (
        ("CHANGE_SCOPE", "CANCEL") if row["state"] == "ARBITRATION" else ("APPROVE", "RETURN")
    )
    if row["state"] == "HUMAN" and row["gate"] == 1 and path(db, row["task"]):
        permitted += ("DEFER", "CANCEL")
        if json.loads(row["body"])["W"].get("disposition", "proceed") != "proceed":
            permitted = ("RETURN", "DEFER", "CANCEL")
    require(action in permitted, "BAD_ACTION")
    require(action == "APPROVE" or (not picks and reason.strip()), "BAD_RETURN")
    items = proposals(db, row["task"])
    require(picks == sorted(set(picks)) and set(picks) <= items.keys(), "BAD_PICK")
    if picks:
        route = path(db, row["task"])
        require(not route or not route["trial"], "TRIAL_ONLY")
    chosen = set()
    for name in picks:
        _, draft, k, key = items[name]
        require(key, "MISSING_BUSINESS_KEY")
        require(key not in chosen, "MEMORY_CONFLICT")
        chosen.add(key)
        require(draft["base"][k] == list(_latest(db, key) or (0, None)), "MEMORY_CONFLICT")
    binding = [SCOPE, "owner", row["seal"], rev, action, picks, reason, nonce, expires]
    if notice is not None:
        binding.append(notice)
    return digest(binding)


def prepare(db, principal, task, expected_gen, action, picks, now, reason="", *, notice=None):
    """本次回复只适用于对应版本。重复或过期的决定不能推进下一关。"""
    require(principal is _CONFIRM_CHANNEL, "FORBIDDEN")
    with tx(db):
        row = head(db, task)
        require(row["gen"] == expected_gen, "STALE")
        nonce, expires, rev = secrets.token_hex(16), now + 120, row["rev"] + 1
        packet = _packet(db, row, rev, action, picks, reason, nonce, expires, notice)
        db.execute("UPDATE attempt SET rev=? WHERE task=? AND gen=?", (rev, task, expected_gen))
        db.execute(
            "INSERT INTO challenge VALUES(?,?,?,?,?,?,?,?,?)",
            (nonce, task, expected_gen, rev, expires, packet, action, encode(picks), reason),
        )
        return nonce, packet


def decide(db, principal, request, challenge, now, *, notice=None):
    """幂等重试只返回历史回执，不代表旧决定仍生效。"""
    require(principal is _CONFIRM_CHANNEL and request.strip(), "FORBIDDEN")
    nonce, packet = challenge
    with tx(db):
        prior = db.execute(
            """SELECT nonce,packet FROM decision WHERE request=?
                              UNION ALL SELECT nonce,packet FROM trial_decision WHERE request=?""",
            (request, request),
        ).fetchone()
        if prior:
            require(tuple(prior) == challenge, "CONFLICT")
            return packet
        c = db.execute("SELECT * FROM challenge WHERE nonce=?", (nonce,)).fetchone()
        require(c and c["expires"] > now, "INVALID_CHALLENGE")
        task, gen = c["task"], c["gen"]
        row = head(db, task)
        require((row["gen"], row["rev"]) == (gen, c["rev"]), "STALE")
        picks = json.loads(c["picks"])
        require(
            packet
            == c["packet"]
            == _packet(
                db, row, c["rev"], c["action"], picks, c["reason"], nonce, c["expires"], notice
            ),
            "CHANGED",
        )
        route = path(db, task)
        trial = route and route["trial"]
        table = "trial_decision" if trial else "decision"
        db.execute(f"INSERT INTO {table} VALUES(?,?,?)", (request, nonce, packet))
        db.execute("UPDATE attempt SET packet=? WHERE task=? AND gen=?", (packet, task, gen))
        body = json.loads(row["body"])
        if c["action"] == "DEFER":
            db.execute("UPDATE attempt SET state='DEFERRED' WHERE task=? AND gen=?", (task, gen))
        elif c["action"] in ("CHANGE_SCOPE", "CANCEL"):
            require(row["state"] == "ARBITRATION" or c["action"] == "CANCEL", "NOT_READY")
            cancel = c["action"] == "CANCEL"
            db.execute(
                "UPDATE attempt SET state=?,head=?,valid=? WHERE task=? AND gen=?",
                ("CANCELLED" if cancel else "REDEFINED", int(cancel), int(cancel), task, gen),
            )
            if not cancel:
                # The service freezes the new owner clarification in this same transaction.
                _begin(
                    db,
                    task,
                    _next_generation(db, task),
                    row["gate"],
                    digest([body["input"], c["reason"], packet]),
                    0,
                    c["reason"],
                )
        elif c["action"] == "RETURN":
            # An owner returns the entire submission. Restart at its first gate
            # with that gate's retry budget. Machine feedback remains gate-local.
            first = pending(db, task)[0]
            if first["gen"] != gen:
                db.execute(
                    """UPDATE attempt SET state='RETURNED',head=0,valid=0
                       WHERE task=? AND valid=1 AND gate>?""",
                    (task, first["gate"]),
                )
                db.execute("UPDATE attempt SET head=1 WHERE task=? AND gen=?", (task, first["gen"]))
                row, body = first, json.loads(first["body"])
            _revise(db, row, body, c["reason"])
        else:
            items = proposals(db, task)
            for name in picks:
                generation, draft, k, key = items[name]
                version = db.execute(
                    "INSERT INTO memory(task,gen,k,v) VALUES(?,?,?,?)",
                    (task, generation, k, draft["W"]["changes"][k]),
                ).lastrowid
                if route:
                    db.execute(
                        "INSERT INTO memory_identity VALUES(?,?,?)",
                        (version, key, draft["base"][k][0] or None),
                    )
            last = row["gate"] == (2 if trial else 4)
            state = "CLOSED" if last else "APPROVED"
            if trial:
                state = "TRIAL_ENDED" if last else "TRIAL_APPROVED"
            db.execute(
                """UPDATE attempt SET state='APPROVED',packet=?
                   WHERE task=? AND valid=1 AND state='BUNDLED'""",
                (packet, task),
            )
            db.execute(
                "UPDATE attempt SET state=?,head=? WHERE task=? AND gen=?",
                (state, int(last), task, gen),
            )
            if not last:
                _begin(db, task, _next_generation(db, task), row["gate"] + 1, body["input"])
        return packet


def reopen(db, principal, task, expected_gen, earliest, source, *, feedback=None):
    """受信事件，来源变化/澄清后整关保守失效。调用方计算最早依赖关和新快照。"""
    require(principal is _CONFIRM_CHANNEL, "FORBIDDEN")
    with tx(db):
        row = head(db, task)
        require(row["gen"] == expected_gen and 1 <= earliest <= row["gate"], "STALE")
        require(source != json.loads(row["body"])["input"], "NEW_INPUT_REQUIRED")
        earliest = group_start(db, task, earliest)
        db.execute("UPDATE job SET status='VOID' WHERE task=? AND status='OPEN'", (task,))
        db.execute("UPDATE attempt SET valid=0,head=0 WHERE task=? AND gate>=?", (task, earliest))
        _begin(
            db,
            task,
            _next_generation(db, task),
            earliest,
            source,
            row["retries"] if earliest == row["gate"] else 0,
            feedback,
        )
