"""A single explicit reply, relayed by the task's conversation client."""

import re

from .flow import Blocked, require


def correction(text):
    match = re.fullmatch(r"更正\s*G([1-4])[：:]\s*(\S.*)", text.strip(), re.I | re.S)
    return (int(match[1]), match[2]) if match else None


def parse(reply, changes):
    """Interpret a decision only when the conversation explicitly submits it."""
    require(type(reply) is str and 0 < len(reply) <= 8000, "BAD_REPLY")
    message = reply.strip()
    if message in ("通过", "通过。", "批准", "批准。", "确认通过", "同意通过"):
        return "APPROVE", [], message
    match = re.fullmatch(r"通过[，,]\s*复用\s+([^\n\r]+)", message)
    if match:
        keys = re.split(r"\s*[、，,]\s*", match[1].removesuffix("。"))
        require(len(keys) == len(set(keys)) and all(k and k in changes for k in keys), "BAD_PICK")
        return "APPROVE", sorted(keys), message
    for prefix, action in (
        ("退回", "RETURN"),
        ("调整范围", "CHANGE_SCOPE"),
        ("暂缓", "DEFER"),
        ("终止", "CANCEL"),
    ):
        if message.startswith((prefix + "：", prefix + ":")):
            reason = message[len(prefix) + 1 :].strip()
            require(reason, "REASON_REQUIRED")
            return action, [], reason
    raise Blocked("AMBIGUOUS_REPLY")
