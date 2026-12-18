"""The queue knows only task IDs, snapshots and revision-bound owner replies."""

import re
from contextlib import nullcontext


class Channel:
    kind: str
    prefix: str
    board_id: str
    project_name = "Gex Echo"

    def card(self, cid):
        raise NotImplementedError

    def prepare(self, card):
        raise NotImplementedError

    def sync(self, cid, status, title, *, current=None):
        raise NotImplementedError

    def owns(self, cid):
        return cid.startswith(self.prefix)

    def connect(self, db):
        """Optionally bind this adapter's own persistent receipt tables."""

    def intake(self, project):
        """External drivers may offer a fresh task. Local tasks are explicitly created."""

    def keep_column(self, project, cid, status):
        return nullcontext()

    def observe(self, cid, status, db, pending):
        """Return (command, text, receipt) only for a verified, pending human reply."""

    def publish(self, cid, status, db):
        """Local users read the rendered files directly."""

    def current(self):
        raise ChannelError("NO_ACTIVE_CONVERSATION")


GATES = ("需求分析", "页面结构", "交互原型", "交付")


def gate_name(status, gate):
    names = (
        ("需求分析", "产品设计", "页面与交互设计", "交付")
        if status.get("workflow") == "v2"
        else GATES
    )
    return names[gate - 1]


_LABELS = {
    "WORK": "工作中",
    "PLAN": "制定验收计划",
    "REVIEW": "独立验收",
    "HUMAN": "待本人确认",
    "DEFERRED": "已暂缓",
    "NEEDS_INPUT": "待补充",
    "ARBITRATION": "待裁决",
    "CLOSED": "已结单",
    "TRIAL_ENDED": "试验结束",
    "CANCELLED": "已终止",
    "PREVIEW_UNAVAILABLE": "原型检查暂停",
    "MEDIA_UNAVAILABLE": "材料检查暂停",
    "RUN_MISMATCH": "执行异常",
    "STALE_BINDING": "配置已变化",
    "BLOCKED_RUNTIME": "执行暂停",
}
_PREFIX = re.compile(
    r"^(?:第[1-4]关 · (?:需求分析|产品设计|页面与交互设计|页面结构|交互原型|交付) · [^|\n]{1,24} · V[0-9]+ \| )+"
)


class ChannelError(RuntimeError):
    """Local board unreachable, unbound, busy or not in the expected state."""


def _check(ok, code):
    if not ok:
        raise ChannelError(code)


def plain_title(title):
    _check(isinstance(title, str) and "\x00" not in title, "CHANNEL_TITLE")
    name = _PREFIX.sub("", title).strip()
    _check(name, "CHANNEL_TITLE")
    return name


def presentation(status, title):
    gate, state, gen = status.get("gate"), status.get("state"), status.get("generation")
    _check(
        type(gate) is int
        and 1 <= gate <= 4
        and type(gen) is int
        and gen > 0
        and isinstance(state, str)
        and state
        and (state != "CLOSED" or gate == 4),
        "CHANNEL_STATUS",
    )
    caption = _LABELS.get(state, "待处理")
    if state == "WORK" and (
        status.get("revisions") or status.get("reason") == "returned"
    ):
        caption = "退回修改"
    column = "review"
    if state in ("WORK", "PLAN", "REVIEW"):
        column = "doing"
    elif state in ("CLOSED", "CANCELLED", "TRIAL_ENDED"):
        column = "done"
    return (
        f"第{gate}关 · {gate_name(status, gate)} · {caption} · V{gen} | {plain_title(title)}",
        column,
    )
