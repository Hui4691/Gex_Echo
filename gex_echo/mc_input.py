"""Snapshot only the direct, member-uploaded files of one Multica issue."""

import re
import tempfile
from pathlib import Path

from .documents import sha
from .flow import Blocked, require
from .project_files import MAX_IMAGES, MAX_SOURCE, _regular, brief

_UUID = re.compile(r"[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}")
_REFERENCE = re.compile(r"/api/attachments/([^/?#\s)]*)")
_LIMITS = {".txt": MAX_SOURCE, ".md": MAX_SOURCE, ".png": 5 * 1024 * 1024}


def _check(card, item):
    require(isinstance(item, dict), "ATTACHMENT_SCOPE")
    aid = item.get("id")
    require(isinstance(aid, str) and _UUID.fullmatch(aid), "ATTACHMENT_ID")
    for key in ("issue_id", "workspace_id", "creator_id"):
        value = card.get(key)
        field = "uploader_id" if key == "creator_id" else key
        require(
            isinstance(value, str)
            and _UUID.fullmatch(value)
            and item.get(field) == value,
            "ATTACHMENT_SCOPE",
        )
    require(
        item.get("uploader_type") == "member"
        and not any(
            item.get(k)
            for k in ("comment_id", "chat_message_id", "chat_session_id", "deleted_at")
        ),
        "ATTACHMENT_SCOPE",
    )
    name = item.get("filename")
    require(
        isinstance(name, str)
        and not name.startswith(".")
        and name == name.strip()
        and not re.search(r"[/\\:\x00-\x1f\x7f]", name)
        and len(name.encode()) <= 255,
        "ATTACHMENT_PATH",
    )
    ext, size = Path(name).suffix.lower(), item.get("size_bytes")
    require(ext in _LIMITS, "ATTACHMENT_TYPE")
    require(type(size) is int and 0 < size <= _LIMITS[ext], "FILE_SIZE")
    return aid, ext, size


def prepare(card, download, *, project_name="Gex Echo"):
    """Download by verified UUID only. Text, filenames and URLs never select a target."""
    items = card.get("attachments")
    if items is None:
        items = []
    require(isinstance(items, list) and len(items) <= 12, "ATTACHMENT_COUNT")
    seen = set()
    images = total = 0
    for item in items:
        aid, ext, size = _check(card, item)
        require(aid not in seen, "DUPLICATE_ATTACHMENT")
        seen.add(aid)
        if ext == ".png":
            images += 1
            total += size
            require(images <= 4 and total <= MAX_IMAGES, "IMAGE_LIMIT")
    body = card.get("body")
    if isinstance(body, str):
        require(set(_REFERENCE.findall(body)) <= seen, "ATTACHMENT_UNAVAILABLE")

    def load(_, item):
        # A separate private directory per file also permits duplicate display names.
        with tempfile.TemporaryDirectory(prefix="pm-input-") as tmp:
            target = Path(tmp) / "payload"
            download(item["id"], target)
            try:
                require(target.lstat().st_nlink == 1, "UNSAFE_PATH")
                data = _regular(target, item["size_bytes"])
            except (OSError, RuntimeError):
                raise Blocked("ATTACHMENT_UNAVAILABLE") from None
            require(len(data) == item["size_bytes"], "ATTACHMENT_CHANGED")
            if item.get("sha256") is not None:
                require(item["sha256"] == sha(data), "ATTACHMENT_CHANGED")
            return Path(item["filename"]), data

    return brief(dict(card, attachments=items), loader=load, project_name=project_name)
