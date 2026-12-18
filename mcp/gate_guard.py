"""Code-level workflow gate guard for Gex Echo MCP checkpoints.

Enforces sequential human review gates (4 gates for full track, 2 gates for fast track),
forbids gate skipping and simulated self-approval, and embeds server-owned state metadata
inside `进度与决策.md` so every MCP client shares the exact same hard-stop rules.
"""
from __future__ import annotations

import hashlib
import json
import os
import re
from datetime import datetime, timezone

STATE_VERSION = 1
STATE_COMMENT_PREFIX = "<!-- pm-gate-state: "
STATE_COMMENT_SUFFIX = " -->"
ANY_STATE_COMMENT_RE = re.compile(r"\n?<!--\s*pm-gate-state:.*?-->\s*", re.DOTALL)
TRAILING_STATE_COMMENT_RE = re.compile(r"<!--\s*pm-gate-state:\s*(\{.*?\})\s*-->\s*$", re.DOTALL)

TRACK_GATES: dict[str, dict[int, str]] = {
    "full": {
        1: "需求分析与方案落点",
        2: "页面设计与结构骨架",
        3: "功能地图与可交互原型",
        4: "PRD 与交付包",
    },
    "fast": {
        1: "改动范围与存量页面基线确认",
        2: "局部原型与薄 PRD 终审签发",
    },
}

TRACK_LABELS = {
    "full": "完整通道（4 关硬停审核）",
    "fast": "快速通道（2 关硬停审核）",
}

TRACK_ALIASES = {
    "full": "full",
    "完整": "full",
    "完整通道": "full",
    "fast": "fast",
    "快速": "fast",
    "快速通道": "fast",
}

VALID_STATUSES = ("进行中", "待拍板", "已通过", "需复核")

FAKE_APPROVAL_RE = re.compile(
    r"模拟.{0,4}(?:确认|通过|批准|签发|审批|审核|同意|放行|跳过)"
    r"|测试.{0,4}(?:模拟|自审|自动|代签|默认通过|放行)"
    r"|(?:自审|自我|自行|默认|自动|假定|代为|系统|AI|模型).{0,4}(?:通过|确认|批准|签发|放行|同意|跳过)"
    r"|dry[- ]?run|simulat(?:ed|ion)|auto[- ]?approv|self[- ]?approv|mock[- ]?approv",
    re.IGNORECASE,
)

BARE_CONTINUE_RE = re.compile(
    r"^(?:请)?(?:继续|继续吧|下一步|往下走|继续执行|开始吧|开始|proceed|continue)[。！!，,.\s]*$",
    re.IGNORECASE,
)

WAIVER_INTENT_RE = re.compile(
    r"跳过|免审|直接(?:进|到|做|出|写)|合并(?:审|通过)|不看.{0,8}直接|skip\s+gate|waive\s+gate",
    re.IGNORECASE,
)

LEGACY_SIMULATED_RE = re.compile(r"测试模拟|模拟审批|模拟确认|不替代正式业务签发")
LEGACY_SIGNOFF_RE = re.compile(r"正式签发|签发结案|已确认签发|确认签发版")
LEGACY_GATE1_APPROVED_RE = re.compile(r"第一关.{0,24}(?:已通过|已确认|已获本人确认)")


def _now_utc(now: datetime | None = None) -> datetime:
    dt = now or datetime.now(timezone.utc)
    return dt.astimezone(timezone.utc) if dt.tzinfo else dt.replace(tzinfo=timezone.utc)


def _iso(dt: datetime) -> str:
    return dt.isoformat(timespec="seconds")


def _parse_iso(raw: str | None) -> datetime | None:
    if not raw:
        return None
    try:
        dt = datetime.fromisoformat(raw)
        return dt.astimezone(timezone.utc) if dt.tzinfo else dt.replace(tzinfo=timezone.utc)
    except ValueError:
        return None


def _sha256_text(text: str) -> str:
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


def default_min_review_seconds() -> int:
    raw = os.environ.get("PM_GATE_MIN_REVIEW_SECONDS", "5").strip()
    try:
        return max(0, int(raw))
    except ValueError:
        return 5


def normalize_track(raw: str) -> str:
    key = TRACK_ALIASES.get(str(raw or "").strip().casefold())
    if not key:
        raise ValueError("track 仅支持 full（完整通道，4 关）或 fast（快速通道，2 关）。")
    return key


def normalize_gate(track: str, gate: int) -> int:
    if isinstance(gate, bool) or not isinstance(gate, int):
        raise ValueError("gate 必须为整数关卡号。")
    gates = TRACK_GATES[track]
    if gate not in gates:
        allowed = "、".join(f"{k}({v})" for k, v in gates.items())
        raise ValueError(f"{TRACK_LABELS[track]}仅支持以下关卡：{allowed}。")
    return gate


def normalize_status(raw: str) -> str:
    value = str(raw or "").strip()
    if value not in VALID_STATUSES:
        raise ValueError("status 仅支持：" + "、".join(VALID_STATUSES) + "。")
    return value


def strip_state_comments(markdown: str) -> str:
    return ANY_STATE_COMMENT_RE.sub("", markdown).rstrip()


def render_checkpoint_with_state(clean_markdown: str, state: dict) -> str:
    body = strip_state_comments(clean_markdown)
    payload = json.dumps(state, ensure_ascii=False, separators=(",", ":"))
    return f"{body}\n\n{STATE_COMMENT_PREFIX}{payload}{STATE_COMMENT_SUFFIX}\n"


def infer_legacy_state(text: str) -> dict:
    head = "\n".join(text.splitlines()[:25])
    track = "fast" if "快速通道" in head else "full"
    max_gate = max(TRACK_GATES[track])
    is_simulated = bool(LEGACY_SIMULATED_RE.search(head))
    if not is_simulated and LEGACY_SIGNOFF_RE.search(head):
        approved = {
            str(g): {"approved_at": None, "quote_sha256": None, "quote_len": 0, "waived": False, "legacy": True}
            for g in range(1, max_gate + 1)
        }
        return {
            "version": STATE_VERSION,
            "track": track,
            "gate": max_gate,
            "status": "已通过",
            "last_submitted_at": None,
            "approved_gates": approved,
            "reopened_history": [],
            "legacy_inferred": True,
        }
    if not is_simulated and LEGACY_GATE1_APPROVED_RE.search(head):
        return {
            "version": STATE_VERSION,
            "track": track,
            "gate": 1,
            "status": "已通过",
            "last_submitted_at": None,
            "approved_gates": {
                "1": {"approved_at": None, "quote_sha256": None, "quote_len": 0, "waived": False, "legacy": True}
            },
            "reopened_history": [],
            "legacy_inferred": True,
        }
    return {
        "version": STATE_VERSION,
        "track": track,
        "gate": 1,
        "status": "待拍板",
        "last_submitted_at": None,
        "approved_gates": {},
        "reopened_history": [],
        "legacy_inferred": True,
    }


def parse_checkpoint_state(text: str | None) -> dict | None:
    if text is None:
        return None
    match = TRAILING_STATE_COMMENT_RE.search(text.strip())
    if match:
        try:
            data = json.loads(match.group(1))
            track = normalize_track(data.get("track", ""))
            gate = normalize_gate(track, int(data.get("gate", 0)))
            status = normalize_status(data.get("status", ""))
            approved = data.get("approved_gates")
            if not isinstance(approved, dict):
                approved = {}
            reopened = data.get("reopened_history")
            if not isinstance(reopened, list):
                reopened = []
            return {
                "version": STATE_VERSION,
                "track": track,
                "gate": gate,
                "status": status,
                "last_submitted_at": data.get("last_submitted_at"),
                "approved_gates": approved,
                "reopened_history": reopened,
                "legacy_inferred": False,
            }
        except (ValueError, TypeError, json.JSONDecodeError):
            pass
    return infer_legacy_state(text)


def _validate_approval_quote(
    quote: str,
    clean_markdown: str,
    existing_approved: dict,
    for_gate: int,
) -> tuple[str, str]:
    clean = str(quote or "").strip()
    if len(re.sub(r"\s+", "", clean)) < 2:
        raise ValueError(f"推进或通过第 {for_gate} 关必须提供用户明确的审核批准原话（approval_quote），不能留空或仅单字符。")
    if BARE_CONTINUE_RE.match(clean):
        raise ValueError("仅一句普通的「继续/下一步」不能作为关卡批准依据；请提供用户的明确确认原话。")
    if FAKE_APPROVAL_RE.search(clean):
        raise ValueError("严禁使用测试模拟、自审通过、默认通过等伪批准原话顶替人工审核。")
    if clean not in clean_markdown:
        raise ValueError("approval_quote 必须原文记录在本次保存的进度与决策.md 正文中，便于审计追溯。")
    digest = _sha256_text(clean)
    if len(clean) >= 8:
        for other_gate, info in existing_approved.items():
            if other_gate != str(for_gate) and info.get("quote_sha256") == digest:
                raise ValueError(f"不能复用第 {other_gate} 关的批准原话来通过第 {for_gate} 关；每一关都必须拿到用户针对本关的独立审核回复。")
    return clean, digest


def _validate_waiver_quote(quote: str, clean_markdown: str, waived_gates: list[int], max_gate: int) -> tuple[str, str]:
    clean = str(quote or "").strip()
    if max_gate in waived_gates:
        raise ValueError(f"终审签发关（第 {max_gate} 关）不可跳过或豁免。")
    if len(re.sub(r"\s+", "", clean)) < 4:
        raise ValueError("跳过中间关必须提供用户在当次对话中的明确跳过/合并原话（waiver_quote）。")
    if FAKE_APPROVAL_RE.search(clean):
        raise ValueError("严禁在测试或自审中自行模拟跳过中间关。")
    if not WAIVER_INTENT_RE.search(clean):
        raise ValueError("waiver_quote 须包含用户明确跳过或合并中间审核的原话（如「跳过第2关」「直接出原型」）。")
    if clean not in clean_markdown:
        raise ValueError("waiver_quote 必须原文记录在本次保存的进度与决策.md 正文中。")
    return clean, _sha256_text(clean)


def _check_review_cooldown(prev: dict, now: datetime, min_review_seconds: int) -> None:
    if min_review_seconds <= 0:
        return
    submitted_at = _parse_iso(prev.get("last_submitted_at"))
    if submitted_at is None:
        return
    elapsed = (now - submitted_at).total_seconds()
    if elapsed < min_review_seconds:
        raise ValueError(
            f"第 {prev['gate']} 关刚刚提交「待拍板」（仅过 {elapsed:.1f} 秒，不足 {min_review_seconds} 秒），"
            "不能在同一轮对话中直接标记通过。请先停止本轮向用户展示本关产物，收到用户真实审核回复后再调用 save_progress。"
        )


def validate_and_advance(
    prev: dict | None,
    clean_markdown: str,
    track: str,
    gate: int,
    status: str,
    approval_quote: str = "",
    reopen_reason: str = "",
    waiver_quote: str = "",
    *,
    now: datetime | None = None,
    min_review_seconds: int | None = None,
) -> tuple[dict, bool, str]:
    """Validate transition against server-trusted `prev` state and return (new_state, hard_stop, next_instruction)."""
    now_dt = _now_utc(now)
    cooldown = default_min_review_seconds() if min_review_seconds is None else max(0, int(min_review_seconds))
    norm_track = normalize_track(track)
    norm_gate = normalize_gate(norm_track, gate)
    norm_status = normalize_status(status)
    max_gate = max(TRACK_GATES[norm_track])
    gate_name = TRACK_GATES[norm_track][norm_gate]
    approval_text = str(approval_quote or "").strip()
    reopen_text = str(reopen_reason or "").strip()
    waiver_text = str(waiver_quote or "").strip()

    # Case 1: Brand-new demand checkpoint
    if prev is None:
        if norm_gate != 1:
            raise ValueError(f"新需求只能从第 1 关（{TRACK_GATES[norm_track][1]}）开始，严禁直接跳到第 {norm_gate} 关。")
        if norm_status not in ("进行中", "待拍板"):
            raise ValueError("新需求首次落盘状态只能是「进行中」或「待拍板」，不能直接标记为「已通过」或「需复核」。")
        if approval_text or waiver_text:
            raise ValueError("新需求首次落盘不能自带批准或跳过原话。")
        new_state = {
            "version": STATE_VERSION,
            "track": norm_track,
            "gate": 1,
            "status": norm_status,
            "last_submitted_at": _iso(now_dt) if norm_status == "待拍板" else None,
            "approved_gates": {},
            "reopened_history": [],
        }
        return new_state, norm_status == "待拍板", _next_instruction(new_state)

    prev_track = prev["track"]
    prev_gate = prev["gate"]
    prev_status = prev["status"]
    approved = {str(k): dict(v) for k, v in prev.get("approved_gates", {}).items()}
    reopened_history = list(prev.get("reopened_history", []))
    last_submitted_at = prev.get("last_submitted_at")
    max_approved = max((int(k) for k in approved), default=0)

    # Track switch validation
    if norm_track != prev_track:
        if prev_track == "fast" and norm_track == "full":
            if "2" in approved:
                if not reopen_text:
                    raise ValueError("快速通道已终审通过，升级为完整通道须提供 reopen_reason 说明新增依赖与重开依据。")
                reopened_history.append({
                    "at": _iso(now_dt),
                    "from_track": prev_track,
                    "to_track": norm_track,
                    "invalidated_gates": [2],
                    "reason": reopen_text,
                })
                approved.pop("2", None)
                max_approved = max((int(k) for k in approved), default=0)
        elif prev_track == "full" and norm_track == "fast":
            if max_approved >= 2 and not reopen_text:
                raise ValueError("完整通道已推进至第 2 关及以后，降级为快速通道须提供 reopen_reason 说明原因。")
            if max_approved >= 2:
                dropped = sorted(int(k) for k in approved if int(k) >= 2)
                for g in dropped:
                    approved.pop(str(g), None)
                reopened_history.append({
                    "at": _iso(now_dt),
                    "from_track": prev_track,
                    "to_track": norm_track,
                    "invalidated_gates": dropped,
                    "reason": reopen_text,
                })
                max_approved = max((int(k) for k in approved), default=0)

    # Case 2: Reopening an already-approved gate or marking a gate for re-review
    if norm_status == "需复核":
        if norm_gate > prev_gate:
            raise ValueError(f"不能把尚未到达的第 {norm_gate} 关标记为「需复核」（当前在第 {prev_gate} 关）。")
        if norm_gate <= max_approved and not reopen_text:
            raise ValueError(f"重开已通过的第 {norm_gate} 关必须提供 reopen_reason 说明变更原因或用户反馈。")
        invalidated = sorted(int(k) for k in approved if int(k) >= norm_gate)
        if invalidated:
            reopened_history.append({
                "at": _iso(now_dt),
                "reopened_gate": norm_gate,
                "invalidated_gates": invalidated,
                "reason": reopen_text,
            })
            for g in invalidated:
                approved.pop(str(g), None)
        new_state = {
            "version": STATE_VERSION,
            "track": norm_track,
            "gate": norm_gate,
            "status": "需复核",
            "last_submitted_at": None,
            "approved_gates": approved,
            "reopened_history": reopened_history,
        }
        return new_state, False, _next_instruction(new_state)

    # Case 3: Returning to an earlier gate without reopening
    if norm_gate < prev_gate:
        raise ValueError(
            f"当前已推进到第 {prev_gate} 关；如需回退修改第 {norm_gate} 关，请先传 status='需复核' 并提供 reopen_reason。"
        )

    # Case 4: Staying on the same gate
    if norm_gate == prev_gate:
        if norm_status in ("进行中", "待拍板"):
            if str(norm_gate) in approved:
                raise ValueError(
                    f"第 {norm_gate} 关已通过；若需重开修订，请先传 status='需复核' 并填写 reopen_reason。"
                )
            new_submitted = _iso(now_dt) if norm_status == "待拍板" else last_submitted_at
            new_state = {
                "version": STATE_VERSION,
                "track": norm_track,
                "gate": norm_gate,
                "status": norm_status,
                "last_submitted_at": new_submitted,
                "approved_gates": approved,
                "reopened_history": reopened_history,
            }
            return new_state, norm_status == "待拍板", _next_instruction(new_state)

        # norm_status == "已通过" on the same gate
        if str(norm_gate) in approved and prev_status == "已通过" and not approval_text:
            new_state = {
                "version": STATE_VERSION,
                "track": norm_track,
                "gate": norm_gate,
                "status": "已通过",
                "last_submitted_at": last_submitted_at,
                "approved_gates": approved,
                "reopened_history": reopened_history,
            }
            return new_state, False, _next_instruction(new_state)

        if prev_status != "待拍板":
            raise ValueError(
                f"第 {norm_gate} 关当前状态为「{prev_status}」，必须先保存为「待拍板」交用户审核后，才可标记为「已通过」。"
            )
        _check_review_cooldown(prev, now_dt, cooldown)
        clean_q, digest = _validate_approval_quote(approval_text, clean_markdown, approved, norm_gate)
        approved[str(norm_gate)] = {
            "approved_at": _iso(now_dt),
            "quote_sha256": digest,
            "quote_len": len(clean_q),
            "waived": False,
        }
        new_state = {
            "version": STATE_VERSION,
            "track": norm_track,
            "gate": norm_gate,
            "status": "已通过",
            "last_submitted_at": last_submitted_at,
            "approved_gates": approved,
            "reopened_history": reopened_history,
        }
        return new_state, False, _next_instruction(new_state)

    # Case 5: Advancing forward (norm_gate > prev_gate)
    if norm_status == "已通过":
        raise ValueError(
            f"严禁跨关直接将第 {norm_gate} 关（{gate_name}）标记为「已通过」；须先完成第 {norm_gate} 关并以「待拍板」提交用户审核。"
        )

    missing = [g for g in range(1, norm_gate) if str(g) not in approved]

    # Single-step transition: approve prev_gate (if it was 待拍板 and approval_quote supplied) and enter norm_gate
    if missing == [prev_gate] and prev_status == "待拍板" and approval_text and not waiver_text:
        _check_review_cooldown(prev, now_dt, cooldown)
        clean_q, digest = _validate_approval_quote(approval_text, clean_markdown, approved, prev_gate)
        approved[str(prev_gate)] = {
            "approved_at": _iso(now_dt),
            "quote_sha256": digest,
            "quote_len": len(clean_q),
            "waived": False,
        }
        missing = []

    if missing:
        if waiver_text:
            if prev_gate in missing and prev_status == "待拍板" and approval_text:
                _check_review_cooldown(prev, now_dt, cooldown)
                clean_q, digest = _validate_approval_quote(approval_text, clean_markdown, approved, prev_gate)
                approved[str(prev_gate)] = {
                    "approved_at": _iso(now_dt),
                    "quote_sha256": digest,
                    "quote_len": len(clean_q),
                    "waived": False,
                }
                missing = [g for g in missing if g != prev_gate]
            if missing:
                clean_w, w_digest = _validate_waiver_quote(waiver_text, clean_markdown, missing, max_gate)
                for g in missing:
                    approved[str(g)] = {
                        "approved_at": _iso(now_dt),
                        "quote_sha256": w_digest,
                        "quote_len": len(clean_w),
                        "waived": True,
                    }
        else:
            missing_desc = "、".join(f"第 {g} 关（{TRACK_GATES[norm_track][g]}）" for g in missing)
            if norm_gate > prev_gate + 1:
                raise ValueError(
                    f"禁止跳关：当前在第 {prev_gate} 关，不能直接推进到第 {norm_gate} 关；尚有前置未通过关卡：{missing_desc}。"
                )
            if prev_status == "待拍板":
                raise ValueError(
                    f"第 {prev_gate} 关尚在「待拍板」等待用户审核，未提供用户明确批准原话（approval_quote）前禁止推进到第 {norm_gate} 关。"
                )
            raise ValueError(
                f"前置关卡尚未通过：{missing_desc}。请先完成并提交「待拍板」交用户审核，获批后再进入第 {norm_gate} 关。"
            )

    new_state = {
        "version": STATE_VERSION,
        "track": norm_track,
        "gate": norm_gate,
        "status": norm_status,
        "last_submitted_at": _iso(now_dt) if norm_status == "待拍板" else None,
        "approved_gates": approved,
        "reopened_history": reopened_history,
    }
    return new_state, norm_status == "待拍板", _next_instruction(new_state)


def _next_instruction(state: dict) -> str:
    track = state["track"]
    gate = state["gate"]
    status = state["status"]
    gates = TRACK_GATES[track]
    max_gate = max(gates)
    gate_name = gates[gate]

    if status == "待拍板":
        if gate == max_gate:
            return (
                f"【硬停】第 {gate} 关（{gate_name}）已保存为「待拍板」。必须立即结束本轮执行，"
                "向用户展示全部交付物与待确认点，等待用户正式签发原话；严禁自行模拟签发。"
            )
        return (
            f"【硬停】第 {gate} 关（{gate_name}）已保存为「待拍板」。必须立即结束本轮执行，"
            f"将本关产物与待拍板清单交给用户审核；未收到用户明确批准原话前，严禁推进到第 {gate + 1} 关（{gates[gate + 1]}），严禁模拟确认。"
        )
    if status == "已通过":
        if gate == max_gate:
            return f"第 {gate} 关（{gate_name}）已获用户终审签发结案。如需沉淀通用层经验，可按受控进化流程调用 propose_evolution。"
        return (
            f"第 {gate} 关（{gate_name}）已记录用户批准。本轮可推进第 {gate + 1} 关（{gates[gate + 1]}），"
            f"完成后必须调用 save_progress(track='{track}', gate={gate + 1}, status='待拍板') 并立即停下交用户审核。"
        )
    if status == "需复核":
        return (
            f"第 {gate} 关（{gate_name}）已标记「需复核」，该关及下游原批准状态已失效。"
            f"修订完成后须重新以 gate={gate}, status='待拍板' 交用户复核。"
        )
    return (
        f"当前处于第 {gate} 关（{gate_name}）「进行中」。本关完成后须调用 "
        f"save_progress(track='{track}', gate={gate}, status='待拍板') 并立即停下交用户审核，严禁跨关推进。"
    )


def build_gate_summary(state: dict | None) -> dict:
    if state is None:
        return {
            "is_new": True,
            "tracks": {
                t: {str(k): v for k, v in gmap.items()}
                for t, gmap in TRACK_GATES.items()
            },
            "allowed_first_save": {"gate": 1, "statuses": ["进行中", "待拍板"]},
            "hard_stop_rule": (
                "新需求必须先判定完整通道（4 关）或快速通道（2 关），并从第 1 关开始。"
                "第 1 关完成后调用 save_progress(track=..., gate=1, status='待拍板') 并立刻停下交用户审核；"
                "严禁在同一轮继续推进下一关或模拟用户确认。"
            ),
        }
    track = state["track"]
    gate = state["gate"]
    status = state["status"]
    gates = TRACK_GATES[track]
    max_gate = max(gates)
    next_gate = (
        {"gate": gate + 1, "name": gates[gate + 1]}
        if gate < max_gate
        else None
    )
    return {
        "is_new": False,
        "track": track,
        "track_label": TRACK_LABELS[track],
        "total_gates": max_gate,
        "gates": {str(k): v for k, v in gates.items()},
        "current_gate": gate,
        "current_gate_name": gates[gate],
        "status": status,
        "approved_gates": sorted(int(k) for k in state.get("approved_gates", {})),
        "final_signed_off": status == "已通过" and gate == max_gate,
        "next_gate": next_gate,
        "legacy_inferred": bool(state.get("legacy_inferred", False)),
        "hard_stop_rule": _next_instruction(state),
    }
