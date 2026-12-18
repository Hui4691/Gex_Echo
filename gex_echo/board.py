"""Queue shared by configured channels, with a single active requirement."""

import argparse
import fcntl
import json
import os
import signal
import sqlite3
import time
from contextlib import ExitStack, closing, contextmanager
from pathlib import Path

from . import config as configuration
from . import flow
from .catalog import snapshot
from .channel import ChannelError
from .config import DEFAULT
from .engine import Engine, policy_versions
from .onboarding import preferences
from .flow import Blocked, digest, require
from .preview import generic
from .project_files import deliver, visible_feedback
from .routes import ModelRoutes
from .runtime import Runtime
from .service import Service, sha

ACTOR = "local"
END = {"CLOSED", "CANCELLED", "TRIAL_ENDED"}
_SCHEMA = """
CREATE TABLE IF NOT EXISTS board_link(
 card TEXT PRIMARY KEY, task TEXT UNIQUE NOT NULL REFERENCES task(id), pane TEXT NOT NULL UNIQUE,
 original TEXT NOT NULL, output TEXT, rendered INTEGER, notified INTEGER, settled INTEGER DEFAULT 0);
CREATE TABLE IF NOT EXISTS media_store(hash TEXT PRIMARY KEY, data BLOB NOT NULL);
CREATE TABLE IF NOT EXISTS board_info(singleton INTEGER PRIMARY KEY CHECK(singleton=1), source TEXT NOT NULL);
"""


class Project:
    def __init__(
        self, config, adapter=None, routes=None, preview_factory=None, *, assigned=None
    ):
        self.config = config = Path(config).resolve()
        self.home = config.parent
        obj = configuration.read(config)
        self.by_issue = configuration.issue_projects(obj)
        self.assigned = assigned
        if assigned:
            obj = configuration.routed_config(obj, assigned)
        cfg = configuration.settings(obj, self.home)
        if assigned:
            self.home = self.home / "projects" / assigned["key"]
            self.home.mkdir(mode=0o700, parents=True, exist_ok=True)
        self.workflow = obj.get("workflow", "v1")
        self.review_count = obj.get("review_count", 4)
        require(
            self.workflow in ("v1", "v2")
            and type(self.review_count) is int
            and self.review_count in (1, 2, 4),
            "BAD_WORKFLOW",
        )
        self.root, self.output = cfg.root, cfg.output
        self.boards = list(configuration.adapters(cfg, adapter))
        self.board = self.boards[0]
        for driver in self.boards:
            if self.by_issue and driver.kind == "multica":
                driver.accept_issue = lambda uid: (
                    self.by_issue.get(uid) == self.assigned
                )
        profile = dict(scope=cfg.scope, actors=[ACTOR], skills=policy_versions())
        self.s = Service(
            self.home / "board.sqlite", routes or ModelRoutes(), profile, {}
        )
        self.db = self.s.db
        try:
            self._bind_boards(cfg.binding)
        except BaseException:
            self.s.close()
            raise
        self.preview_factory = preview_factory or generic.configure

    def _bind_boards(self, source):
        self.db.executescript(_SCHEMA)
        self.db.execute("INSERT OR IGNORE INTO board_info VALUES(1,?)", (source,))
        require(
            self.s.one("SELECT source FROM board_info")[0] == source, "BOARD_CHANGED"
        )

        for backend in self.boards:
            backend.connect(self.db)

    def close(self):
        self.s.close()

    @contextmanager
    def exclusive(self, name):
        with (self.home / name).open("a") as file:
            fcntl.flock(file, fcntl.LOCK_EX)
            yield

    def link(self, cid):
        return self.db.execute(
            "SELECT * FROM board_link WHERE card=?", (cid,)
        ).fetchone()

    def deferred(self):
        return self.db.execute("""SELECT b.* FROM board_link b JOIN attempt a USING(task)
               WHERE NOT settled AND a.head=1 AND a.state='DEFERRED' ORDER BY b.rowid""").fetchall()

    def active(self):
        # Revoking a shared decision can reopen a previously settled dependent.
        self.db.execute("""UPDATE board_link SET settled=0 WHERE settled=1 AND task IN
            (SELECT task FROM attempt WHERE head=1 AND state IN ('WORK','PLAN','REVIEW'))""")
        return self.db.execute(
            """SELECT * FROM board_link WHERE NOT settled AND task NOT IN
               (SELECT task FROM attempt WHERE head=1 AND state='DEFERRED') ORDER BY rowid LIMIT 1"""
        ).fetchone()

    def status(self, cid):
        return self.s.call(ACTOR, "lookup", {"external_id": cid})

    def bind(
        self,
        card,
        prepared=None,
        *,
        trial_g2=False,
        revision=False,
        implementation=(),
        frame_trial=False,
    ):
        if implementation:
            require(self.board.kind == "local", "LOCAL_ONLY")
            configuration.require_owner(self.config)
        cid, pane = card["id"], card["chat"]["paneId"]
        original = self.board.plain_title(card["title"])
        source, media = prepared or self.board.prepare(dict(card, title=original))
        if self.workflow == "v2":
            recent = self.db.execute(
                "SELECT version FROM task ORDER BY rowid DESC LIMIT 1"
            ).fetchone()
            previous = self.s.vault.get(recent[0]).get("library") if recent else None
            library = snapshot(
                self.root,
                self.s.scope,
                implementation=implementation,
                frame_trial=frame_trial,
                previous=previous,
            )
            source = dict(
                source,
                workflow="v2",
                preferences=preferences(),
                library=library,
                method_versions=policy_versions("v2"),
                review_count=self.review_count,
                revision=revision,
                trial_g2=trial_g2,
            )
        else:
            require(
                not trial_g2
                and not revision
                and not implementation
                and not frame_trial,
                "V2_REQUIRED",
            )
        ref = "card-" + cid
        with flow.tx(self.db):
            require(self.active() is None and not self.link(cid), "ALREADY_BOUND")
            self.s.sources[ref] = source
            try:
                item = self.s.call(
                    ACTOR,
                    "create_task",
                    dict(
                        external_id=cid,
                        source_ref=ref,
                        request_id=digest(["intake", self.board.board_id, cid]),
                    ),
                )
            finally:
                self.s.sources.pop(ref, None)
            self.db.execute(
                "INSERT INTO board_link(card,task,pane,original) VALUES(?,?,?,?)",
                (cid, item["task_id"], pane, original),
            )
            for key, data in media.items():
                require(sha(data) == key, "MEDIA_UNAVAILABLE")
                self.db.execute(
                    "INSERT OR IGNORE INTO media_store VALUES(?,?)", (key, data)
                )
        return item

    def step(self, cid, runtime=None):
        status = self.status(cid)
        require(
            self.active()["card"] == cid and status["state"] in flow.PHASE, "NO_ACTION"
        )
        source = self.s.vault.get(status["version"])
        media = {
            d["sha256"]: self.s.one(
                "SELECT data FROM media_store WHERE hash=?", d["sha256"]
            )[0]
            for d in source.get("media", [])
        }
        preview = self.preview_factory(self.s) if status["gate"] == 3 else None
        return Engine(
            self.s, runtime or Runtime(self.db.routes), preview=preview, media=media
        ).step(status["task_id"])

    def verify(self, card):
        row = self.link(card["id"])
        require(row is not None, "WAIT_FOR_START")
        require((card.get("chat") or {}).get("paneId") == row["pane"], "WRONG_PANE")
        return row

    def describe(self, card):
        row = self.verify(card)
        st = self.status(card["id"])
        data = {
            k: st[k]
            for k in (
                "state",
                "gate",
                "generation",
                "rev",
                "report",
                "changes",
                "question",
                "detail",
                "decision_checks",
            )
        }
        data.update(
            card=card["id"],
            title=row["original"],
            folder=row["output"],
            feedback=visible_feedback(st),
        )
        for key in (
            "workflow",
            "disposition",
            "review_count",
            "review_gates",
            "risk",
            "revision",
            "reuse",
            "memory_history",
            "trial_g2",
            "delivery_rev",
        ):
            if key in st:
                data[key] = st[key]
        if st["state"] == "HUMAN":
            with flow.tx(self.db):
                item = self.s._inspect(st["task_id"])
                require(item["rev"] == st["rev"], "STALE")
            data.update(
                summary=item["summary"],
                file_hashes=item["files"],
                files=list(item["files"]),
                self_check=item["self_check"],
                included=[
                    dict(
                        gate=r["gate"],
                        generation=r["generation"],
                        review=r["review"],
                        hashes={
                            n: sha(v.encode())
                            for n, v in self.s.vault.get(r["candidate"])[
                                "files"
                            ].items()
                        },
                    )
                    for r in self.s._manifest(st["task_id"])
                    if not r["packet"] and r["gate"] < st["gate"]
                ],
            )
        return data

    def submit(self, card, generation, rev, command, text):
        """Accept only the explicit version printed to this conversation. No column is a reply."""
        # Read network data before opening a write transaction. The revision is checked again below.
        if self.board.kind == "multica" and command == "reply":
            original = self.verify(card)["original"]
            state = self.status(card["id"])
            if state["workflow"] == "v2" and state["state"] == "HUMAN":
                frozen = self.s.vault.get(state["version"])
                updated, media = self.board.prepare(dict(card, title=original))
                if any(updated[key] != frozen[key] for key in ("entries", "media")):
                    require(text == "更新材料", "SOURCE_CHANGED")
                    command = "refresh"
                else:
                    require(text != "更新材料", "SOURCE_UNCHANGED")
        with self.exclusive("project.lock"), flow.tx(self.db):
            link = self.verify(card)
            cid = link["card"]
            require(link["rendered"] == rev and not link["settled"], "STALE")
            st = self.status(cid)
            require(st["generation"] == generation and st["rev"] == rev, "STALE")
            require(link["notified"] == rev, "NOT_NOTIFIED")
            if command == "refresh":
                require(not st["revision"], "FINISH_AMENDMENT_FIRST")
                frozen.update(updated)
                for key, data in media.items():
                    require(sha(data) == key, "MEDIA_UNAVAILABLE")
                    self.db.execute(
                        "INSERT OR IGNORE INTO media_store VALUES(?,?)", (key, data)
                    )
                self.s._replace(st["task_id"], 1, frozen)
                return self.status(cid)
            if command == "retry":
                require(text == "重试", "BAD_REPLY")
                return self.s.retry(st["task_id"], generation)
            name, field = {
                "reply": ("record_reply", "reply"),
                "answer": ("supply_input", "answer"),
            }[command]
            args = dict(
                task_id=st["task_id"],
                generation=generation,
                rev=rev,
                request_id=digest([cid, rev, command, text]),
                **{field: text},
            )
            return self.s.call(ACTOR, name, args)

    def render(self, cid):
        row = self.link(cid)
        status = self.status(cid)
        rev = status["rev"]
        if row["rendered"] != rev:
            folder = deliver(self.s, ACTOR, status, self.output, row["original"], cid)
            self.db.execute(
                "UPDATE board_link SET rendered=?,output=? WHERE card=?",
                (rev, str(folder), cid),
            )
        return status

    def present(self, cid, notify=True):
        with self.exclusive("project.lock"):
            card = self.board.card(cid)
            row = self.verify(card)
            status = self.render(cid)
            card = self.board.sync(cid, status, row["original"], current=card)
            self.verify(card)
            state, rev = status["state"], status["rev"]
            if state in flow.PHASE:
                return status
            if notify and row["notified"] != rev:
                if card["chat"].get("status") not in ("idle", "done"):
                    return status
                self.board.publish(cid, self.describe(card), self.db)
                self.db.execute(
                    "UPDATE board_link SET notified=? WHERE card=?", (rev, cid)
                )
                card = self.board.sync(cid, status, row["original"])
                self.verify(card)
            if state in END and (not notify or row["notified"] == rev):
                if not notify or card["chat"].get("status") in ("idle", "done"):
                    self.db.execute(
                        "UPDATE board_link SET settled=1 WHERE card=?", (cid,)
                    )
            return status

    def intake(self):
        # Alternate after settlement. An unavailable board cannot starve the other one.
        order = self.boards
        last = self.db.execute(
            "SELECT card FROM board_link ORDER BY rowid DESC LIMIT 1"
        ).fetchone()
        if last:
            order = sorted(order, key=lambda channel: channel.owns(last[0]))
        error = None
        for backend in order:
            self.board = backend
            try:
                cid = backend.intake(self)
            except (Blocked, ChannelError, OSError, ValueError) as exc:
                if self.active():
                    raise
                error = exc
                continue
            if cid:
                return cid
        if error:
            raise error

    def tick(self, runtime=None):
        row = self.active()
        if not row:
            for pending in self.deferred():
                cid = pending["card"]
                self.board = next(b for b in self.boards if b.owns(cid))
                st = self.present(cid)
                if self.link(cid)["notified"] == st["rev"]:
                    answer = self.board.observe(cid, st, self.db, True)
                    if answer:
                        self.submit(self.board.card(cid), st["generation"], st["rev"], *answer[:2])
                        return self.present(cid)
        cid = row["card"] if row else self.intake()
        if not cid:
            return None
        backend = next(
            (b for b in self.boards if b.owns(cid)),
            None,
        )
        require(backend, "BOARD_UNAVAILABLE")
        self.board = backend
        st = self.present(cid)
        pending = (
            st["state"] not in flow.PHASE
            and st["state"] not in END
            and self.link(cid)["notified"] == st["rev"]
        )
        reply = backend.observe(cid, st, self.db, pending)
        if reply:
            require(pending, "NOT_NOTIFIED")
            command, text, _ = reply
            self.submit(backend.card(cid), st["generation"], st["rev"], command, text)
            return self.present(cid)
        if st["state"] in flow.PHASE:
            try:
                with backend.keep_column(self, cid, st):
                    return self.step(cid, runtime)
            except Blocked as e:
                if str(e) != "NO_ACTION":
                    raise
        return st

    def queues(self, stack):
        # One consumer picks the oldest native ticket, one database per project.
        extra = {}
        for spec in self.by_issue.values():
            key = spec["key"]
            if key not in extra:
                extra[key] = stack.enter_context(
                    closing(Project(self.config, assigned=spec))
                )
        projects = [self, *extra.values()]
        for project in projects:
            for row in project.db.execute(
                "SELECT card FROM board_link WHERE card LIKE 'mc_%'"
            ):
                require(
                    self.by_issue.get(row[0][3:]) == project.assigned, "PROJECT_CHANGED"
                )
        return projects

    def next_project(self, projects):
        if len(projects) == 1:
            return self
        from .native import tickets

        for project in projects:
            if project.active():
                return project
        for issue in tickets(projects[1].board.agent):
            for project in projects:
                if project.assigned == self.by_issue.get(issue):
                    return project
        return self

    def watch(self):
        last = None
        with ExitStack() as stack, (self.home / "watch.lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            projects = self.queues(stack)
            while True:
                try:
                    project = self.next_project(projects)
                    before = project.active()
                    prev = before["rendered"] if before else None
                    st = project.tick()
                    info = (
                        "idle"
                        if not st
                        else f"G{st['gate']} V{st['generation']} R{st['rev']} {st['state']}"
                    )
                    delay = 0.2 if st and prev != st["rev"] else 7
                except (
                    OSError,
                    ValueError,
                    ChannelError,
                    Blocked,
                    sqlite3.Error,
                ) as exc:
                    info = (
                        str(exc)[:99]
                        if isinstance(exc, (ChannelError, Blocked))
                        else type(exc).__name__
                    )
                    delay = 10
                if info != last:
                    print(info, flush=True)
                last = info
                time.sleep(delay)


def stop(sig, frame):
    raise SystemExit(128 + sig)


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description="Gex Echo · 只处理已绑定的看板项目")
    parser.add_argument("--config", type=Path, default=DEFAULT)
    commands = parser.add_subparsers(dest="action", required=True)
    for name in ("watch", "status"):
        commands.add_parser(name)
    for name in ("reply", "answer", "retry"):
        p = commands.add_parser(name)
        p.add_argument("card")
        p.add_argument("generation", type=int)
        p.add_argument("rev", type=int)
        p.add_argument("text")
    args = parser.parse_args()
    signal.signal(signal.SIGTERM, stop)
    project = Project(args.config)
    try:
        if args.action == "watch":
            return project.watch()
        card = project.board.current()
        if args.action == "status":
            result = project.describe(card)
        else:
            require(card["id"] == args.card, "WRONG_CARD")
            st = project.submit(card, args.generation, args.rev, args.action, args.text)
            result = {k: st[k] for k in ("state", "gate", "generation", "rev")}
        print(json.dumps(result, ensure_ascii=False))
    except (ChannelError, Blocked) as err:
        raise SystemExit(str(err)) from None
    finally:
        project.close()


if __name__ == "__main__":
    main()
