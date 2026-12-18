"""Per-invocation progressive disclosure. No filesystem, model or task lookup via READ.

Engine authenticates the lease and filters project references *before* constructing
this snapshot. Source labels, roles, phases and grants are never model parameters.
"""

import json
from base64 import urlsafe_b64encode
from copy import deepcopy
from datetime import datetime, timezone
from hashlib import sha256

from . import checks
from .catalog import Catalog, library_version
from .flow import digest, require
from .skills.methods import builtins, knowledge_guidance

# The runtime accepts up to 2 MiB of UTF-8 prompt text per invocation. Images
# travel separately. The first-context character target never trims a hard rule.
MAX_PROMPT_BYTES = 2 * 1024 * 1024
SOFT_TARGET = 4000
MAX_EXPANSIONS = 3
MAX_BATCH = 8
_COMMON = (
    "gate",
    "phase",
    "scope",
    "required",
    "contract",
    "entries",
    "clarifications",
    "effective_decisions",
    "prior_rules",
    "media",
)
_WORK_METHOD = {1: "pm-scope", 2: "pm-structure", 3: "pm-interaction", 4: "pm-prd"}


def _version(value):
    require(type(value) is str and value.strip(), "MISSING_CONTENT")
    return sha256(value.encode()).hexdigest()


def _base(context):
    phase, gate = context["phase"], context["gate"]
    require(type(gate) is int and gate in _WORK_METHOD and phase in ("W", "R1", "R2"), "INVALID_SCOPE")
    require(
        all(k in context for k in _COMMON)
        and context["entries"]
        and context["required"]
        and context["contract"],
        "MISSING_CONTEXT",
    )
    base = {key: context[key] for key in _COMMON}
    if context.get("amendment"):
        amendment = context["amendment"]
        if phase == "R1":
            amendment = {
                k: amendment[k]
                for k in ("kind", "items", "reason", "earliest", "affected", "expanded")
                if k in amendment
            }
        base["amendment"] = amendment
    if context.get("workflow") == "v2":
        if "scope_context" in context:
            base["scope_context"] = context["scope_context"]
    elif phase == "R1":
        # A prior review question can quote a draft, its test plan and observed
        # results. The owner's answer is the new business input.
        base["clarifications"] = [{"answer": item["answer"]} for item in context["clarifications"]]
    if phase == "W":
        base.update(feedback=context.get("feedback"), preferences=context.get("preferences", []))
    if phase == "R2":
        require("plan" in context and "candidate" in context, "MISSING_EVIDENCE")
        sources = set(context["entries"])
        checks.plan(context["plan"], sources, gate=gate)
        checks.candidate(
            context["candidate"],
            gate,
            sources,
            context["prior_rules"],
            workflow=context.get("workflow", "v1"),
            upstream=context.get("upstream"),
        )
        base.update(
            plan=context["plan"],
            candidate=context["candidate"],
            proposed_changes=context.get("proposed_changes", {}),
        )
        if context.get("findings"):
            base["findings"] = context["findings"]
        if gate == 3 and "exercise" in context and context.get("workflow") == "v2":
            require("demo.md" in context["candidate"]["files"], "INVALID_FILES")
            base["exercise"] = context["exercise"]
        elif gate == 3:
            checks.validate_interaction(
                context.get("interaction"),
                context["candidate"],
                context["plan"],
                profile=context.get("preview_profile"),
            )
            base["interaction"] = context["interaction"]
    return base


class Scope:
    """One fixed context and monotone set of disclosed capabilities.

    The isolated client gets only render(). Rejected bundles consume no disclosure
    budget and cannot partially reveal a valid item bundled with an invalid one.
    """

    def __init__(self, context):
        ctx = deepcopy(context)
        self._base = _base(ctx)
        # Bind even short, scope-local aliases to immutable inputs. The engine
        # separately binds the full signed request and all image content hashes.
        self._scope_pin = digest(self._base)
        self._base["media"] = [dict(image=i, row=meta["row"]) for i, meta in enumerate(ctx["media"], 1)]
        for key in ("feedback", "preferences", "prior_rules", "clarifications"):
            if not self._base.get(key):
                self._base.pop(key, None)
        self._index = {}
        self._required = set()
        self._usage = {}
        self._granted = frozenset()
        gate, phase = ctx["gate"], ctx["phase"]
        self._v2 = ctx.get("workflow") == "v2"
        # Existing snapshots predate the trial flag and used delayed disclosure.
        self._delay = bool(
            self._v2
            and ctx.get("library")
            and ctx["library"].get("frame_trial", True)
            and gate <= 2
            and phase != "R2"
            and not ctx.get("revision")
        )
        self._implementation = set()
        self.awaiting_restatement = self._v2 and (gate, phase) == (4, "R2")
        self._after_frame = set()
        self._depends = {}
        self._sources = {}
        self._reads = 0
        self._trace = []
        self._pins = {}
        directory = Catalog(gate, phase, ctx.get("workflow", "v1")).list()
        require(
            ctx["skill_directory"] == directory and len(directory) == len(ctx["methods"]),
            "STALE_BINDING",
        )
        # A review step needs its procedure and its single gate-specific rubric.
        # W requests supplementary methods only when preparing that deliverable.
        for entry, text in zip(directory, ctx["methods"]):
            key = entry["id"]
            require(entry["version"] == _version(text), "STALE_BINDING")
            needed = (
                phase != "W" or key == _WORK_METHOD[gate] or (key == "pm-handoff" and ctx.get("feedback"))
            )
            self._register("method", key, text, bool(needed), entry["title"])
        if self._v2 and ctx.get("library"):
            self._library(ctx)
        for key, text in sorted(ctx["references"].items()):
            if key.endswith("#whole"):
                continue
            if key == "ui" and (gate, phase) != (3, "W"):
                continue
            needed = key == "ui"
            title = key.partition("#")[0].rsplit("/", 1)[-1]
            key = self._register("reference", key, text, needed, title)
            # An unclassified legacy product document may itself contain an old design.
            if self._delay and not needed:
                self._after_frame.add(key)
        if phase == "W" and ctx.get("feedback") and "returned" in ctx:
            for file, text in sorted(ctx["returned"]["files"].items()):
                self._register("draft", file, text, False, "本关上版稿 " + file)
        # Previous approved artifacts are distinct from the current candidate.
        # Independent planning is based only on approved rules, not past drafts.
        if self._v2 and phase in ("W", "R2") and ctx.get("prior"):
            approvals = ctx.get("prior_approved", [True] * len(ctx["prior"]))
            self._base["prior_approved"] = approvals
            for number, approved in enumerate(ctx["prior"], 1):
                status = "已批 " if approvals[number - 1] else "待合并确认 "
                for file, text in sorted(approved["files"].items()):
                    path = f"G{number}/{file}"
                    self._register(
                        "approved", path, text, gate == 3 and path == "G2/scenarios.md", status + path
                    )
        elif phase in ("W", "R2") and gate >= 2 and "upstream" in ctx:
            for file, text in sorted(ctx["upstream"]["files"].items()):
                self._register("approved", file, text, False, "上关已批 " + file)
        # Keep the same representation throughout a multi-batch reading session.
        self._table = not self._v2 and len(self._index) - len(self._required) > MAX_BATCH
        self.max_turns = 1 + MAX_EXPANSIONS + bool(self._after_frame) + self.awaiting_restatement
        if self.awaiting_restatement:
            self._save(
                dict(
                    gate=4,
                    phase="R2",
                    files=ctx["candidate"]["files"],
                    contract='只依据这些交付件，以接手者身份复述关键行为、失败恢复及不明确之处。只回 {"verdict":"RESTATE","behavior":"...","open_questions":[]}。',
                ),
                frozenset(),
                1,
                {},
            )
        else:
            self._commit(frozenset(), 1)

    def _library(self, ctx):
        library = ctx["library"]
        project, entries, pack = library["project"], library["entries"], library["pack"]
        require(library["version"] == library_version(library), "STALE_BINDING")
        require(pack["version"] == digest(pack["methods"]), "STALE_BINDING")
        self._scope_pin = digest([self._scope_pin, library["version"]])
        self._pins = dict(project=project, library=library["version"], methods=pack["version"])
        gate, phase = ctx["gate"], ctx["phase"]
        role = phase[0]
        self._base["guidance"] = (
            "先辨明真实对象与行为，歧义影响范围先提问。仅在触发条件成立时补读专项，核对不适用条件。"
            "知识按摘要、规则、原始依据逐层补读。标明引文位置、日期和环境，冲突并列。"
            "过期或待核内容不能作结论。关键证据不足说明缺失、影响和补证动作。"
        )
        if gate == 1:
            self._base["guidance"] = (
                "按需 READ 授权的手册、观察记录和实现资料，核对与需求相关的系统现状。"
                "查实现时用 purpose 写明问题。区分已知事实、推断与建议，设计资料和代码不能单独证明线上行为。"
                "核实直接影响方向的前提，区分产品可行性与尚未核实的技术条件。检查方法不产生新需求。"
            )
        elif "frame_trial" in library:
            self._base["guidance"] += knowledge_guidance()
        # Built-in operational checklists start at G2. Keep explicitly published
        # project methods and the authorized evidence directory available at G1.
        deferred = builtins() if gate == 1 else {}
        for name, method in sorted(pack["methods"].items()):
            if method == deferred.get(name):
                continue
            if name.startswith(role + "/"):
                title = f"{method['title']} · {method['trigger']}（排除{method['exclude']}）"
                self._register("method", "special-" + name[2:], title + "。" + method["detail"], False, title)
        for name, item in sorted(entries.items()):
            if gate not in item["gates"] or role not in item["roles"]:
                continue
            # A legacy title may itself be the expired summary. Mask it in the
            # projection only, leaving the frozen library and its digest intact.
            if item["status"] != "valid":
                item = dict(item, title="待补有效来源", detail=None, evidence=None)
            baseline = item["type"] in ("design", "history")
            locked = baseline and self._delay
            needed = item["type"] == "constraint" or (baseline and ctx.get("revision"))
            previous = None
            for level, label in (("summary", "摘要"), ("detail", "规则"), ("evidence", "原始依据")):
                content = item.get(level)
                if level == "summary" and item["status"] != "valid":
                    content, needed = "待补有效来源", True
                if not content:
                    continue
                title = f"{item['title']} · {label} · {item['status']}"
                if "changed_from" in item:
                    title += " · 较上单有变更"
                if item["type"] == "implementation" and "frame_trial" in library:
                    title = "当前实现事实 · " + title
                key = self._register("knowledge", name + "/" + level, content, needed, title)
                self._sources[key] = dict(
                    {
                        k: v
                        for k, v in item.items()
                        if k not in ("summary", "detail", "evidence", "gates", "roles")
                    },
                    level=level,
                )
                if item["type"] == "implementation" and "frame_trial" in library:
                    self._implementation.add(key)
                if previous:
                    self._depends[key] = previous
                if locked:
                    self._after_frame.add(key)
                previous = key

    def _register(self, kind, name, body, needed, title):
        # Reference slots are short and unique by construction. Keep the full
        # source digest server-side. Base64url carries all 256 binding bits.
        key = name if kind == "method" else kind[0] + str(len(self._index) + 1)
        require(key not in self._index, "DUPLICATE_RESOURCE")
        pin = _version(body)
        binding = bytes.fromhex(digest([self._scope_pin, key, kind, name, pin]))
        version = urlsafe_b64encode(binding).decode("ascii").rstrip("=")
        row = dict(id=key, title=title, version=version)
        self._index[key] = (row, kind, name, body, pin)
        if needed:
            self._required.add(key)
        return key

    def _commit(self, extra, turn, purpose="必读", *, submission=None):
        shown = self._required | extra
        payload = dict(self._base, methods=[], references={}, directory=[])
        if submission:
            payload.update(submission)
        visible = []
        for key, (entry, kind, name, content, pin) in self._index.items():
            if key in self._after_frame and "frame" not in payload:
                continue
            if key in self._depends and self._depends[key] not in shown:
                continue
            if key not in shown:
                payload["directory"].append(entry)
                continue
            visible.append(key)
            require(_version(content) == pin, "STALE_BINDING")
            if kind == "method":
                payload["methods"].append(content)
            elif kind == "knowledge":
                group = "implementation_facts" if key in self._implementation else "knowledge"
                payload.setdefault(group, []).append(dict(self._sources[key], text=content))
            elif kind == "draft":
                payload.setdefault("returned", {}).setdefault("files", {})[name] = content
            elif kind == "approved":
                payload.setdefault("upstream", {}).setdefault("files", {})[name] = content
            else:
                # Keep the original locator in scope and avoid repeating a long
                # document hash already present there for the metadata table.
                require(name not in payload["references"], "DUPLICATE_RESOURCE")
                payload["references"][name] = content
        available = {row["id"]: row["version"] for row in payload["directory"]}
        if self._table:
            payload["directory"] = [[row["id"], row["title"], row["version"]] for row in payload["directory"]]
        remaining = MAX_EXPANSIONS - self._reads - (extra != self._granted)
        if remaining and payload["directory"]:
            payload["read_contract"] = (
                ("目录行 [id,标题,version]。" if self._table else "")
                + '补读只回 {"verdict":"READ","ids":["目录中的实际id"]}。只从本轮 directory 选需要的 id，勿重复，无需抄写版本。'
                + f"每轮至多{MAX_BATCH}项，余{remaining}轮。资料足够直接提交。"
            )
        else:
            payload["read_contract"] = "本轮直接按本关约定提交，必要资料不足时说明缺口。"
        if self._v2 and remaining:
            if self._after_frame and "frame" not in payload:
                payload["read_contract"] += (
                    '如需查阅现行设计或历史方案，先回 {"verdict":"FRAME","frame":"独立问题判断或初步机制"}，查阅后说明取舍变化。'
                )
            if available:
                payload["read_contract"] += "可增加 purpose 字段写明查证目的。"
        self._save(payload, extra, turn, available)
        if submission:
            self._base.update(submission)
        if self._v2:
            seen = {record["id"] for record in self._trace}
            for key in visible:
                if key not in seen:
                    _, kind, name, _, pin = self._index[key]
                    self._trace.append(
                        dict(
                            id=key,
                            kind=kind,
                            name=name,
                            hash=pin,
                            turn=turn,
                            purpose=purpose,
                            read_at=datetime.now(timezone.utc).isoformat(),
                            **({"source": self._sources[key]} if key in self._sources else {}),
                        )
                    )

    def _save(self, payload, extra, turn, available):
        serialized = json.dumps(
            payload, sort_keys=True, ensure_ascii=False, separators=(",", ":"), allow_nan=False
        )
        count, size = len(serialized), len(serialized.encode())
        require(size <= MAX_PROMPT_BYTES, "DISCLOSURE_BUDGET")
        self._usage = dict(
            round=turn,
            expanded=len(extra),
            prompt_chars=count,
            prompt_bytes=size,
            first_chars=self._usage.get("first_chars", count),
            cumulative_chars=self._usage.get("cumulative_chars", 0) + count,
            cumulative_bytes=self._usage.get("cumulative_bytes", 0) + size,
            soft_limit_chars=SOFT_TARGET,
            over_target=count > SOFT_TARGET,
            hard_limit_bytes=MAX_PROMPT_BYTES,
        )
        self._available = available
        self._payload = payload
        self._reads += extra != self._granted
        self._granted = extra

    @property
    def usage(self) -> dict:
        """Count serialized prompt text once per turn. No inferred token counts."""
        result = deepcopy(self._usage)
        if self._v2:
            result.update(
                versions=self._pins.copy(),
                reads=deepcopy(self._trace),
                unread=deepcopy(self._payload.get("directory", [])),
                **{k: deepcopy(self._base[k]) for k in ("frame", "restatement") if k in self._base},
            )
        return result

    def render(self) -> dict:
        return deepcopy(self._payload)

    def finish(self, answer):
        require(not self.awaiting_restatement, "RESTATE_REQUIRED")
        questions = self._base.get("restatement", {}).get("open_questions", [])
        if questions and answer.get("verdict") == "PASS":
            results = answer.get("question_checks")
            require(
                type(results) is dict and set(results) == {f"Q{i + 1}" for i in range(len(questions))},
                "UNCHECKED_RESTATEMENT",
            )
            files = self._base["candidate"]["files"]
            for row in results.values():
                checks.exact(row, ("status", "reason"))
                reason = checks.text(row["reason"]).strip()
                if row["status"] == "resolved":
                    require(any(reason in text for text in files.values()), "RESTATE_QUOTE_MISMATCH")
                else:
                    require(row["status"] == "minor", "OPEN_DELIVERY_GAP")
            self._usage["question_checks"] = answer.pop("question_checks")

    def expand(self, request: dict) -> None:
        require(type(request) is dict, "BAD_READ")
        if self.awaiting_restatement:
            checks.exact(request, ("verdict", "behavior", "open_questions"))
            require(
                request["verdict"] == "RESTATE" and isinstance(request["open_questions"], list),
                "BAD_RESTATEMENT",
            )
            checks.text(request["behavior"])
            for question in request["open_questions"]:
                checks.text(question)
            submission = {"restatement": deepcopy(request)}
            if request["open_questions"]:
                submission["contract"] = self._base["contract"] + (
                    "逐项核对 restatement.open_questions。影响交付的缺口 REVISE 或 NEEDS_INPUT。"
                    "PASS 顶层增加 question_checks，按顺序使用 Q1、Q2 等作为键。"
                    '每项填 {"status":"resolved","reason":"交付件原文引句"} 或'
                    '{"status":"minor","reason":"不影响实现和验收的具体理由"}。'
                )
            self._commit(self._granted, 2, submission=submission)
            self.awaiting_restatement = False
            return
        if self._after_frame and request.get("verdict") == "FRAME":
            checks.exact(request, ("verdict", "frame"))
            require("frame" not in self._base and self._reads < MAX_EXPANSIONS, "FRAME_CLOSED")
            self._commit(
                self._granted, self._usage["round"] + 1, submission={"frame": checks.text(request["frame"])}
            )
            return
        purpose = None
        if self._v2 and "purpose" in request:
            request = request.copy()
            purpose = checks.text(request.pop("purpose"))
        # A short selection is local to this fixed snapshot and this prompt.
        # Explicit versions must match exactly, even when a short id also exists.
        if type(request) is dict and set(request) == {"verdict", "ids"}:
            ids = request["ids"]
            require(
                request["verdict"] == "READ" and type(ids) is list and 0 < len(ids) <= MAX_BATCH,
                "BAD_READ",
            )
            require(all(type(k) is str and k in self._available for k in ids), "NOT_AVAILABLE")
            request = {
                "verdict": "READ",
                "items": [dict(id=k, version=self._available[k]) for k in ids],
            }
        require(
            type(request) is dict
            and set(request) == {"verdict", "items"}
            and request["verdict"] == "READ"
            and type(request["items"]) is list
            and 0 < len(request["items"]) <= MAX_BATCH,
            "BAD_READ",
        )
        require(self._reads < MAX_EXPANSIONS, "DISCLOSURE_BUDGET")
        additions = set()
        for item in request["items"]:
            require(type(item) is dict and set(item) == {"id", "version"}, "BAD_READ")
            key, version = item["id"], item["version"]
            require(
                type(key) is str
                and type(version) is str
                and key not in additions
                and self._available.get(key) == version,
                "NOT_AVAILABLE",
            )
            additions.add(key)
        require(
            purpose or not additions.intersection(self._implementation), "IMPLEMENTATION_QUESTION_REQUIRED"
        )
        self._commit(self._granted | additions, self._usage["round"] + 1, purpose or "按需补读")
