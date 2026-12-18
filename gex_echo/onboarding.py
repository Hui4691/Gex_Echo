"""Explicit preview and create-only onboarding. No discovery of other agents' files."""

import argparse
import json
import os
import re
import sys
import tempfile
from pathlib import Path

from . import config
from .catalog import _resource
from .documents import decode, encode, sha
from .flow import Blocked, require
from .project_files import _regular

LIMIT = 64 * 1024
SECRET = re.compile(
    r"(?i)(?:https?://\S*[?@]|-----BEGIN .*PRIVATE KEY|\bBearer\s+\S+|"
    r"\b(?:password|api[_ -]?key|token|secret|cookie|authorization)\s*[:=]|"
    r"(?:sk-|gh[pousr]_)[\w-]{16,}|[\w.+-]+@[\w.-]+\.\w+|\b1[3-9]\d{9}\b)"
)


def personal_path():
    return Path.home() / ".config/gex-echo-community/personal.json"


def entries(rows, personal):
    require(isinstance(rows, list) and rows, "EMPTY_MEMORY")
    seen = set()
    for row in rows:
        keys = {"summary", "source"} if personal else {"id", "type", "source", "summary"}
        require(isinstance(row, dict) and row.keys() == keys, "MEMORY_FIELDS")
        require(
            all(isinstance(v, str) and v.strip() and not SECRET.search(v) for v in row.values()),
            "UNSAFE_OR_EMPTY_MEMORY",
        )
        if not personal:
            require(
                row["type"] in ("fact", "constraint") and _resource(row)["type"] == row["type"],
                "BAD_SOURCE",
            )
        key = row["summary"] if personal else row["id"]
        require(key not in seen, "DUPLICATE_RESOURCE")
        seen.add(key)
    return rows


def preferences():
    path = personal_path()
    if not path.exists() and not path.is_symlink():
        return []
    require(
        path.resolve() == path
        and path.stat().st_uid == os.getuid()
        and not path.stat().st_mode & 0o077,
        "UNSAFE_MEMORY",
    )
    obj = decode(_regular(path, LIMIT))
    require(isinstance(obj, dict) and obj.keys() == {"preferences"}, "BAD_PERSONAL_MEMORY")
    return [item["summary"] for item in entries(obj["preferences"], True)]


def plan(kind, root, rows):
    personal = kind == "personal"
    entries(rows, personal)
    if personal:
        target = personal_path()
        data = {"preferences": rows}
    else:
        target = root / ".gex" / "knowledge.json"
        cfg = target.with_name("project.json")
        require(cfg.is_file() and cfg.resolve() == cfg, "RUN_GEX_INIT_FIRST")
        obj = config.read(cfg)
        settings = config.settings(obj, cfg.parent)
        require(settings.root == root and obj.get("workflow") == "v2", "WRONG_PROJECT")
        data = {"project": settings.scope, "entries": rows}
    require(target.resolve() == target and not target.is_symlink(), "UNSAFE_PATH")
    require(not target.exists(), "MEMORY_ALREADY_EXISTS")
    require(len(encode(data)) <= LIMIT, "MEMORY_TOO_LARGE")
    return {"path": str(target), "content": data}


def create(draft, confirmation):
    require(confirmation == sha(encode(draft)), "PREVIEW_CHANGED")
    path = Path(draft["path"])
    path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    require(path.resolve() == path and not path.is_symlink(), "UNSAFE_PATH")
    with tempfile.TemporaryDirectory(dir=path.parent) as tmp:
        staged = Path(tmp) / "memory"
        with staged.open("xb") as f:
            f.write(encode(draft["content"]))
            os.fchmod(f.fileno(), 0o600)
        os.link(staged, path, follow_symlinks=False)
    require(_regular(path, LIMIT) == encode(draft["content"]), "READBACK_MISMATCH")


def main(args):
    parser = argparse.ArgumentParser(
        prog="gex memory", description="从标准输入读取 JSON 数组，默认仅预览。"
    )
    parser.add_argument("kind", choices=("personal", "project"))
    parser.add_argument("--confirm", help="用户确认后的预览摘要")
    opt = parser.parse_args(args)
    try:
        raw = sys.stdin.buffer.read(LIMIT + 1)
        require(len(raw) <= LIMIT, "MEMORY_TOO_LARGE")
        draft = plan(opt.kind, Path.cwd().resolve(), decode(raw))
        if opt.confirm:
            create(draft, opt.confirm)
            print("已写入并核对", draft["path"])
        else:
            print(
                json.dumps(
                    dict(draft, confirmation=sha(encode(draft))), ensure_ascii=False, indent=2
                )
            )
        return 0
    except (Blocked, OSError, ValueError, KeyError, TypeError, RecursionError) as error:
        print(
            str(error) if isinstance(error, Blocked) else "MEMORY_INPUT_OR_PATH_ERROR",
            file=sys.stderr,
        )
        return 1
