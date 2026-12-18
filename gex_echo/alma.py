"""One local, manually scheduled Alma board. Card columns never approve a task."""

import re
import subprocess
from contextlib import contextmanager
from pathlib import Path
from threading import Event, Thread

from .channel import Channel, _check, plain_title, presentation
from .channel import ChannelError as AlmaError
from .documents import decode, sha
from .flow import Blocked, require
from .project_files import MAX_SOURCE, _regular, brief
from .service import ident


def _attachment(card, item):
    ref = item if isinstance(item, dict) else {"path": item}
    raw = ref.get("path") or ref.get("localPath")
    require(
        isinstance(raw, str) and raw.startswith("/") and "\x00" not in raw,
        "ATTACHMENT_PATH",
    )
    path = Path(raw)
    board_id = ident(card.get("boardId"))
    card_id = ident(card.get("id"))
    require(
        re.fullmatch(r"[A-Za-z0-9_-]+", board_id)
        and re.fullmatch(r"[A-Za-z0-9_-]+", card_id),
        "BAD_CARD_ID",
    )
    root = Path.home() / ".config/alma/boards" / board_id / "attachments" / card_id
    require(path.parent == root and not path.name.startswith("."), "ATTACHMENT_PATH")
    ext = path.suffix.lower()
    require(ext in (".txt", ".md", ".png"), "ATTACHMENT_TYPE")
    try:
        data = _regular(path, 5 * 1024 * 1024 if ext == ".png" else MAX_SOURCE)
    except (OSError, RuntimeError):
        raise Blocked("ATTACHMENT_UNAVAILABLE") from None
    for key in ("bytes", "size"):
        if key in ref:
            require(ref[key] == len(data), "ATTACHMENT_CHANGED")
    if "sha256" in ref:
        require(ref["sha256"] == sha(data), "ATTACHMENT_CHANGED")
    return path, data


def _pane(card):
    return (card.get("chat") or {}).get("paneId")


class Alma(Channel):
    kind = "alma"
    prefix = "c_"

    def __init__(self, board_id, cwd):
        _check(
            isinstance(board_id, str) and re.fullmatch(r"b_[a-zA-Z0-9_-]+", board_id),
            "ALMA_BOARD_ID",
        )
        self.board_id = board_id
        self.cwd = Path(cwd).resolve()
        _check(self.cwd.is_dir(), "ALMA_DIRECTORY")

    def _call(self, *args):
        # A timeout may have happened after a successful write. Never retry a mutation here.
        try:
            p = subprocess.run(
                ["alma", "board", *args],
                cwd=self.cwd,
                text=True,
                encoding="utf-8",
                stdin=subprocess.DEVNULL,
                capture_output=True,
                timeout=90 if args[0] in ("run", "send") else 20,
            )
        except (OSError, UnicodeError, subprocess.TimeoutExpired):
            raise AlmaError("ALMA_UNAVAILABLE_" + args[0].upper()) from None
        _check(not p.returncode, "ALMA_FAILED_" + args[0].upper())
        return p.stdout

    def _same_dir(self, path):
        try:
            return (
                isinstance(path, str)
                and Path(path).is_absolute()
                and Path(path).resolve() == self.cwd
            )
        except (OSError, ValueError):
            return False

    def _read(self, method, *keys):
        try:
            result = decode(self._call(method, *keys, "--json"))
        except ValueError:
            raise AlmaError("ALMA_RESPONSE") from None
        board = result.get("board") if isinstance(result, dict) else None
        _check(
            isinstance(board, dict)
            and board.get("id") == self.board_id
            and self._same_dir(board.get("cwd"))
            and (not board.get("projectDir") or self._same_dir(board["projectDir"])),
            "ALMA_BOARD_MISMATCH",
        )
        _check(board.get("parallel") == 0, "ALMA_AUTO_RUN")
        return result

    def _eligible(self, card, board):
        # Tracked chats may have originated in another project, even when cwd is absent.
        if (
            not isinstance(card, dict)
            or card.get("boardId") != self.board_id
            or card.get("tracked")
        ):
            return False
        if card.get("cwd") and not self._same_dir(card["cwd"]):
            return False
        chat = card.get("chat") or {}
        if not isinstance(chat, dict) or (
            chat.get("cwd") and not self._same_dir(chat["cwd"])
        ):
            return False
        if card.get("workspace") and card["workspace"] not in (
            board.get("workspace"),
            self.cwd.name,
        ):
            return False
        agent = card.get("agent") or board.get("agent") or chat.get("agent")
        return (
            agent == "codex"
            and chat.get("agent", "codex") == "codex"
            and isinstance(card.get("id"), str)
            and re.fullmatch(r"c_[a-zA-Z0-9_-]+", card["id"])
            and card.get("column") in ("todo", "doing", "review", "done")
        )

    def list_cards(self):
        result = self._read("show", self.board_id)
        _check(isinstance(result.get("cards"), list), "ALMA_RESPONSE")
        return [c for c in result["cards"] if self._eligible(c, result["board"])]

    def card(self, cid):
        _check(
            isinstance(cid, str) and re.fullmatch(r"c_[a-zA-Z0-9_-]+", cid),
            "ALMA_CARD_ID",
        )
        result = self._read("card", cid)
        c = result.get("card")
        _check(
            self._eligible(c, result["board"]) and c["id"] == cid, "ALMA_CARD_MISMATCH"
        )
        return c

    def current(self):
        """Resolve only the invoking herdr conversation. Never guess a card from the queue."""
        result = self._read("card")
        c = result.get("card")
        _check(self._eligible(c, result["board"]) and _pane(c), "ALMA_CURRENT_CARD")
        return c

    plain_title = staticmethod(plain_title)

    def prepare(self, card):
        return brief(card, loader=_attachment, project_name=self.project_name)

    def retitle(self, cid, title):
        before = self.card(cid)
        self._call("edit", cid, "--title", title)
        after = self.card(cid)
        _check(
            _pane(after) == _pane(before) and after["title"] == title, "ALMA_READBACK"
        )
        return after

    def run(self, cid):
        c = self.card(cid)
        if _pane(c):
            return c
        _check(
            c["column"] == "todo"
            and not c.get("startedAt")
            and not c.get("chat")
            and not any(h.get("event") == "started" for h in c.get("history", [])),
            "ALMA_ALREADY_STARTED",
        )
        self._call("run", cid)
        c = self.card(cid)
        _check(_pane(c), "ALMA_NO_PANE")
        return c

    def sync(self, cid, status, title, *, current=None):
        """The caller serializes current service snapshots. Only presentation changes here."""
        label, column = presentation(status, title)
        c = self.card(cid)
        pane = _pane(c)
        _check(pane, "ALMA_NO_PANE")
        if c.get("title") != label:
            self._call("edit", cid, "--title", label)
            c = self.card(cid)
            _check(_pane(c) == pane and c.get("title") == label, "ALMA_READBACK")
        if c["column"] != column:
            # Moving an unbound card to doing would launch a second worker.
            self._call("move", cid, column)
            c = self.card(cid)
        _check(
            _pane(c) == pane and c.get("title") == label and c["column"] == column,
            "ALMA_READBACK",
        )
        return c

    def send(self, cid, text):
        """Wake only an existing conversation. Never treat this notification as an owner reply."""
        _check(
            isinstance(text, str)
            and text.strip()
            and "\x00" not in text
            and not text.strip().startswith(
                ("通过", "批准", "确认通过", "同意通过", "退回", "调整范围", "终止")
            ),
            "ALMA_NOTICE",
        )
        c = self.card(cid)
        pane = _pane(c)
        _check(pane and c["chat"].get("status") in ("idle", "done"), "ALMA_PANE_BUSY")
        self._call("send", cid, "【系统通知，仅查询进度，禁止当作本人回复】" + text)
        after = self.card(cid)
        _check(_pane(after) == pane, "ALMA_READBACK")
        return after

    def publish(self, cid, status, db):
        self.send(
            cid,
            f"{self.project_name} 进度更新 {cid} G{status['gate']} V{status['generation']} R{status['rev']}。"
            "请现在执行 ./scripts/gex status，按结果向本人汇报，随后等待。不要执行其他命令，不可转交任何决定。",
        )

    def intake(self, project):
        """Only fresh cards or explicitly started card chats on this one board."""
        cards = self.list_cards()
        candidates = []
        for card in cards:
            cid = card["id"]
            row = project.link(cid)
            if row:
                if row["settled"] and card["column"] != "done" and card.get("chat"):
                    project.verify(card)
                    self.sync(cid, project.status(cid), row["original"])
                continue
            if card["column"] == "todo" or (
                card.get("chat") and card["column"] in ("doing", "review")
            ):
                candidates.append(card)
        for entry in sorted(
            candidates, key=lambda c: (not bool(c.get("chat")), c.get("order", 0))
        ):
            cid = entry["id"]
            card = self.card(cid)
            if card["column"] == "done":
                continue
            if card.get("chat") and not any(
                h["event"] == "started" for h in card["history"]
            ):
                continue
            marker = "材料待补（正文或 TXT/MD/PNG） | "
            name = card["title"].removeprefix(marker)
            try:
                self.prepare(dict(card, title=name))
            except (Blocked, OSError, ValueError):
                if card["title"] == name:
                    self.retitle(cid, marker + name)
                continue
            if card["title"] != name:
                self.retitle(cid, name)
            card = self.run(cid)
            project.bind(card)
            return cid
        return None

    @contextmanager
    def keep_column(self, project, cid, status):
        """Repair Alma's native end-of-turn move while a long W/R invocation is in progress."""
        row = project.link(cid)
        stop = Event()

        def align():
            while not stop.wait(8):
                try:
                    card = self.card(cid)
                    if (card.get("chat") or {}).get("paneId") != row["pane"]:
                        return
                    if card["column"] != "doing" and not stop.is_set():
                        self.sync(cid, status, row["original"])
                except (AlmaError, OSError):
                    continue

        monitor = Thread(target=align, daemon=True)
        monitor.start()
        try:
            yield
        finally:
            stop.set()
            monitor.join()
