"""One private, owner-operated Multica project per deployment. Optional native assignment via local task socket."""

import json
import os
import re
import subprocess
import tempfile
from datetime import datetime
from pathlib import Path
from uuid import UUID

from . import flow, mc_input, mc_report, native, replies
from .channel import Channel, ChannelError, plain_title, presentation
from .config import LEGACY_PROFILES
from .flow import Blocked, digest, require
from .documents import sha

_ENDPOINTS = {
    "local": (
        "http://127.0.0.1:3432",
        "http://127.0.0.1:3431",
        LEGACY_PROFILES["local"],
    ),
    "cloud": ("https://api.multica.ai", "https://multica.ai", LEGACY_PROFILES["cloud"]),
}
_CLI = Path.home() / ".local/bin/multica"
_COLUMNS = {
    "todo": "todo",
    "in_progress": "doing",
    "in_review": "review",
    "blocked": "review",
    "done": "done",
    "cancelled": "done",
}
_MARKER = "材料待补（正文或 TXT/MD/PNG） | "


def _uuid(value):
    try:
        if isinstance(value, str) and str(UUID(value)) == value:
            return value
    except ValueError:
        pass
    raise ChannelError("MULTICA_ID")


def _personal(c, owner, issue):
    return (
        isinstance(c, dict)
        and c.get("author_type") == "member"
        and c.get("author_id") == owner
        and c.get("issue_id") == issue
        and c.get("type") == "comment"
        and c.get("revision") == 1
        and c.get("created_at")
        and c["created_at"] == c.get("updated_at")
        and not any(
            c.get(k)
            for k in (
                "source_task_id",
                "actor_source",
                "quick_action_id",
                "content_truncated",
                "deleted_at",
            )
        )
    )


def _order(c):
    uid = UUID(_uuid(c["id"]))
    return (
        datetime.fromisoformat(c["created_at"]).timestamp(),
        uid.int >> 80 if uid.version == 7 else 0,
    )


def _command(text, state, direct, changes):
    if not text or len(text) > 8000:
        return
    if state in mc_report._PAUSED and text == "重试":
        return "retry", text
    if state == "DEFERRED":
        if re.fullmatch(r"恢复[：:]\s*\S.*", text, re.S):
            return "reply", text
        return
    if state in ("HUMAN", "NEEDS_INPUT", "ARBITRATION") and re.match(r"更正\s*G", text, re.I):
        if replies.correction(text):
            return "reply", text
        return
    if state == "NEEDS_INPUT":
        if re.match(r"^补充[：:]", text):
            text = text[3:].strip()
            if text:
                return "answer", text
        elif direct and not re.match(
            r"^(通过|批准|同意通过|确认|退回|调整范围|终止|重试|补充$)", text
        ):
            return "answer", text
        return
    if state not in ("HUMAN", "ARBITRATION"):
        return
    if state == "HUMAN" and direct and text == "更新材料":
        return "reply", text
    if changes is None:
        changes = dict.fromkeys(re.findall(r"[A-Za-z][A-Za-z0-9_-]*", text))
    try:
        action, *_ = replies.parse(text, changes)
    except Blocked:
        return
    if (state == "HUMAN" and action in ("RETURN", "APPROVE", "CANCEL", "DEFER")) or (
        state == "ARBITRATION" and action in ("CHANGE_SCOPE", "CANCEL")
    ):
        return "reply", text


def _is_notice(c, owner, issue, agent=None):
    return _personal(c, owner, issue) or (
        agent
        and isinstance(c, dict)
        and c.get("author_type") == "agent"
        and c.get("author_id") == agent
        and c.get("issue_id") == issue
        and c.get("type") == "comment"
        and c.get("revision") == 1
        and not c.get("deleted_at")
    )


def pick_reply(
    comments, notice, owner, state, changes=None, agent=None, *, refresh=False, gate=None
):
    """Read only a fresh owner decision on this specific notice or a later top-level comment."""
    issue = notice["issue_id"]
    if (
        not _is_notice(notice, owner, issue, agent)
        or (notice.get("parent_id") and not agent)
        or notice not in comments
    ):
        return
    candidates = []
    for c in comments:
        if (
            not _personal(c, owner, issue)
            or c.get("attachments")
            or not isinstance(c.get("content"), str)
        ):
            continue
        parent = c.get("parent_id")
        if parent not in (None, notice["id"]) or c.get("id") == notice["id"]:
            continue
        try:
            order = _order(c)
            if order < _order(notice) or (parent is None and order == _order(notice)):
                continue
        except (TypeError, ValueError, KeyError, ChannelError):
            continue
        text = c["content"].strip()
        if parent is None and (
            state in ("HUMAN", "ARBITRATION", "DEFERRED")
            or (state == "NEEDS_INPUT" and not re.match(r"^补充[：:]", text))
        ):
            marker = re.search(r"\bV[0-9]+ R[0-9]+\b", notice["content"])
            if not marker or not text.startswith(marker[0] + " "):
                continue
            text = text[len(marker[0]) :].strip()
        cmd = _command(text, state, parent is not None, changes)
        target = replies.correction(text)
        if target and (not gate or target[0] > gate):
            continue
        if cmd and state == "HUMAN" and text.startswith(("暂缓", "终止")) and gate != 1:
            continue
        if cmd and cmd[1] == "更新材料":
            if refresh:
                return (*cmd, c["id"])
            continue
        if cmd:
            candidates.append((order, (*cmd, c["id"])))
    if candidates:
        return min(candidates, key=lambda entry: entry[0])[1]


def _signature(c):
    return digest(
        [
            c["id"],
            c["issue_id"],
            c["author_id"],
            c["created_at"],
            c["content"],
            *(
                [c.get("parent_id"), c.get("source_task_id")]
                if c.get("author_type") == "agent"
                else []
            ),
            sorted(
                (a["id"], a["filename"], a["size_bytes"], a["comment_id"])
                for a in c.get("attachments") or []
            ),
        ]
    )


class Multica(Channel):
    def accept_issue(self, uid):
        return True

    kind = "multica"
    prefix = "mc_"

    def connect(self, db):
        db.executescript("""CREATE TABLE IF NOT EXISTS mc_notice(
 card TEXT NOT NULL REFERENCES board_link(card), rev INTEGER NOT NULL, comment TEXT UNIQUE NOT NULL,
 signature TEXT NOT NULL, PRIMARY KEY(card,rev));
CREATE TABLE IF NOT EXISTS mc_info(singleton INTEGER PRIMARY KEY CHECK(singleton=1), source TEXT NOT NULL);
""")
        db.execute("INSERT OR IGNORE INTO mc_info VALUES(1,?)", (self.source,))
        require(
            db.execute("SELECT source FROM mc_info").fetchone()[0] == self.source,
            "MULTICA_CHANGED",
        )

    plain_title = staticmethod(plain_title)

    def __init__(self, spec):
        self.workspace = _uuid(spec["workspace"])
        self.board_id = _uuid(spec["project"])
        self.owner = _uuid(spec["owner"])
        self.agent = _uuid(spec["agent"]) if "agent" in spec else None
        self.instance = spec.get("instance", "local")
        require(self.instance in _ENDPOINTS, "MULTICA_INSTANCE")
        self.api, self.app, self.profile = _ENDPOINTS[self.instance]
        self.source = digest([self.api, self.workspace, self.board_id, self.owner])
        if self.agent:
            self.source = digest([self.source, self.agent])
        if "profile" in spec:
            require(
                isinstance(spec["profile"], str)
                and re.fullmatch(r"[A-Za-z0-9_-]+", spec["profile"]),
                "MULTICA_PROFILE",
            )
            if spec["profile"] != self.profile:
                self.profile = spec["profile"]
                self.source = digest([self.source, self.profile])

    def _call(self, *args, stdin=None, cwd=None, download=False):
        env = {k: v for k, v in os.environ.items() if not k.startswith("MULTICA_")}
        env.update(
            MULTICA_SERVER_URL=self.api,
            MULTICA_APP_URL=self.app,
            NO_PROXY="localhost,127.0.0.1",
            no_proxy="localhost,127.0.0.1",
        )
        cmd = [
            _CLI,
            "--profile",
            self.profile,
            "--server-url",
            self.api,
            "--workspace-id",
            self.workspace,
            *args,
        ]
        if not download:
            cmd += ["--output", "json"]
        try:
            res = subprocess.run(
                cmd,
                input=stdin or "",
                capture_output=True,
                encoding="utf-8",
                timeout=30,
                env=env,
                cwd=cwd,
                check=True,
            )
            if download:
                return
            result = json.loads(res.stdout)
        except (OSError, subprocess.SubprocessError, ValueError):
            raise ChannelError("MULTICA_CLI_" + "_".join(args[:2]).upper()) from None
        if not isinstance(result, (dict, list)):
            raise ChannelError("MULTICA_RESPONSE")
        return result

    def check(self):
        project = self._call("project", "get", self.board_id)
        require(
            project.get("id") == self.board_id
            and project.get("workspace_id") == self.workspace
            and project.get("visibility") == "private"
            and project.get("creator_id") == self.owner
            and not project.get("archived_at")
            and not project.get("workflow_id"),
            "MULTICA_PROJECT",
        )
        require(
            self._call("user", "profile", "get").get("id") == self.owner,
            "MULTICA_OWNER",
        )

    def eligible(self, item):
        assignment = (item.get("assignee_type"), item.get("assignee_id"))
        return (
            item.get("workspace_id") == self.workspace
            and (
                item.get("project_id") == self.board_id
                or (self.agent and item.get("project_id") is None)
            )
            and item.get("creator_type") == "member"
            and item.get("creator_id") == self.owner
            and (
                assignment == ("agent", self.agent)
                if self.agent
                else assignment in ((None, None), ("member", self.owner))
            )
            and not any(
                item.get(k)
                for k in (
                    "parent_issue_id",
                    "blocked_count",
                    "blocked_by",
                    "duplicate_of",
                    "archived_at",
                    "deleted_at",
                    "stage",
                    "source_task_id",
                )
            )
        )

    def list_cards(self):
        result = []
        offset = 0
        while True:
            page = self._call(
                "issue",
                "list",
                "--project",
                self.board_id,
                "--limit",
                "100",
                "--offset",
                str(offset),
            )
            items = page["issues"]
            for i in items:
                if self.eligible(i) and i["status"] not in (
                    "backlog",
                    "done",
                    "cancelled",
                ):
                    result.append(
                        dict(
                            id="mc_" + _uuid(i["id"]),
                            column=_COLUMNS.get(i["status"]),
                            order=i["number"],
                        )
                    )
            if not page.get("has_more"):
                if result:
                    self.check()
                return result
            require(items, "MULTICA_PAGING")
            offset += len(items)

    def card(self, cid):
        require(cid.startswith("mc_"), "MULTICA_ID")
        raw = _uuid(cid[3:])
        i = self._call("issue", "get", raw)
        require(i.get("id") == raw and self.eligible(i), "MULTICA_SCOPE")
        return dict(
            id=cid,
            issue_id=raw,
            workspace_id=self.workspace,
            creator_id=self.owner,
            title=i["title"],
            body=i.get("description"),
            attachments=[
                a for a in i.get("attachments") or [] if not a.get("comment_id")
            ],
            column=_COLUMNS.get(i["status"]),
            status=i["status"],
            chat=dict(paneId="multica:" + raw, status="idle"),
        )

    def _download(self, aid, target):
        self._call(
            "attachment",
            "download",
            _uuid(aid),
            "--output-dir",
            ".",
            cwd=target.parent,
            download=True,
        )
        files = list(target.parent.iterdir())
        require(
            len(files) == 1 and not files[0].is_symlink() and files[0].is_file(),
            "ATTACHMENT_UNAVAILABLE",
        )
        files[0].rename(target)

    def prepare(self, card):
        return mc_input.prepare(card, self._download, project_name=self.project_name)

    def _update(self, cid, title, status=None, *, current=None):
        card = current or self.card(cid)
        require(card["id"] == cid, "WRONG_CARD")
        args = ["issue", "update", card["issue_id"], "--no-start", "--title", title]
        if status:
            args += ["--status", status]
        if card["title"] != title or (status and card["status"] != status):
            self._call(*args)
            card = self.card(cid)
            require(
                card["title"] == title and (not status or card["status"] == status),
                "MULTICA_SYNC",
            )
        return card

    def intake(self, project):
        if self.agent:
            candidates = [
                "mc_" + i for i in native.tickets(self.agent) if self.accept_issue(i)
            ]
        else:
            candidates = [
                item["id"]
                for item in sorted(self.list_cards(), key=lambda x: x["order"])
                if item["column"] == "todo" or project.link(item["id"])
            ]
        for cid in candidates:
            row = project.link(cid)
            if row:
                if row["settled"]:
                    self.sync(cid, project.status(cid), row["original"])
                    if self.agent:
                        native.finish(cid[3:], "本单已结束，请查看原卡交付记录。")
                continue
            if self.agent:
                self.check()
            try:
                card = self.card(cid)
            except Blocked as e:
                if self.agent and str(e) == "MULTICA_SCOPE":
                    native.finish(cid[3:], "任务已改派或不在接单范围。")
                    continue
                raise
            if card["status"] not in (
                ("todo", "in_progress") if self.agent else ("todo",)
            ):
                if self.agent:
                    native.finish(cid[3:], "请把需求设为待办后重新指派。")
                continue
            name = card["title"].removeprefix(_MARKER)
            original = plain_title(name)
            try:
                prepared = self.prepare(dict(card, title=original))
            except (Blocked, OSError, ValueError):
                if name == card["title"]:
                    self._update(cid, _MARKER + name)
                if self.agent:
                    native.finish(cid[3:], "请补充正文或 TXT、MD、PNG 附件后重新指派。")
                continue
            if self.card(cid) != card:
                continue
            project.bind(dict(card, title=original), prepared=prepared)
            return cid

    def sync(self, cid, status, title, *, current=None):
        label, column = presentation(status, title)
        key = {"doing": "in_progress", "review": "in_review", "done": "done"}[column]
        if column == "review" and status["state"] != "HUMAN":
            key = "blocked"
        if status["state"] == "CANCELLED":
            key = "cancelled"
        return self._update(cid, label, key, current=current)

    def _comments(self, raw):
        comments = self._call("issue", "comment", "list", _uuid(raw), "--full")
        require(isinstance(comments, list), "MULTICA_COMMENTS")
        return comments

    def publish(self, cid, status, db):
        self.check()
        content, paths = mc_report.render(status, status["folder"])
        raw = self.card(cid)["issue_id"]
        key = digest([self.source, cid, status["rev"], content])
        args = [
            "issue",
            "comment",
            "add",
            raw,
            "--content-stdin",
            "--idempotency-key",
            key,
        ]
        cwd = (
            Path(status["folder"])
            if len({p.parent for p in paths}) > 1
            else (paths[0].parent if paths else None)
        )
        for path in paths:
            args += ["--attachment", str(path.relative_to(cwd))]
        sent = None
        parent = None
        if self.agent:
            # Notification from a comment-triggered task must stay in its thread.
            runs = self._call("issue", "runs", raw, "--active")
            run = next(
                (
                    r
                    for r in runs
                    if r.get("agent_id") == self.agent
                    and r.get("status") == "running"
                    and r.get("issue_id") == raw
                ),
                None,
            )
            if run:
                parent = run.get("trigger_comment_id")
            sent = native.send(
                raw,
                "post",
                key=key,
                content=content,
                parent=parent,
                paths=[str(p) for p in paths],
            )
        if sent is None:
            # Recover delivery after an interrupted run or for a queued request.
            sent = self._call(*args, stdin=content, cwd=cwd)
        found = next((c for c in self._comments(raw) if c["id"] == sent["id"]), None)
        require(
            _is_notice(found, self.owner, raw, self.agent)
            and (
                found.get("parent_id") == parent
                if found["author_type"] == "agent"
                else not found.get("parent_id")
            )
            and found["content"] == content,
            "MULTICA_RECEIPT",
        )
        files = found.get("attachments") or []
        require(
            all(
                a["workspace_id"] == self.workspace
                and a["issue_id"] == raw
                and a["comment_id"] == found["id"]
                and a["uploader_id"] in (self.owner, self.agent or self.owner)
                for a in files
            )
            and sorted((a["filename"], a["size_bytes"]) for a in files)
            == sorted((p.name, p.stat().st_size) for p in paths),
            "MULTICA_FILES",
        )
        if status.get("workflow") == "v2":
            for attachment in files:
                local = next(p for p in paths if p.name == attachment["filename"])
                with tempfile.TemporaryDirectory(prefix="gex-receipt-") as temp:
                    copy = Path(temp) / "receipt"
                    self._download(attachment["id"], copy)
                    require(
                        sha(mc_report._read(copy)) == sha(mc_report._read(local)),
                        "MULTICA_BYTES",
                    )
        db.execute(
            "INSERT OR IGNORE INTO mc_notice VALUES(?,?,?,?)",
            (cid, status["rev"], found["id"], _signature(found)),
        )
        require(
            tuple(
                db.execute(
                    "SELECT comment,signature FROM mc_notice WHERE card=? AND rev=?",
                    (cid, status["rev"]),
                ).fetchone()
            )
            == (found["id"], _signature(found)),
            "MULTICA_VERSION",
        )

    def reply(self, cid, st, db):
        row = db.execute(
            "SELECT comment,signature FROM mc_notice WHERE card=? AND rev=?",
            (cid, st["rev"]),
        ).fetchone()
        require(row, "MULTICA_VERSION")
        cs = self._comments(cid[3:])
        root = next((c for c in cs if c["id"] == row[0]), None)
        require(
            root
            and _signature(root) == row[1]
            and _is_notice(root, self.owner, cid[3:], self.agent),
            "MULTICA_NOTICE_CHANGED",
        )
        decision = pick_reply(
            cs,
            root,
            self.owner,
            st["state"],
            st.get("changes") or {},
            self.agent,
            refresh=st.get("workflow") == "v2",
            gate=st["gate"] if st.get("workflow") == "v2" else None,
        )
        if decision and decision[1] == "更新材料":
            from .service import Ledger

            frozen = Ledger(db).get(st["version"])
            card = self.card(cid)
            original = db.execute(
                "SELECT original FROM board_link WHERE card=?", (cid,)
            ).fetchone()[0]
            current, _ = self.prepare(dict(card, title=original))
            if all(frozen[k] == current[k] for k in ("entries", "media")):
                decision = pick_reply(
                    cs,
                    root,
                    self.owner,
                    st["state"],
                    st.get("changes") or {},
                    self.agent,
                    gate=st["gate"] if st.get("workflow") == "v2" else None,
                )
        if decision:
            self.check()
        return decision

    def observe(self, cid, st, db, pending):
        if self.agent:
            label = {
                "WORK": "工作端正在处理",
                "PLAN": "独立验收端制定检查计划",
                "REVIEW": "独立验收端核对交付物",
                "HUMAN": "验收已通过，等待本人确认",
                "CLOSED": "已结单，完整交付包见原卡",
                "CANCELLED": "已终止",
                "DEFERRED": "暂缓，待恢复",
                "TRIAL_ENDED": "试验结束，未正式交付",
                "NEEDS_INPUT": "等待补充材料",
            }.get(st["state"], "处理暂停，请查看本卡最新通知")
            message = f"第{st['gate']}关 · V{st['generation']} · {label}"
            if st["state"] in flow.PHASE:
                native.send(cid[3:], "progress", text=message)
            elif st["state"] in {"CLOSED", "CANCELLED", "TRIAL_ENDED"}:
                native.finish(cid[3:], message)
        if pending:
            reply = self.reply(cid, st, db)
            if reply:
                return reply
            if self.agent:
                native.finish(cid[3:], message)
