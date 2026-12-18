"""Render one review notice and select only its verified local attachments."""

import re
from pathlib import Path

from . import checks, delivery
from .channel import GATES, gate_name
from .documents import decode, sha
from .flow import Blocked, require
from .project_files import PROGRESS, STATES, _regular, approval_lines, approval_scope

_PAUSED = {
    "PREVIEW_UNAVAILABLE": "无法完成原型检查",
    "MEDIA_UNAVAILABLE": "无法读取附图",
    "RUN_MISMATCH": "执行回执与本次任务不符",
    "STALE_BINDING": "执行配置已变化",
    "BLOCKED_RUNTIME": "执行端暂时不可用",
}

# Dynamic text is never Multica markup or a mention. Preserve business punctuation.
_PLAIN = str.maketrans("@[]<>&`\\*|~", "＠［］＜＞＆｀＼＊｜～")


def _text(value, limit=None):
    text = " ".join(str(value or "").replace("\0", " ").split()).translate(_PLAIN)
    text = re.sub(r"(?i)(?:https?|ftp)://[^\s，。；、]+", "（链接省略）", text)
    text = re.sub(r"(?<=[a-zA-Z0-9-])\.(?=[a-zA-Z])", "．", text)
    if limit and len(text) > limit:
        return text[:limit] + "…"
    return text


def _read(path):
    data = _regular(path, delivery.MAX_BYTES)
    require(path.lstat().st_nlink == 1, "UNSAFE_PATH")
    return data


def _attachments(status, folder):
    gate, gen, rev = status["gate"], status["generation"], status["rev"]
    root = Path(folder)
    require(
        root.is_absolute()
        and root == Path(status["folder"]) == root.resolve(strict=True)
        and root.name.endswith(f" [{status['card']}]"),
        "UNSAFE_PATH",
    )
    card, task = decode(_read(root / ".pm-task"))
    require(card == status["card"], "WRONG_CARD")
    header, _, body = _read(root / PROGRESS).partition(b"\n")
    require(
        header == f"<!-- pm {task} {rev} {sha(body)} -->".encode(), "STALE_PROGRESS"
    )
    if status["state"] == "CLOSED":
        require(gate == 4, "NOT_CLOSED")
        path = root / f"四关交付-V{gen}.zip"
        expected = re.search(rb"SHA-256 `([0-9a-f]{64})`\n\Z", body)
        require(expected and path.lstat().st_nlink == 1, "INVALID_ARCHIVE")
        report = delivery.verify(path, expected[1].decode())
        require(
            (report["generation"], report["rev"])
            == (gen, status.get("delivery_rev", rev)),
            "STALE",
        )
        return [path]

    names = status["files"]
    hashes = status["file_hashes"]
    require(
        set(checks.required_files(gate, names, workflow=status.get("workflow", "v1")))
        <= set(names)
        == hashes.keys()
        and len(names) == len(hashes),
        "INVALID_FILES",
    )
    files = []
    # The G4 package already incorporates G1–G3. At G2 include G1 when signed together.
    if gate < 4:
        for group in status.get("included", []):
            for name, expected_hash in group["hashes"].items():
                require(checks.valid_member_name(name), "INVALID_MEMBER")
                path = root / f"G{group['gate']}-V{group['generation']}" / name
                require(sha(_read(path)) == expected_hash, "FILE_CHANGED")
                files.append(path)
    for name in sorted(names):
        require(checks.valid_member_name(name), "INVALID_MEMBER")
        path = root / f"G{gate}-V{gen}" / name
        require(sha(_read(path)) == hashes[name], "FILE_CHANGED")
        files.append(path)
    return files


def _approval(status):
    if status.get("workflow") == "v2":
        lines = approval_lines(status, _text, "直接回复本条通知")
        lines[-1] += "原卡正文或附件有变更时回复「更新材料」。"
        return lines
    lines = [
        _text(status["summary"], 350),
        "独立验收通过　" + _text(status["report"], 450),
    ]
    changes = status["changes"]
    if changes:
        lines.append("**本次待确认的决定**")
        for key, value in changes.items():
            check = status["decision_checks"][key]
            lines.append(
                f"• {_text(key)}　{_text(value)}\n\n　复核意见　{_text(check, 180)}"
            )
    lines.append("请查看附件，直接回复本条通知「通过」或「退回：修改意见」。")
    if changes:
        first = next(iter(changes))
        lines.append(
            f"默认仅本单生效。若要跨需求复用，请注明编号，例如「通过，复用 {_text(first)}」。"
        )
    return lines


def render(status, folder) -> tuple[str, list[Path]]:
    """Prepare the comment body. The adapter binds its ID to this version."""
    state = status["state"]
    gate, gen, rev = status["gate"], status["generation"], status["rev"]
    require(
        all(type(x) is int and x > 0 for x in (gate, gen, rev))
        and gate <= len(GATES)
        and (
            state in _PAUSED
            or state
            in (
                "HUMAN",
                "DEFERRED",
                "NEEDS_INPUT",
                "ARBITRATION",
                "CLOSED",
                "CANCELLED",
                "TRIAL_ENDED",
            )
        ),
        "NO_NOTICE",
    )
    title = STATES.get(state, "已暂停")
    stage = f"第 {gate} 关 · {gate_name(status, gate)}"
    if state == "HUMAN" and status.get("workflow") == "v2":
        stage = approval_scope(status)
    lines = [f"**{stage} · {title}**　V{gen} R{rev}"]
    attachments = []
    if state in ("HUMAN", "CLOSED"):
        try:
            attachments = _attachments(status, folder)
        except (OSError, RuntimeError, ValueError, TypeError, KeyError) as err:
            raise Blocked("ATTACHMENT_UNAVAILABLE") from err
        if state == "HUMAN":
            lines.extend(_approval(status))
        else:
            lines.append("四关均已确认。完整交付包已校验，请在附件中下载。")
    elif state == "DEFERRED":
        lines.extend([_text(status["detail"]), "条件满足后回复「恢复：具体变化」，重新分析。"])
    elif state == "NEEDS_INPUT":
        lines.extend(
            [
                _text(status["question"]),
                "直接回复本条通知补充，或在本卡评论「补充：具体内容」。",
            ]
        )
    elif state == "ARBITRATION":
        lines.extend(
            [
                _text(status["feedback"]),
                "请回复「调整范围：具体说明」或「终止：原因」。",
            ]
        )
    elif state == "TRIAL_ENDED":
        lines.append("两关试验已结束。")
    elif state == "CANCELLED":
        lines.append("本单已停止处理。")
    else:
        detail = _text(status.get("detail") or state, 140)
        lines.append(f"{_PAUSED[state]}（{detail}）。修复后请回复「重试」。")
    if (
        state in ("HUMAN", "NEEDS_INPUT", "ARBITRATION")
        and gate > 1
        and status.get("workflow") == "v2"
    ):
        lines.append("若推翻前关结论，回复「更正G1：具体变化」，将 G1 换成最早受影响的关卡。")
    text = "\n\n".join(lines)
    # Leave room for the adapter's revision marker. Never hide a decision by clipping it.
    require(len(text.encode("utf-16-le")) // 2 <= 64000, "NOTICE_TOO_LONG")
    return text, attachments
