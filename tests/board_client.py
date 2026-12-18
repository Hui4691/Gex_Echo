"""Temporary command-line simulators. No network or user credentials."""
import json
import os
import sys
from pathlib import Path
from uuid import uuid4

home = Path.home()
db = home / "remote.json"
state = json.loads(db.read_bytes())
card = state["card"]
args = sys.argv[1:]


def value(key):
    return args[args.index("--" + key) + 1]


def alma():
    assert args[0] == "board"
    board = state["board"]
    if args[1] == "show":
        return dict(board=board, cards=[card])
    if args[1] == "card":
        return dict(board=board, card=card)
    assert args[2] == card["id"]
    if args[1] == "run":
        card.update(chat=dict(paneId="pane", status="idle"), history=[dict(event="started")])
    elif args[1] == "edit":
        card.update(title=value("title"))
    elif args[1] == "move":
        card.update(column=args[3])
    elif args[1] == "send":
        assert args[3].startswith("【系统通知")
        state["sent"].append(args[3])
    else:
        raise AssertionError(args)
    return {}


def multica():
    native = "MULTICA_TOKEN" in os.environ
    if native:
        assert os.environ["MULTICA_TOKEN"] == "fixture"
        op = args
    else:
        assert value("workspace-id") == card["workspace_id"]
        assert value("profile") == "local"
        assert value("server-url") == "http://127.0.0.1:3432"
        assert "MULTICA_OTHER" not in os.environ
        op = args[6:]
    if op[:2] == ["project", "get"]:
        return state["board"]
    if op[:3] == ["user", "profile", "get"]:
        return dict(id=state["login"])
    if op[:2] == ["issue", "get"]:
        assert op[2] == card["id"]
        return card
    if op[:2] == ["issue", "runs"]:
        return []
    if op[:2] == ["issue", "list"]:
        return dict(issues=[card], has_more=False)
    if op[:2] == ["issue", "update"]:
        assert "--no-start" in args
        card.update(title=value("title"))
        if "--status" in args:
            card.update(status=value("status"))
        return card
    if op[:3] == ["issue", "comment", "list"]:
        return state["comments"]
    if op[:2] == ["attachment", "download"]:
        path = Path(value("output-dir")) / "payload"
        assert path.parent.resolve().is_relative_to(home)
        payload = bytes.fromhex(state["blobs"][op[2]])
        if state.get("corrupt"):
            payload = bytes([payload[0] ^ 1]) + payload[1:]
        path.write_bytes(payload)
        return {}
    if op[:3] == ["issue", "comment", "add"]:
        key = value("idempotency-key")
        if key in state["sent"]:
            return dict(id=state["sent"][key])
        cid = state["sent"][key] = str(uuid4())
        at = f"2025-01-01T00:{len(state['sent']):02}:00+00:00"
        files = []
        actor = card["assignee_id"] if native else state["login"]
        for i, arg in enumerate(args):
            if arg == "--attachment":
                path = Path(args[i + 1])
                uid = str(uuid4())
                state["blobs"][uid] = path.read_bytes().hex()
                files.append(dict(filename=path.name, size_bytes=path.stat().st_size, id=uid, comment_id=cid,
                    uploader_id=actor, issue_id=card["id"], workspace_id=card["workspace_id"]))
        state["comments"].append(dict(id=cid, issue_id=card["id"], author_id=actor, type="comment",
            author_type="agent" if native else "member", revision=1, created_at=at, updated_at=at,
            content=sys.stdin.read(), attachments=files, parent_id=value("parent") if "--parent" in args else None))
        return dict(id=cid)
    raise AssertionError(args)


out = alma() if args[0] == "board" else multica()
if json.loads(db.read_bytes()) != state:
    db.write_text(json.dumps(state))
print(json.dumps(out))
