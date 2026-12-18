"""Project text and explicit attachments in, read-only ledger snapshots out."""

import html
import os
import re
import stat
import tempfile
from pathlib import Path

from . import delivery, flow
from .channel import gate_name
from .documents import decode, encode, sha
from .flow import Blocked, require
from .runtime import RuntimeBlocked, images
from .service import ident

MAX_SOURCE = 128 * 1024
MAX_IMAGES = 8 * 1024 * 1024  # reserve 1 MiB for the review screenshot
PROGRESS = "进度与决策.md"
STATES = {
    "WORK": "工作中",
    "PLAN": "独立列验收计划",
    "REVIEW": "独立验收中",
    "HUMAN": "待本人确认",
    "DEFERRED": "已暂缓",
    "NEEDS_INPUT": "待补充",
    "ARBITRATION": "待本人裁决",
    "TRIAL_ENDED": "试验结束，未正式交付",
    "CANCELLED": "已终止",
    "CLOSED": "已结单",
}


def _regular(path, limit):
    """Bounded local reads only. Reject links, devices and FIFOs."""
    require(path.absolute() == path.resolve(strict=True), "UNSAFE_PATH")
    with os.fdopen(
        os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), "rb"
    ) as fp:
        info = os.fstat(fp.fileno())
        require(
            stat.S_ISREG(info.st_mode) and info.st_uid == os.getuid(), "UNSAFE_PATH"
        )
        data = fp.read(limit + 1)
        require(0 < len(data) <= limit and len(data) == info.st_size, "FILE_SIZE")
        return data


def brief(card, *, loader=None, project_name="Gex Echo"):
    """Use the original card fields only. Never dereference references found in text."""
    title, body = card.get("title", ""), card.get("body")
    if body is None:
        body = ""
    require(isinstance(title, str) and isinstance(body, str), "CARD_TEXT")
    title, body = title.strip(), body.strip()
    text = "\n".join(x for x in (title, body) if x)
    require(text and "\x00" not in text, "CARD_TEXT")
    require(len(text.encode()) <= MAX_SOURCE, "SOURCE_TOO_LARGE")
    attachments = card.get("attachments", [])
    require(
        isinstance(attachments, list) and len(attachments) <= 12, "ATTACHMENT_COUNT"
    )
    entries = {"row1": text}
    pngs = []
    require(not attachments or loader is not None, "ATTACHMENT_LOADER")
    for item in attachments:
        path, data = loader(card, item)
        if path.suffix.lower() == ".png":
            pngs.append(data)
            require(len(pngs) <= 4 and sum(map(len, pngs)) <= MAX_IMAGES, "IMAGE_LIMIT")
            entries["row1"] += f"\n附图 {len(pngs)} · {path.name}"
        else:
            try:
                extra = data.decode("utf-8-sig")
            except UnicodeError:
                raise Blocked("ATTACHMENT_UTF8") from None
            require(extra.strip() and "\x00" not in extra, "ATTACHMENT_TEXT")
            entries[f"row{len(entries) + 1}"] = f"附件 · {path.name}\n{extra}"
    try:
        digests = images.manifest(tuple(pngs))
    except RuntimeBlocked:
        raise Blocked("INVALID_PNG") from None
    scope = project_name + " / " + (title or body).splitlines()[0][:100]
    if any(re.search(r"https?://", row, re.I) for row in entries.values()):
        scope += "（只收到卡片与附件，链接内容未读取，缺少依据请先澄清）"
        require(
            attachments or not re.fullmatch(r"https?://\S+", body or title, re.I),
            "LINK_TEXT_REQUIRED",
        )
    source = dict(
        scope=scope,
        entries=entries,
        media=[
            dict(row=1, size=len(data), sha256=digest)
            for digest, data in zip(digests, pngs)
        ],
    )
    require(len(encode(source)) <= MAX_SOURCE, "SOURCE_TOO_LARGE")
    return source, dict(zip(digests, pngs))


def _directory(path):
    require(path.resolve() == path.absolute(), "UNSAFE_PATH")
    path.mkdir(mode=0o700, parents=True, exist_ok=True)
    require(
        path.resolve(strict=True) == path.absolute() and path.is_dir(), "UNSAFE_PATH"
    )
    return path


def _immutable(path, data):
    """Publish complete files only, with no replace even on a retry."""
    require(not path.is_symlink(), "UNSAFE_PATH")
    if not path.exists():
        with tempfile.TemporaryDirectory(dir=path.parent) as tmp:
            staged = Path(tmp, "new")
            staged.write_bytes(data)
            staged.chmod(0o600)
            os.link(staged, path, follow_symlinks=False)
    require(_regular(path, len(data)) == data, "OUTPUT_CONFLICT")


def _folder(root, title, card_id, task_id):
    require(re.fullmatch(r"[A-Za-z0-9_-]{1,128}", card_id), "BAD_CARD_ID")
    stem = re.sub(r'[/\\:*?"<>|\x00-\x1f]+', "-", title).strip(" .")[:36] or "需求"
    suffix = f" [{card_id}]"
    stem = stem.encode()[: 255 - len(suffix)].decode(errors="ignore")
    matches = [item for item in root.iterdir() if item.name.endswith(suffix)]
    require(len(matches) <= 1, "OUTPUT_CONFLICT")
    path = matches[0] if matches else root / (stem + suffix)
    marker = path / ".pm-task"
    if matches:
        require(
            path.is_dir() and not path.is_symlink() and marker.is_file(),
            "OUTPUT_CONFLICT",
        )
    else:
        path.mkdir(mode=0o700)
    _immutable(marker, encode([card_id, task_id]))
    return path


def _progress(path, task, rev, lines):
    """The only mutable file is stamped. Do not overwrite a hand-edited report."""
    body = ("\n\n".join(lines) + "\n").encode()
    header = f"<!-- pm {task} {rev} {sha(body)} -->\n".encode()
    target = path / PROGRESS
    if not target.exists():
        _immutable(target, header + body)
        return
    current = _regular(target, delivery.MAX_BYTES)
    if current == header + body:
        return
    label, _, previous = current.partition(b"\n")
    valid = re.fullmatch(rb"<!-- pm ([a-z0-9]+) ([0-9]+) ([a-f0-9]{64}) -->", label)
    require(
        valid and valid[1] == task.encode() and valid[3] == sha(previous).encode(),
        "OUTPUT_CONFLICT",
    )
    require(int(valid[2]) < rev, "STALE_PROGRESS")
    with tempfile.TemporaryDirectory(dir=path) as temp:
        tmp = Path(temp, "index")
        tmp.write_bytes(header + body)
        tmp.chmod(0o600)
        os.replace(tmp, target)


def _rows(service, actor, status, folder, lines):
    task = status["task_id"]
    for row in service.call(actor, "read_manifest", {"task_id": task}):
        gate, gen = row["gate"], row["generation"]
        original = service.call(
            actor,
            "read_artifact",
            dict(task_id=task, generation=gen, candidate=row["candidate"]),
        )
        require(flow.digest(original) == row["candidate"], "ARTIFACT_CHANGED")
        version = _directory(folder / f"G{gate}-V{gen}")
        links = []
        for name, content in sorted(original["files"].items()):
            delivery._member(gate, name)
            _immutable(version / name, content.encode())
            links.append(f"[{name}]({version.name}/{name})")
        approved = bool(row["packet"])
        stage = "本人已确认" if approved else "待本人确认"
        if status.get("trial_g2"):
            stage = "试验已核对" if approved else "试验待核对"
        if status.get("workflow") == "v2" and not status.get("_legacy_progress"):
            caption = f"G{gate} {gate_name(status, gate)} · V{gen}"
            if approved:
                caption += f" · {stage}"
            elif status["state"] != "HUMAN":
                caption += " · 待合并确认"
            if not approved and status.get("review_gates") == [gate]:
                lines.append(" · ".join(links))
            else:
                lines.append(caption + "　" + " · ".join(links))
            if not approved:
                # Use the pending group's decision IDs once, including G1.D1 / G2.D1.
                continue
        else:
            lines.extend(
                [
                    f"## 第 {gate} 关 · {gate_name(status, gate)} · V{gen} · {stage}",
                    " · ".join(links),
                    html.escape(original["summary"]),
                    "独立验收意见　" + html.escape(row["review"]),
                ]
            )
        attempt = service.one(
            "SELECT body FROM attempt WHERE task=? AND gen=?", task, gen
        )
        changes = decode(attempt[0])["W"]["changes"]
        shared = {
            r[0]
            for r in service.db.execute(
                """SELECT m.k FROM published_memory p JOIN memory m USING(version)
                   LEFT JOIN memory_carry c USING(version)
                   WHERE m.task=? AND coalesce(c.gen,m.gen)=?""",
                (task, gen),
            )
        }
        for key, content in changes.items():
            scope = "跨单复用" if key in shared else ("本单" if approved else "拟签")
            lines.append(f"- {html.escape(key)}（{scope}）{html.escape(content)}")


def approval_scope(status):
    gates = status.get("review_gates") or [status["gate"]]
    scope = "、".join(f"G{gate}" for gate in gates)
    return scope if len(gates) > 1 else scope + " " + gate_name(status, gates[0])


def approval_lines(status, escape, reply="回复"):
    """Keep pending choices identical in the progress file and the notification."""
    lines = []
    reusable = None
    for key, value in status["changes"].items():
        # A qualified decision ID must round-trip through the reply parser.
        label = key if re.fullmatch(r"G[1-4]\.[a-zA-Z0-9-]+", key) else escape(key)
        change = status.get("reuse", {}).get(key)
        decision = escape(value)
        if change and change["current"][0]:
            version, previous = change["current"]
            decision = f"现有 V{version} {escape(previous)} → {decision}（涉及 {change['dependents']} 单）"
        if change and change["business_key"] and reusable is None:
            reusable = label
        lines.append(f"- {label}　{decision}")
    action = f"请核对文件，{reply}「通过」或「退回：修改意见」。"
    if status.get("disposition") in ("stop", "defer"):
        label = {"stop": "不做", "defer": "暂缓"}[status["disposition"]]
        return [
            *lines,
            f"建议{label}。{reply}「通过」认可此结论，或「退回：修改意见」。也可明确回复「暂缓：恢复条件」或「终止：原因」。",
        ]
    if status.get("disposition") == "proceed":
        action += "也可回复「暂缓：恢复条件」或「终止：原因」。"
    if reusable and not status.get("trial_g2"):
        action += f"默认仅本单生效。跨单复用请注明编号，如「通过，复用 {reusable}」。"
    return [*lines, action]


def visible_feedback(status):
    """Earlier rejection reasons are historical once a revised draft passes review."""
    reason = status.get("feedback")
    if status["state"] in ("HUMAN", "CLOSED") or not reason:
        return None
    if status["state"] in ("PLAN", "REVIEW"):
        return "上一版退回原因（本版已通过预检）　" + str(reason)
    return reason


def deliver(service, actor, status, output_root, title, card_id):
    """Render the current ledger revision. Never infer an approval from board state."""
    task = ident(status["task_id"])
    with flow.tx(service.db):
        current = service.call(actor, "lookup", {"external_id": card_id})
        require(
            all(
                current[k] == status[k]
                for k in ("task_id", "generation", "rev", "state")
            ),
            "REVISION_CHANGED",
        )
        folder = _folder(_directory(Path(output_root).absolute()), title, card_id, task)
        gate, gen, state = current["gate"], current["generation"], current["state"]
        heading = STATES.get(state, f"已暂停 · {state}")
        if state == "WORK" and current["revisions"]:
            heading = "退回修改"
        modern = current["workflow"] == "v2"
        revision = f" R{current['rev']}" if modern else ""
        stage = f"第 {gate} 关 · {gate_name(current, gate)}"
        if modern and state == "HUMAN":
            stage = approval_scope(current)
        lines = [
            f"# {html.escape(folder.name)}",
            f"{stage} · V{gen}{revision} · {heading}",
        ]
        if modern and state == "HUMAN":
            lines.extend(approval_lines(current, html.escape))
        if modern and state == "DEFERRED":
            lines.append("条件满足后回复「恢复：具体变化」，重新分析。")
        current["feedback"] = visible_feedback(current)
        for key in ("question", "feedback", "detail"):
            if current.get(key):
                lines.append(html.escape(str(current[key])))
        _rows(service, actor, current, folder, lines)
        if state == "CLOSED":
            name = f"四关交付-V{gen}.zip"
            archive = folder / name
            with tempfile.TemporaryDirectory(dir=folder) as tmp:
                staged = Path(tmp) / name
                summary = delivery.export(service, actor, task, staged)
                _immutable(archive, staged.read_bytes())
            digest = summary["archive_sha256"]
            require(delivery.verify(archive, digest) == summary, "READBACK_MISMATCH")
            lines.extend([f"[正式交付包]({name})", f"SHA-256 `{digest}`"])
        try:
            _progress(folder, task, current["rev"], lines)
        except flow.Blocked as exc:
            # Verify the exact old rendering, including every link and owner choice.
            if str(exc) != "STALE_PROGRESS" or not modern or state != "HUMAN":
                raise
            old = [
                lines[0],
                f"第 {gate} 关 · {gate_name(current, gate)} · V{gen} · {heading}",
                "本次确认范围　" + "、".join(f"G{x}" for x in current["review_gates"]),
            ]
            for key, change in current.get("reuse", {}).items():
                if change["current"][0]:
                    old.append(
                        html.escape(
                            f"{key}　现有 V{change['current'][0]} {change['current'][1]} → {change['value']}，关联 {change['dependents']} 单"
                        )
                    )
            _rows(service, actor, dict(current, _legacy_progress=True), folder, old)
            _progress(folder, task, current["rev"], old)
        return folder
