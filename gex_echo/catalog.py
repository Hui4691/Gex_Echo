"""Service-owned, role-scoped skill metadata and on-demand SKILL.md reads.

The launcher provides gate and phase from a valid lease. Never pass the module,
index or skill directory to a child process. Return only list()/read() results.
"""

import json
import os
import re
import stat
from dataclasses import dataclass, field
from datetime import datetime, timezone
from hashlib import sha256
from pathlib import Path
from urllib.parse import urlsplit

from .flow import Blocked, digest, require
from .skills.methods import gate_method, specialties

_ROOT = Path(__file__).with_name("skills")
_WORK = {
    1: ("pm-scope",),
    2: ("pm-structure",),
    3: ("pm-interaction",),
    4: ("pm-prd", "pm-diagram", "pm-delivery"),
}
_REVIEW = {
    1: "pm-check-scope",
    2: "pm-check-structure",
    3: "pm-check-interaction",
    4: "pm-check-prd",
}
_MAX_BYTES = 65536


def _grant(gate, phase):
    if type(gate) is not int or gate not in _WORK or type(phase) is not str:
        raise ValueError("INVALID_SCOPE")
    if phase == "W":
        return _WORK[gate] + ("pm-handoff",)
    if phase in ("R1", "R2"):
        step = "pm-review-plan" if phase == "R1" else "pm-review-replay"
        return (step, _REVIEW[gate])
    raise ValueError("INVALID_SCOPE")


def _load(name=None):
    """Read a bounded regular file through trusted literal directory entries."""
    flags = os.O_RDONLY | os.O_NOFOLLOW
    try:
        parent = os.open(_ROOT, flags | os.O_DIRECTORY)
        try:
            if name is not None:
                folder = os.open(name, flags | os.O_DIRECTORY, dir_fd=parent)
            else:
                folder = parent
            try:
                fd = os.open("SKILL.md" if name else "index.json", flags | os.O_NONBLOCK, dir_fd=folder)
                with os.fdopen(fd, "rb") as stream:
                    mode = os.fstat(stream.fileno())
                    if not stat.S_ISREG(mode.st_mode) or mode.st_nlink != 1:
                        raise RuntimeError("SKILL_INTEGRITY")
                    data = stream.read(_MAX_BYTES + 1)
                    if not 0 < len(data) <= _MAX_BYTES:
                        raise RuntimeError("SKILL_INTEGRITY")
                    return data
            finally:
                if folder != parent:
                    os.close(folder)
        finally:
            os.close(parent)
    except OSError:
        raise RuntimeError("SKILL_INTEGRITY") from None


def _unique(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError("DUPLICATE_KEY")
    return obj


def _entries(names):
    try:
        index = json.loads(_load(), object_pairs_hook=_unique)
        if index["format"] != "pm-skills@1":
            raise ValueError("BAD_FORMAT")
        for name in names:
            spec = index["entries"][name]
            title, version = spec["title"], spec["version"]
            if not isinstance(title, str) or not 1 <= len(title.strip()) <= 80:
                raise ValueError("BAD_TITLE")
            if not re.fullmatch(r"[0-9a-f]{64}", version):
                raise ValueError("BAD_VERSION")
            yield (name, title, version)
    except (KeyError, TypeError, ValueError, RecursionError):
        raise RuntimeError("SKILL_INTEGRITY") from None


@dataclass(frozen=True, slots=True)
class Catalog:
    gate: int
    phase: str
    workflow: str = "v1"
    _items: tuple = field(init=False, repr=False)

    def __post_init__(self):
        names = _grant(self.gate, self.phase)
        if self.workflow == "v2":
            title, text = gate_method(self.gate, self.phase)
            items = ((names[0], title, sha256(text.encode()).hexdigest()),)
        elif self.workflow == "v1":
            items = tuple(_entries(names))
        else:
            raise ValueError("INVALID_WORKFLOW")
        object.__setattr__(self, "_items", items)

    @property
    def fingerprint(self) -> str:
        data = ("pm-skills@" + self.workflow[1:], self.gate, self.phase, self._items)
        return sha256(json.dumps(data, separators=(",", ":")).encode()).hexdigest()

    def list(self) -> list[dict]:
        return [{"id": name, "title": title, "version": version} for name, title, version in self._items]

    def read(self, id: str, version: str) -> str:
        if type(id) is not str or type(version) is not str:
            raise PermissionError("NOT_AVAILABLE")
        for name, _, pin in self._items:
            if (id, version) == (name, pin):
                data = (
                    gate_method(self.gate, self.phase)[1].encode() if self.workflow == "v2" else _load(name)
                )
                if sha256(data).hexdigest() != pin:
                    raise RuntimeError("SKILL_INTEGRITY")
                try:
                    return data.decode("utf-8")
                except UnicodeDecodeError:
                    raise RuntimeError("SKILL_INTEGRITY") from None
        raise PermissionError("NOT_AVAILABLE")


def refresh_brief(source):
    return source

_TYPES = {"constraint", "fact", "observation", "design", "history", "preference", "ui", "implementation"}
_DOCS = {".txt", ".md", ".mdx", ".rst", ".csv", ".tsv"}
_REFERENCES = _DOCS | {".pdf", ".docx", ".xlsx", ".pptx", ".png", ".jpg", ".jpeg", ".webp"}
_REPO_WIKI = re.compile(r"repo[-_.\s]*wiki", re.I)


def library_version(library):
    fields = [library[k] for k in ("project", "entries", "pack")]
    if "frame_trial" in library:
        fields.append(library["frame_trial"])
    return digest(fields)


def _excerpt(path, lines):
    """Read only a catalogued local text file and retain the authorized range."""
    from .project_files import _regular

    data = _regular(path, 2 * 1024 * 1024)
    if lines is not None:
        first, last = lines
        rows = data.splitlines()
        require(1 <= first <= last <= len(rows), "MISSING_LINES")
        data = b"\n".join(rows[first - 1 : last])
    text = data.decode("utf-8-sig")
    require(text.strip(), "EMPTY_SOURCE")
    return text


def _resource(row):
    """Classify the registered source before touching any project file."""
    path = row.get("path")
    source = row.get("source") or path
    purpose = row.get("purpose") or row.get("title") or row.get("summary")
    require(all(isinstance(s, str) and s.strip() for s in (source, purpose)), "BAD_SOURCE")
    kind = row.get("type", "fact")
    require(kind in _TYPES, "BAD_SOURCE")
    lines = row.get("lines")
    if lines is not None:
        require(
            isinstance(lines, list)
            and len(lines) == 2
            and all(type(n) is int for n in lines)
            and 1 <= lines[0] <= lines[1],
            "MISSING_LINES",
        )
    key = row.get("id") or digest([path or source, lines])[:16]
    require(isinstance(key, str) and key.strip(), "BAD_SOURCE")
    if path:
        relative = Path(path)
        require(
            not relative.is_absolute() and not {".git", ".gex", ".."}.intersection(relative.parts),
            "UNSAFE_PATH",
        )
        if relative.suffix.lower() not in _DOCS:
            kind = "implementation"
    reference = re.split(r"[#?\s]|:\d+", source, maxsplit=1)[0]
    suffix = Path(urlsplit(reference).path).suffix.lower()
    if any(_REPO_WIKI.search(label) for label in (path or "", source, purpose)) or (
        suffix not in _REFERENCES and re.fullmatch(r"\.[a-z][a-z0-9]*", suffix)
    ):
        kind = "implementation"
    return dict(row, id=key, type=kind, source=source, purpose=purpose)


def _entry(root, index, row):
    path, lines = row.get("path"), row.get("lines")
    key, kind = row["id"], row["type"]
    source, purpose = row["source"], row["purpose"]
    gates = row.get("gates", [3] if kind == "ui" else [1, 2, 3, 4])
    roles = ["W"] if kind == "preference" else row.get("roles", ["W", "R"])
    require(gates and set(gates) <= {1, 2, 3, 4} and roles and set(roles) <= {"W", "R"}, "BAD_SCOPE")
    if kind == "constraint":
        require(set(roles) == {"W", "R"}, "BAD_SCOPE")
    status = row.get("status", "valid")
    require(status in {"valid", "expired", "pending"}, "BAD_SOURCE")
    item = dict(id=key, title=purpose, type=kind, source=source, gates=gates, roles=roles, status=status)
    if kind in {"observation", "implementation"}:
        item["environment"] = row.get("environment") or ("本地文件" if path else "待核")
    if kind == "implementation":
        item["deployment"] = row.get("deployment") or "待核"
    modified = index.stat().st_mtime
    content = {k: row[k] for k in ("summary", "detail", "evidence") if row.get(k)}
    if path:
        if kind == "implementation":
            # A file grant covers that excerpt only, never supplemental inline material.
            content = {}
        item["path"] = path
        if lines:
            item["lines"] = lines
        try:
            file = root / path
            content["evidence"] = _excerpt(file, lines)
            modified = file.stat().st_mtime
        except (OSError, UnicodeError, Blocked) as error:
            if isinstance(error, Blocked) and str(error) == "UNSAFE_PATH":
                raise
            item.update(status="pending", gap="无法读取指定文件或行号")
    if not content:
        item.setdefault("gap", "待补授权摘录")
        if item["status"] == "valid":
            item["status"] = "pending"
    stamp = datetime.fromtimestamp(modified, timezone.utc)
    item["date"] = row.get("date") or stamp.date().isoformat()
    item["modified"] = stamp.isoformat()
    item["content_hash"] = digest(content)
    item["version"] = row.get("version") or item["content_hash"]
    if kind == "implementation":
        item["classification"] = "当前实现事实，非产品设计约束"
        item["code_version"] = row.get("code_version") or item["version"]
    if item["status"] == "valid":
        content.setdefault("summary", purpose)
        item.update(content)
    return item


def snapshot(root, project, *, implementation=(), frame_trial=False, previous=None):
    """Bind the project catalog, approved code excerpts and methods at intake."""
    from .project_files import _regular

    root = Path(root).resolve()
    index = root / ".gex" / "knowledge.json"
    require(isinstance(implementation, (tuple, list, set)), "BAD_SCOPE")
    grants = set(implementation)
    require(all(isinstance(token, str) and token.strip() for token in grants), "BAD_SCOPE")
    entries, granted, selected = {}, set(), {}
    if index.exists():
        raw = json.loads(_regular(index, 2 * 1024 * 1024), object_pairs_hook=_unique)
        require(raw.get("project", project) == project, "WRONG_PROJECT")
        if previous:
            require(previous["project"] == project, "WRONG_PROJECT")
        for row in map(_resource, raw["entries"]):
            key = row["id"]
            require(key not in selected, "DUPLICATE_RESOURCE")
            if row["type"] == "implementation":
                matches = grants.intersection((key, row.get("path")))
                if not matches:
                    continue
                require(granted.isdisjoint(matches), "AMBIGUOUS_IMPLEMENTATION")
                granted.update(matches)
            selected[key] = row
    require(grants == granted, "MISSING_IMPLEMENTATION")
    for key, row in selected.items():
        item = _entry(root, index, row)
        old = previous and previous["entries"].get(key)
        if old and old.get("content_hash") and old["content_hash"] != item["content_hash"]:
            item["changed_from"] = old["content_hash"]
        entries[key] = item
    library = dict(project=project, entries=entries, pack=specialties(project), frame_trial=frame_trial)
    return dict(library, version=library_version(library))
