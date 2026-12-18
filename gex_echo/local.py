"""Explicit, foreground operation for a single project. No daemon or board credentials."""

import argparse
import fcntl
import json
import os
import secrets
import shlex
import sqlite3
import sys
from contextlib import closing
from pathlib import Path

from . import config, flow
from .board import ACTOR, END, Project
from .channel import Channel, ChannelError, plain_title
from .flow import Blocked, require
from .project_files import (
    MAX_SOURCE, PROGRESS, STATES, _regular, approval_lines, approval_scope, brief, deliver,
)


class Local(Channel):
    kind = "local"
    board_id = "local"
    prefix = "local_"
    plain_title = staticmethod(plain_title)

    def card(self, cid):
        require(self.owns(cid), "WRONG_CHANNEL")
        return {"id": cid, "chat": {"paneId": cid, "status": "idle"}}

    def prepare(self, card):
        return brief(card, project_name=self.project_name)

    def sync(self, cid, status, title, *, current=None):
        return self.card(cid)


def initialize(root, name, output, *, workflow="v1", review_count=4):
    root.mkdir(mode=0o700, parents=True, exist_ok=True)
    folder = root / ".gex"
    obj = dict(
        project=dict(
            root="..", name=name or root.name, key=secrets.token_hex(16), output=output
        ),
        channels={"local": {}},
    )
    if workflow == "v2":
        obj.update(workflow=workflow, review_count=review_count)
    else:
        require(review_count == 4, "V2_REQUIRED")
    require(not folder.is_symlink() and not folder.exists(), "ALREADY_INITIALIZED")
    config.settings(dict(obj, project=dict(obj["project"], root=str(root))), root)
    folder.mkdir(mode=0o700)
    (folder / ".gitignore").write_text("*\n")
    path = folder / "project.json"
    with path.open("x") as f:
        json.dump(obj, f, ensure_ascii=False, indent=2)
        f.write("\n")
    return path


def execute(p, args, runtime=None):
    """Run at most one gate per request. Never interpret the brief or an old revision as approval."""
    channel = p.board
    require(channel.kind == "local" and len(p.boards) == 1, "LOCAL_ONLY")
    active = p.active()
    if args.action == "new":
        require(not active, "ACTIVE_TASK")
        text = args.body
        if args.file:
            text = _regular(args.file.absolute(), MAX_SOURCE).decode("utf-8-sig")
        cid = channel.prefix + secrets.token_hex(8)
        p.bind(
            dict(channel.card(cid), title=args.title, body=text),
            frame_trial=getattr(args, "frame_trial", False),
            implementation=getattr(args, "implementation", ()),
            trial_g2=getattr(args, "trial_g2", False),
            revision=getattr(args, "revision", False),
        )
    else:
        row = (
            active
            or p.db.execute(
                "SELECT * FROM board_link ORDER BY rowid DESC LIMIT 1"
            ).fetchone()
        )
        if not row:
            require(args.action == "status", "NO_TASK")
            return {"state": "IDLE", "project": channel.project_name}
        cid = row["card"]
        if args.action in ("amend", "restore", "revoke", "classify"):
            cid = args.card
            change(p, args)
        if args.action == "reply":
            if not active:
                active = next((r for r in p.deferred() if r["card"] == args.card), None)
                if active:
                    cid = active["card"]
            require(args.card == cid and active, "WRONG_CARD")
            st = p.status(cid)
            require(st["rev"] == args.rev, "STALE")
            text = args.text.strip()
            command = "reply"
            if text == "重试":
                command = "retry"
            elif text.startswith(("补充：", "补充:")):
                command, text = "answer", text[3:].strip()
                require(text, "EMPTY_ANSWER")
            if st["state"] == "HUMAN":
                # Verify the bytes the user read still match this exact revision.
                deliver(p.s, ACTOR, st, p.output, active["original"], cid)
            p.submit(channel.card(cid), st["generation"], args.rev, command, text)
    if args.action in ("run", "reply"):
        while (before := p.status(cid))["state"] in flow.PHASE:
            p.tick(runtime)
            require(p.status(cid)["rev"] != before["rev"], "NO_PROGRESS")
    result = p.present(cid)
    if result["state"] in END and p.active():
        p.present(cid)  # settle after the final delivery receipt, also after restart
    return p.describe(channel.card(cid))


def change(p, args):
    with p.exclusive("project.lock"), flow.tx(p.db):
        active = p.active()
        require(active is None or active["card"] == args.card, "ACTIVE_TASK")
        row = p.link(args.card)
        require(row is not None, "WRONG_CARD")
        st = p.status(args.card)
        require(args.rev == st["rev"], "STALE")
        command, fields = {
            "amend": ("reopen_content", ("kind", "items", "reason")),
            "restore": ("reject_change", ("reason",)),
            "revoke": ("revoke_memory", ("memory_version", "reason")),
            "classify": ("classify_memory", ("memory_version", "object", "meaning")),
        }[args.action]
        params = {key: getattr(args, key) for key in fields}
        p.s.call(
            ACTOR,
            command,
            dict(
                task_id=st["task_id"],
                generation=st["generation"],
                rev=args.rev,
                request_id=flow.digest([command, args.card, args.rev, params]),
                **params,
            ),
        )
        if args.action == "amend":
            p.db.execute("UPDATE board_link SET settled=0 WHERE card=?", (args.card,))


def terminal_summary(status):
    """Interactive v2 output. Pipes retain the full machine-readable status."""
    state = status["state"]
    stage = approval_scope(status) if state == "HUMAN" else f"G{status['gate']}"
    lines = [f"{stage} · V{status['generation']} R{status['rev']} · {STATES.get(state, state)}"]
    if state == "HUMAN":
        lines.extend(approval_lines(status, str))
    elif state == "DEFERRED":
        lines.extend(
            [
                status["detail"],
                f"恢复请使用 gex reply {status['card']} {status['rev']} '恢复：条件已满足'",
            ]
        )
    elif state == "CLOSED":
        lines.append(str(Path(status["folder"]) / f"四关交付-V{status['generation']}.zip"))
    else:
        lines.extend(str(status[k]) for k in ("question", "feedback", "detail") if status.get(k))
    if (
        state in ("HUMAN", "NEEDS_INPUT", "ARBITRATION")
        and status["gate"] > 1
        and status.get("workflow") == "v2"
    ):
        lines.append("更正前关请回复「更正G1：具体变化」，将 G1 换成最早受影响的关卡。")
    return "\n".join(lines)


def cli(argv):
    parser = argparse.ArgumentParser(
        prog="gex", description="独立四关 · 在项目目录运行"
    )
    parser.add_argument(
        "--project", type=Path, default=Path.cwd(), help="本地项目根目录"
    )
    sub = parser.add_subparsers(dest="action", required=True)
    init = sub.add_parser("init", help="初始化独立项目")
    init.add_argument("--name")
    init.add_argument("--workflow", choices=("v1", "v2"), default="v2")
    init.add_argument("--reviews", type=int, choices=(1, 2, 4), default=4)
    init.add_argument("--output", default="deliveries")
    new = sub.add_parser("new", help="登记一条需求，尚不调用模型")
    new.add_argument("title")
    new.add_argument(
        "--frame-trial", action="store_true", help="试验先提交问题框架再读旧设计"
    )
    new.add_argument(
        "--implementation",
        action="append",
        default=[],
        metavar="ID",
        help="本单授权读取的实现摘录",
    )
    new.add_argument("--trial-g2", action="store_true", help="独立试验，第二关结束")
    new.add_argument("--revision", action="store_true", help="对照原稿局部修订")
    body = new.add_mutually_exclusive_group()
    body.add_argument("--body", default="")
    body.add_argument("--file", type=Path, help="UTF-8 需求正文")
    sub.add_parser("run", help="推进到下一次需要本人操作的位置")
    sub.add_parser("status", help="查看当前或最近一单")
    reply = sub.add_parser("reply", help="回复指定任务和修订号，继续执行")
    reply.add_argument("card")
    reply.add_argument("rev", type=int)
    reply.add_argument("text")
    for name, title in (
        ("amend", "按内容重审"),
        ("restore", "撤销本次修订"),
        ("revoke", "撤销跨单复用"),
        ("classify", "为旧决定确定业务含义"),
    ):
        action = sub.add_parser(name, help=title)
        action.add_argument("card")
        action.add_argument("rev", type=int)
        if name in ("revoke", "classify"):
            action.add_argument("memory_version", type=int)
        if name == "amend":
            action.add_argument(
                "kind", choices=("goal", "scope", "permission", "rule", "path", "copy")
            )
            action.add_argument("items", nargs="+")
        if name == "classify":
            action.add_argument("object")
            action.add_argument("meaning")
        else:
            action.add_argument("reason")
    args = parser.parse_args(argv)
    root = args.project.resolve()
    if args.action == "init":
        print(
            initialize(
                root,
                args.name,
                args.output,
                workflow=args.workflow,
                review_count=args.reviews,
            )
        )
        return
    path = root / ".gex/project.json"
    require(path.is_file() and path.resolve() == path, "请先在项目目录运行 gex init")
    obj = config.read(path)
    require(
        isinstance(obj["project"], dict)
        and config.channels(obj) == {"local": {}}
        and config.settings(obj, path.parent).root == root,
        "LOCAL_ONLY",
    )
    with (path.parent / "watch.lock").open("a") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise Blocked("PROJECT_BUSY") from None
        with closing(Project(path)) as p:
            data = execute(p, args)
    if sys.stdout.isatty() and data.get("workflow") == "v2":
        print(terminal_summary(data))
    else:
        print(json.dumps(data, indent=2, ensure_ascii=False))
    cmd = "gex" if root == Path.cwd() else f"gex --project {shlex.quote(str(root))}"
    if data["state"] in flow.PHASE:
        print(f"下一步运行 {cmd} run", file=sys.stderr)
    elif data["state"] not in END | {"IDLE"}:
        print(f"查看 {Path(data['folder']) / PROGRESS}", file=sys.stderr)
        hint = "补充：具体内容" if data["state"] == "NEEDS_INPUT" else "你的回复"
        print(f"回复格式  {cmd} reply {data['card']} {data['rev']} '{hint}'", file=sys.stderr)


def main(argv):
    os.umask(0o077)
    try:
        cli(argv)
    except (Blocked, ChannelError, OSError, KeyError, ValueError, sqlite3.Error) as exc:
        print(f"Gex Echo · {exc}", file=sys.stderr)
        return 1
    return 0
