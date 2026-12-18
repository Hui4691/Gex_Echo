"""Application service. The public adapter dispatches explicit calls only.
One connection per thread. Owner and runtime methods are private, never exported.
"""

import hashlib
import json
import re
import secrets
import time
from pathlib import Path

from . import amendments, catalog
from . import flow as f
from .documents import decode
from .flow import Blocked as Blocked
from .flow import digest, encode, require
from .replies import correction as parse_correction
from .replies import parse as parse_reply


def ident(value):
    require(isinstance(value, str) and re.fullmatch(r"[A-Za-z0-9_.:@-]{1,128}", value), "BAD_ID")
    return value


def sha(data):
    return hashlib.sha256(data).hexdigest()


class Ledger:
    def __init__(self, db):
        self.db = db

    def store(self, obj):
        data = encode(obj).encode()
        key = sha(data)
        self.db.execute("INSERT OR IGNORE INTO object VALUES(?,?)", (key, data))
        require(self.get(key) == obj, "READBACK_MISMATCH")
        return key

    def get(self, key):
        row = self.db.execute("SELECT content FROM object WHERE hash=?", (key,)).fetchone()
        require(row and sha(row[0]) == key, "CHANGED")
        return decode(row[0])


class Service:
    """Transport-independent commands. client and origin are set by trusted configuration."""

    def __init__(self, path, routes, profile, sources, *, now=None):
        self.now = now or (lambda: int(time.time()))
        self.db = f.connect(path, routes)
        self.vault = Ledger(self.db)
        self.db.executescript(Path(__file__).with_name("schema.sql").read_text())
        self.sources = sources
        self.scope = profile["scope"]
        self.profile = profile
        self.pin = digest(profile)
        boot = Path("/proc/sys/kernel/random/boot_id").read_text().strip()
        try:
            with f.tx(self.db):
                self.db.execute(
                    "INSERT OR IGNORE INTO deployment VALUES(1,1,?,?,?)",
                    (self.scope, boot, routes.fingerprint),
                )
                dep = self.one("SELECT * FROM deployment")
                require(
                    dep["version"] == 1
                    and dep["scope"] == self.scope
                    and dep["routes"] == routes.fingerprint,
                    "WRONG_DEPLOYMENT",
                )
                if dep["boot"] != boot:
                    self.db.execute("UPDATE job SET fence=fence+1, deadline=0 WHERE status='OPEN'")
                    self.db.execute("UPDATE attempt SET rev=rev+1 WHERE head=1")
                    self.db.execute("UPDATE deployment SET boot=?", (boot,))
        except BaseException:
            self.db.close()
            raise

    def close(self):
        self.db.close()

    def one(self, sql, *args):
        row = self.db.execute(sql, args).fetchone()
        require(row, "NOT_AVAILABLE")
        return row

    def _event(self, task, detail=""):
        row = f.head(self.db, task)
        state = self.one("SELECT paused FROM task WHERE id=?", task)[0] or row["state"]
        event = self.db.execute(
            "INSERT INTO event VALUES(NULL,?,?,?,?,?,?)",
            (task, row["gen"], row["gate"], state, self.now(), detail),
        ).lastrowid
        self.db.execute(
            "INSERT INTO outbox(event,destination,due) SELECT DISTINCT ?,actor,? FROM binding WHERE task=?",
            (event, self.now(), task),
        )
        return event

    def _access(self, actor, task):
        self.one("SELECT 1 FROM binding WHERE actor=? AND task=?", ident(actor), ident(task))

    def _active(self, task):
        row = self.one("SELECT * FROM task WHERE id=?", task)
        require(row["policy"] == self.pin == digest(self.profile), "STALE_BINDING")
        require(not row["paused"], "PAUSED")
        return f.head(self.db, task)

    def _source(self, ref):
        require(ident(ref) in self.sources, "NOT_AVAILABLE")
        return self.sources[ref]

    def _start(self, actor, external, source):
        ident(external)
        require(
            not self.db.execute(
                "SELECT 1 FROM binding WHERE actor=? AND external_id=?", (actor, external)
            ).fetchone(),
            "ALREADY_BOUND",
        )
        task = secrets.token_hex(16)
        spec = self._source(source)
        snapshot = self.vault.store(spec)
        self.db.execute(
            "INSERT INTO task VALUES(?,?,?,?,NULL,?,?)",
            (task, source, snapshot, self.pin, encode(self.profile), self.now()),
        )
        self.db.execute("INSERT INTO binding VALUES(?,?,?)", (actor, external, task))
        options = {}
        if spec.get("workflow") == "v2":
            options = dict(
                review_count=spec.get("review_count", 4), trial=spec.get("trial_g2", False)
            )
            require(options["review_count"] is not None, "BAD_PATH")
        f.create(self.db, task, definition(self.pin, snapshot), **options)
        self._event(task)
        return self._status(task)

    def _status(self, task):
        row = f.head(self.db, task)
        body = json.loads(row["body"])
        ev = self.one("SELECT * FROM event WHERE task=? ORDER BY seq DESC LIMIT 1", task)
        rec = self.one("SELECT * FROM task WHERE id=?", task)
        state = rec["paused"] or row["state"]
        question = next(
            (body[k]["question"] for k in ("R2", "R1", "W") if k in body and "question" in body[k]),
            None,
        )
        result = dict(
            task_id=task,
            generation=row["gen"],
            gate=row["gate"],
            rev=ev["seq"],
            deployment_scope=self.scope,
            source_ids=sorted(self.vault.get(rec["version"])["entries"]),
            state=state,
            source=rec["origin"],
            version=rec["version"],
            revisions=row["retries"],
            question=question,
            feedback=body.get("feedback"),
            report=body.get("R2", {}).get("report"),
            changes=body["W"]["changes"] if state == "HUMAN" else {},
            decision_checks=body["R2"].get("decision_checks") if state == "HUMAN" else None,
            detail=ev["detail"] if rec["paused"] else None,
            candidate=body.get("W", {}).get("candidate"),
            packet=row["packet"],
            action={
                "HUMAN": "AWAIT_CHAT_REPLY",
                "NEEDS_INPUT": "SUPPLY_INPUT",
                "DEFERRED": "RESUME",
                "CLOSED": "READ_DELIVERY",
                "TRIAL_ENDED": "END_TRIAL",
                "ARBITRATION": "AWAIT_CHAT_REPLY",
            }.get(state, "WAIT" if state in f.PHASE else "CHECK_RUNTIME"),
        )

        if state == "CLOSED":
            # Restoring a signed delivery changes the notification, not the package.
            result["delivery_rev"] = self.one(
                "SELECT min(seq) FROM event WHERE task=? AND gen=? AND state='CLOSED'",
                task,
                row["gen"],
            )[0]
        route = f.path(self.db, task)
        result["workflow"] = "v2" if route else "v1"
        if route:
            result.update(
                review_count=route["required"],
                review_gates=[x["gate"] for x in f.pending(self.db, task)]
                if state == "HUMAN"
                else [],
                trial_g2=bool(route["trial"]),
                risk=body.get("review"),
                revision=self.revision_context(task, row["gate"], "R1"),
            )
            if state == "HUMAN":
                proposals = f.proposals(self.db, task)
                result["changes"] = {
                    name: d["W"]["changes"][k] for name, (_, d, k, _) in proposals.items()
                }
                result["decision_checks"] = {
                    name: d["R2"].get("decision_checks", {}).get(k)
                    for name, (_, d, k, _) in proposals.items()
                }
                result["reuse"] = self._reuse(proposals)
        if state == "NEEDS_INPUT" and route:
            for phase in ("R2", "R1", "W"):
                if target := body.get(phase, {}).get("reopen_gate"):
                    result["reopen_gate"] = target
                    result["question"] += f"（答复后从 G{target} 重新确认）"
                    break
        if state == "HUMAN" and route and row["gate"] == 1:
            result["disposition"] = body["W"].get("disposition")
        if state in ("DEFERRED", "CANCELLED") and row["packet"]:
            result["detail"] = self.one(
                "SELECT reason FROM challenge WHERE packet=?", row["packet"]
            )[0]
        if state == "TRIAL_ENDED":
            result["detail"] = "试验结束，未正式交付"
        history = self.db.execute(
            """SELECT m.version,m.gen,m.k,m.v,i.business_key,i.replaces,r.reason
               FROM memory m LEFT JOIN memory_identity i USING(version)
               LEFT JOIN memory_revocation r USING(version)
               WHERE m.task=? ORDER BY m.version""",
            (task,),
        ).fetchall()
        if history:
            result["memory_history"] = [dict(m) for m in history]
        return result

    def _reuse(self, proposals):
        result = {}
        for name, (gen, draft, k, key) in proposals.items():
            latest = f._latest(self.db, key)
            old = (
                self.one("SELECT task,gen FROM memory WHERE version=?", latest[0])
                if latest
                else None
            )
            base = draft["base"][k]
            result[name] = dict(
                business_key=key,
                generation=gen,
                value=draft["W"]["changes"][k],
                previous=base,
                current=list(latest or (0, None)),
                source=dict(old) if old else None,
                conflict=base != list(latest or (0, None)),
                dependents=self.one(
                    "SELECT count(DISTINCT task) FROM projection WHERE version=?", latest[0]
                )[0]
                if latest
                else 0,
            )
        return result

    def revision_context(self, task, gate, phase):
        return amendments.context(self, task, gate, phase)

    check_revision = staticmethod(amendments.check)

    def call(self, actor, command, args):
        """Model calls never receive these commands. The owner client relays explicit replies."""
        require(ident(actor) in self.profile["actors"], "NOT_AVAILABLE")
        require(isinstance(args, dict), "BAD_REQUEST")
        update = {"task_id", "generation", "rev", "request_id"}
        maintenance = {
            "reopen_content": update | {"kind", "items", "reason"},
            "reject_change": update | {"reason"},
            "revoke_memory": update | {"memory_version", "reason"},
            "classify_memory": update | {"memory_version", "object", "meaning"},
        }
        schemas = {
            **maintenance,
            "create_task": {"external_id", "source_ref", "request_id"},
            "bind_once": {"task_id", "recipient", "request_id", "generation", "rev"},
            "attach_task": {"external_id", "ticket", "request_id"},
            "record_reply": {"task_id", "generation", "rev", "request_id", "reply"},
            "supply_input": {"task_id", "generation", "rev", "request_id", "answer"},
            "resume": {"task_id", "generation", "rev", "request_id"},
            "open_work": {"task_id"},
            "poll_review": {"task_id", "after_event"},
            "read_artifact": {"task_id", "generation", "candidate"},
            "read_manifest": {"task_id"},
            "lookup": {"external_id"},
        }
        require(command in schemas and set(args) == schemas[command], "BAD_REQUEST")
        with f.tx(self.db):
            if command == "lookup":
                task = self.one(
                    "SELECT task FROM binding WHERE actor=? AND external_id=?",
                    actor,
                    ident(args["external_id"]),
                )[0]
                return self._status(task)
            if "task_id" in args:
                task = args["task_id"]
                self._access(actor, task)
                if command == "open_work":
                    return self._status(task)
                if command == "poll_review":
                    cursor = args["after_event"]
                    require(type(cursor) is int and cursor >= 0, "BAD_CURSOR")
                    return [
                        dict(x)
                        for x in self.db.execute(
                            "SELECT seq,gen,gate,state,created,detail FROM event WHERE task=? AND seq>? ORDER BY seq LIMIT 100",
                            (task, cursor),
                        )
                    ]
                if command == "read_manifest":
                    return self._manifest(task)
                if command == "read_artifact":
                    current = f.head(self.db, task)
                    revision = self.revision_context(task, current["gate"], "R1") or {}
                    require(
                        type(args["generation"]) is int
                        and any(
                            x["generation"] == args["generation"]
                            and x["candidate"] == args["candidate"]
                            for x in self._manifest(task) + revision.get("baseline", [])
                        ),
                        "NOT_AVAILABLE",
                    )
                    return self.vault.get(args["candidate"])
            key = ident(args["request_id"])
            signature = digest([command, args])
            replay = self.db.execute(
                "SELECT * FROM request WHERE actor=? AND id=?", (actor, key)
            ).fetchone()
            if replay:
                require(replay["digest"] == signature, "CONFLICT")
                if command in ("record_reply", "supply_input") or command in maintenance:
                    return self._status(task)
                return json.loads(replay["response"])
            if command == "create_task":
                result = self._start(actor, args["external_id"], args["source_ref"])
            elif command == "attach_task":
                token = self.one(
                    "DELETE FROM ticket WHERE digest=? AND recipient=? AND expires>? RETURNING task",
                    digest(ident(args["ticket"])),
                    actor,
                    self.now(),
                )
                external = ident(args["external_id"])
                require(
                    not self.db.execute(
                        "SELECT 1 FROM binding WHERE actor=? AND external_id=?", (actor, external)
                    ).fetchone(),
                    "ALREADY_BOUND",
                )
                self.db.execute("INSERT INTO binding VALUES(?,?,?)", (actor, external, token[0]))
                result = self._status(token[0])
            else:
                status = self._status(task)
                require(
                    all(
                        type(args[k]) is int and args[k] == status[k] for k in ("generation", "rev")
                    ),
                    "STALE",
                )
                if command in maintenance:
                    require(actor == self.profile.get("owner_actor", "local"), "FORBIDDEN")
                    if "reason" in args:
                        require(
                            isinstance(args["reason"], str) and args["reason"].strip(),
                            "REASON_REQUIRED",
                        )
                    if command == "reopen_content":
                        amendments.start(self, status, args)
                    elif command == "reject_change":
                        amendments.reject(self, task)
                    else:
                        self._edit_memory(task, command, args)
                    self._event(task, command.upper())
                    self._invalidate_dependents()
                    result = self._status(task)
                elif command == "bind_once":
                    target = ident(args["recipient"])
                    require(target in self.profile["actors"] and target != actor, "NOT_AVAILABLE")
                    ticket = secrets.token_hex(32)
                    self.db.execute(
                        "INSERT INTO ticket VALUES(?,?,?,?)",
                        (digest(ticket), target, task, self.now() + 120),
                    )
                    result = {"ticket": ticket, "valid_for_seconds": 120}
                elif command == "record_reply":
                    require(actor == self.profile.get("owner_actor", "local"), "FORBIDDEN")
                    reply = args["reply"]
                    require(isinstance(reply, str) and 0 < len(reply) <= 8000, "BAD_REPLY")
                    if status["state"] == "DEFERRED":
                        match = re.fullmatch(r"恢复[：:]\s*(.+)", reply, re.S)
                        require(match and match[1].strip(), "REASON_REQUIRED")
                        source = self.vault.get(status["version"])
                        source.setdefault("clarifications", []).append(
                            dict(question="恢复条件", answer=match[1])
                        )
                        self._replace(task, 1, source)
                        result = self._status(task)
                    elif status["workflow"] == "v2" and (correction := parse_correction(reply)):
                        self._reopen_correction(actor, status, *correction)
                        result = self._status(task)
                    else:
                        require(status["state"] in ("HUMAN", "ARBITRATION"), "NOT_READY")
                        action, picks, reason = parse_reply(reply, status["changes"])
                        if action == "APPROVE" and status.get("disposition") in ("defer", "stop"):
                            require(not picks, "BAD_PICK")
                            action = "DEFER" if status["disposition"] == "defer" else "CANCEL"
                            reason = "认可第一关建议" + ("暂缓" if action == "DEFER" else "终止")
                        challenge = self._prepare(task, status["generation"], action, picks, reason)
                        result = self._decide("chat-" + digest([actor, key]), challenge)["current"]
                elif command == "supply_input":
                    answer = args["answer"]
                    require(
                        status["state"] == "NEEDS_INPUT"
                        and isinstance(answer, str)
                        and answer.strip()
                        and len(answer) <= 8000,
                        "INPUT_NOT_REQUESTED",
                    )
                    # Free-form answers are data. Only an already announced review
                    # target or an explicit owner command can change the gate.
                    if status.get("reopen_gate"):
                        self._reopen_correction(actor, status, status["reopen_gate"], answer)
                    else:
                        source = self.vault.get(status["version"])
                        source.setdefault("clarifications", []).append(
                            dict(question=status["question"], answer=answer)
                        )
                        self._replace(task, status["gate"], source)
                    result = self._status(task)
                else:
                    result = status  # the durable scanner already watches every open job
            self.db.execute(
                "INSERT INTO request VALUES(?,?,?,?)", (actor, key, signature, encode(result))
            )
            return result

    def _reopen_correction(self, actor, status, gate, reason):
        require(actor == self.profile.get("owner_actor", "local"), "FORBIDDEN")
        require(status["state"] in ("HUMAN", "NEEDS_INPUT", "ARBITRATION"), "NOT_READY")
        require(type(gate) is int and 1 <= gate <= status["gate"], "BAD_GATE")
        gate = min(gate, status.get("reopen_gate", gate))
        reason = reason.strip()
        require(reason, "BAD_CHANGE")
        task = status["task_id"]
        require(
            not self.db.execute("SELECT 1 FROM amendment WHERE task=?", (task,)).fetchone(),
            "FINISH_AMENDMENT_FIRST",
        )
        source = self.vault.get(status["version"])
        source.setdefault("clarifications", []).append(
            dict(
                question=f"更正 G{gate}，本次答复取代冲突的旧结论。"
                + (status.get("question") or ""),
                answer=reason,
            )
        )
        source["revision"] = True
        self.db.execute("UPDATE review_path SET required=4 WHERE task=?", (task,))
        self._replace(task, gate, source)

    def _edit_memory(self, task, command, args):
        version = args["memory_version"]
        require(type(version) is int, "BAD_VERSION")
        row = self.one(
            """SELECT m.k,i.business_key FROM memory m LEFT JOIN memory_carry c USING(version)
               JOIN attempt a ON a.task=m.task AND a.gen=coalesce(c.gen,m.gen)
               LEFT JOIN memory_identity i USING(version)
               LEFT JOIN memory_revocation r USING(version)
               WHERE m.task=? AND a.valid=1 AND m.version=? AND r.version IS NULL""",
            task,
            version,
        )
        if command == "revoke_memory":
            self.db.execute("INSERT INTO memory_revocation VALUES(?,?)", (version, args["reason"]))
        else:
            key = f.business_key(args)
            require(
                key and not row["business_key"] and re.fullmatch("D[0-9]+", row["k"]), "BAD_KEY"
            )
            require(not f._latest(self.db, key), "MEMORY_CONFLICT")
            self.db.execute("INSERT INTO memory_identity VALUES(?,?,NULL)", (version, key))

    def _approval(self, row):
        table = (
            "trial_decision" if row["state"] in ("TRIAL_APPROVED", "TRIAL_ENDED") else "decision"
        )
        approved = self.one(
            f"""SELECT a.body,a.gen FROM {table} d JOIN challenge c USING(nonce,packet)
                JOIN attempt a ON c.task=a.task AND c.gen=a.gen
                WHERE c.task=? AND d.packet=? AND c.action='APPROVE'""",
            row["task"],
            row["packet"],
        )
        review = json.loads(approved["body"]).get("review")
        if not review:
            require(row["gen"] == approved["gen"], "APPROVAL_SCOPE")
            return [row["gate"]]
        actual = [
            [gate, gen, json.loads(body)["W"]["candidate"]]
            for gate, gen, body in self.db.execute(
                """SELECT gate,gen,body FROM attempt WHERE task=? AND valid=1 AND packet=? ORDER BY gate""",
                (row["task"], row["packet"]),
            )
        ]
        require(review["snapshots"] == actual, "APPROVAL_SCOPE")
        return [entry[0] for entry in review["snapshots"]]

    def _manifest(self, task):
        result = []
        for row in self.db.execute(
            """SELECT * FROM attempt WHERE task=? AND valid=1
                           AND state IN ('BUNDLED','HUMAN','APPROVED','CLOSED','TRIAL_APPROVED','TRIAL_ENDED')
                           ORDER BY gate""",
            (task,),
        ):
            body = json.loads(row["body"])
            result.append(
                dict(
                    gate=row["gate"],
                    generation=row["gen"],
                    candidate=body["W"]["candidate"],
                    packet=row["packet"],
                    review=body["R2"]["report"],
                )
            )
            if body.get("unchanged"):
                result[-1]["unchanged"] = body["unchanged"]
            if "review" in body:
                result[-1]["approval_gates"] = self._approval(row) if row["packet"] else []
                opinions = body["review"]["opinions"]
                reasons = [
                    r["reason"]
                    for r in opinions.values()
                    if isinstance(r, dict)
                    and isinstance(r.get("reason"), str)
                    and r["reason"].strip()
                ]
                result[-1]["approval_reason"] = " / ".join(reasons) or "完整审阅"
        return result

    def _replace(self, task, earliest, source):
        row = f.head(self.db, task)
        earliest = f.group_start(self.db, task, earliest)
        if source.get("workflow") == "v2":
            staged = f.pending(self.db, task)
            if (
                staged
                and staged[0]["state"] == "BUNDLED"
                and f.path(self.db, task)["required"] == 4
            ):
                earliest = min(earliest, staged[0]["gate"])
        key = self.vault.store(catalog.refresh_brief(source) if earliest == 1 else source)
        self.db.execute("UPDATE task SET version=?, paused=NULL WHERE id=?", (key, task))
        f.reopen(self.db, f._CONFIRM_CHANNEL, task, row["gen"], earliest, definition(self.pin, key))
        self._event(task, "INPUT_UPDATED")
        self._invalidate_dependents()

    def _invalidate_dependents(self):
        while True:
            ref = self.db.execute("""SELECT a.task, min(a.gate) AS gate FROM projection p JOIN attempt a
                 ON p.task=a.task AND p.gen=a.gen JOIN memory m ON p.version=m.version
                 LEFT JOIN memory_carry c ON c.version=m.version
                 JOIN attempt parent ON m.task=parent.task AND coalesce(c.gen,m.gen)=parent.gen
                 LEFT JOIN retained_attempt r ON r.task=parent.task AND r.gen=parent.gen
                 LEFT JOIN retained_attempt baseline ON baseline.task=a.task AND baseline.gen=a.gen
                 LEFT JOIN memory_revocation revoked ON revoked.version=m.version
                 WHERE (a.valid=1 OR baseline.task IS NOT NULL) AND p.task<>m.task AND r.task IS NULL
                   AND (parent.valid=0 OR revoked.version IS NOT NULL)
                   AND NOT EXISTS (SELECT 1 FROM attempt h WHERE h.task=a.task AND h.head=1
                                   AND h.state IN ('TRIAL_ENDED','CANCELLED'))
                 GROUP BY a.task LIMIT 1""").fetchone()
            if not ref:
                break
            task = ref["task"]
            require(
                not self.db.execute("SELECT 1 FROM amendment WHERE task=?", (task,)).fetchone(),
                "AMENDMENT_ACTIVE",
            )
            row = f.head(self.db, task)
            key = self.one("SELECT version FROM task WHERE id=?", task)[0]
            f.reopen(
                self.db,
                f._CONFIRM_CHANNEL,
                task,
                row["gen"],
                ref["gate"],
                digest([definition(self.pin, key), "dependency", row["gen"]]),
            )
            self.db.execute("UPDATE task SET paused=NULL WHERE id=?", (task,))
            self._event(task, "DEPENDENCY_REVOKED")

    def retry(self, task, expected_gen):
        """Reclaim only a paused action, retaining earlier work and the review plan."""
        with f.tx(self.db):
            row = f.head(self.db, task)
            status = self._status(task)
            require(row["gen"] == expected_gen, "STALE")
            require(
                row["state"] in f.PHASE
                and status["state"]
                in (
                    "RUN_MISMATCH",
                    "PREVIEW_UNAVAILABLE",
                    "MEDIA_UNAVAILABLE",
                    "BLOCKED_RUNTIME",
                    "STALE_BINDING",
                ),
                "NOT_BLOCKED",
            )
            require(
                self.pin == self.one("SELECT policy FROM task WHERE id=?", task)[0], "STALE_BINDING"
            )
            changed = self.db.execute(
                """UPDATE job SET fence=fence+1,deadline=0
                WHERE task=? AND gen=? AND phase=? AND status='OPEN'""",
                (task, expected_gen, f.PHASE[row["state"]]),
            )
            require(changed.rowcount == 1, "NO_ACTION")
            self.db.execute("UPDATE task SET paused=NULL WHERE id=?", (task,))
            self._event(task, "RETRY")
            return self._status(task)

    def _inspect(self, task):
        row = self._active(task)
        if row["state"] == "ARBITRATION":
            self.vault.get(self.one("SELECT version FROM task WHERE id=?", task)[0])
            return dict(self._status(task), seal=row["seal"], action="CHANGE_SCOPE_OR_CANCEL")
        require(row["state"] == "HUMAN", "NOT_READY")
        body = json.loads(row["body"])
        candidate = self.vault.get(body["W"]["candidate"])
        self.vault.get(self.one("SELECT version FROM task WHERE id=?", task)[0])
        parents = []
        for x in self.db.execute(
            "SELECT * FROM attempt WHERE task=? AND valid=1 ORDER BY gate", (task,)
        ):
            item = decode(x["body"])
            require(
                x["seal"] == f._seal(task, x["gen"], x["gate"], x["retries"], item)
                and item["parents"] == parents
                and x["gate"] == len(parents) + 1,
                "CHANGED",
            )
            artifact = self.vault.get(item["W"]["candidate"])
            if "reused_from" in item:
                original = self.one(
                    "SELECT body FROM attempt WHERE task=? AND gen=? AND gate=? AND packet IS NOT NULL",
                    task,
                    item["reused_from"],
                    x["gate"],
                )
                require(item["W"] == json.loads(original[0])["W"], "CHANGED")
            for phase in ("W", "R1", "R2"):
                trace = self.vault.get(item[phase]["evidence"])
                require(digest(trace) == item["proof_" + phase]["trace"], "CHANGED")
                self.vault.get(trace["source"])
                require(
                    trace["source"] == self.one("SELECT version FROM task WHERE id=?", task)[0]
                    or x["gate"] < row["gate"]
                    or (phase == "W" and "reused_from" in item),
                    "CHANGED",
                )
            if x["gate"] == 3 and not (
                item.get("workflow") == "v2" and "demo.md" in artifact["files"]
            ):
                checks = item["R2"]["check_evidence"]
                self.vault.get(checks["interaction"])
                if not self.scope.startswith("offline/"):
                    self.vault.get(checks["files"])
            if x["gate"] < row["gate"]:
                if x["state"] == "BUNDLED":
                    require(not x["packet"] and item.get("workflow") == "v2", "MISSING_PARENT")
                else:
                    require(
                        x["state"] in ("APPROVED", "TRIAL_APPROVED") and x["packet"],
                        "MISSING_PARENT",
                    )
                    self._approval(x)
                parents.append(x["seal"] if item.get("workflow") == "v2" else x["packet"])
        proposals = f.proposals(self.db, task)
        conflicts = [
            name
            for name, (_, draft, k, key) in proposals.items()
            if list(f._latest(self.db, key) or (0, None)) != draft["base"][k]
        ]
        return dict(
            self._status(task),
            memory_conflicts=conflicts,
            previous={name: draft["base"][k] for name, (_, draft, k, _) in proposals.items()},
            self_check=body["W"]["report"],
            review_plan=body["R1"]["plan"],
            machine_checks=[body[p]["check_evidence"] for p in ("W", "R2")],
            files={k: sha(v.encode()) for k, v in candidate["files"].items()},
            rules=candidate["rules"],
            summary=candidate["summary"],
            seal=row["seal"],
        )

    def _notice(self, status):
        if status["workflow"] == "v2":
            return [self.scope, status["task_id"], status["rev"]]

    def _prepare(self, task, generation, action, picks, reason):
        with f.tx(self.db):
            status = self._inspect(task)
            return f.prepare(
                self.db,
                f._CONFIRM_CHANNEL,
                task,
                generation,
                action,
                picks,
                self.now(),
                reason,
                notice=self._notice(status),
            )

    def _decide(self, request, challenge):
        with f.tx(self.db):
            cmd = self.one("SELECT * FROM challenge WHERE nonce=?", challenge[0])
            task = cmd["task"]
            prior = self.db.execute(
                """SELECT 1 FROM decision WHERE request=?
                   UNION ALL SELECT 1 FROM trial_decision WHERE request=?""",
                (request, request),
            ).fetchone()
            notice = None if prior else self._notice(self._inspect(task))
            packet = f.decide(
                self.db, f._CONFIRM_CHANNEL, request, challenge, self.now(), notice=notice
            )
            if not prior:
                if (
                    cmd["action"] in ("RETURN", "CHANGE_SCOPE")
                    and f.head(self.db, task)["gate"] == 1
                ):
                    old = self.one("SELECT version FROM task WHERE id=?", task)[0]
                    snap = self.vault.get(old)
                    fresh = catalog.refresh_brief(snap)
                    if fresh != snap:
                        self.db.execute(
                            "UPDATE task SET version=? WHERE id=?", (self.vault.store(fresh), task)
                        )
                if cmd["action"] == "CHANGE_SCOPE":
                    old = self.one("SELECT version FROM task WHERE id=?", task)[0]
                    new = self.vault.get(old)
                    new.setdefault("clarifications", []).append(
                        dict(question="本人调整本关范围", answer=cmd["reason"])
                    )
                    self.db.execute(
                        "UPDATE task SET version=? WHERE id=?", (self.vault.store(new), task)
                    )
                if cmd["action"] == "APPROVE" and amendments.finish(self, task, cmd["gen"]):
                    self._invalidate_dependents()
                self._event(task, "DECISION")
            return {"packet": packet, "current": self._status(task)}


def definition(pin, source):
    return digest(dict(profile=pin, snapshot=source))
