"""Decode CLI output without propagating raw transcripts or error messages."""

import hashlib
import json
import re


class RuntimeBlocked(RuntimeError):
    """Public failure code. Never include provider text, credentials, or prompts."""


def check(ok, code="BLOCKED_RUNTIME"):
    if not ok:
        raise RuntimeBlocked(code)


def decode(raw):
    def unique(pairs):
        obj = dict(pairs)
        check(len(obj) == len(pairs))
        return obj

    def reject(_):
        raise RuntimeBlocked("BLOCKED_RUNTIME")

    try:
        return json.loads(raw, object_pairs_hook=unique, parse_constant=reject)
    except (ValueError, UnicodeError, RecursionError, TypeError):
        raise RuntimeBlocked("BLOCKED_RUNTIME") from None


def encode(obj):
    return json.dumps(obj, sort_keys=True, separators=(",", ":"), allow_nan=False).encode()


def sha(data):
    return hashlib.sha256(data if isinstance(data, bytes) else data.encode()).hexdigest()


def answer(raw, harness):
    rows = [decode(line) for line in raw.splitlines() if line.strip()]
    check(rows and all(isinstance(x, dict) for x in rows))
    if harness == "codex":
        check(rows[-1]["type"] == "turn.completed")
        messages = []
        for row in rows:
            kind = row["type"]
            check(kind not in ("error", "turn.failed"))
            if kind in ("item.started", "item.completed"):
                item = row["item"]
                # The installed CLI emits this diagnostic when its code host is deliberately off.
                if item["type"] == "error" and item.get("message", "").startswith(
                    "Code Mode is unavailable because code-mode host is disabled."
                ):
                    continue
                check(item["type"] in ("agent_message", "reasoning"))
                if kind == "item.completed" and item["type"] == "agent_message":
                    messages.append(item["text"])
        check(len(messages) == 1 and sum(row["type"] == "turn.completed" for row in rows) == 1)
        text = messages[0]
    else:
        for row in rows:
            if row.get("type") == "system" and row.get("subtype") == "init":
                check(not row.get("tools") and not row.get("mcp_servers"))
            if row.get("type") == "assistant":
                check(all("tool" not in part["type"] for part in row["message"]["content"]))
        last = rows[-1]
        check(
            last["type"] == "result"
            and last["subtype"] == "success"
            and last["is_error"] is False
            and last["num_turns"] == 1
        )
        text = last["result"]
    check(isinstance(text, str))
    text = text.strip()
    block = re.fullmatch(r"```(?:json)?\s*(\{.*\})\s*```", text, re.DOTALL | re.IGNORECASE)
    if block:
        text = block[1]
    check(isinstance(decode(text), dict))
    return text
