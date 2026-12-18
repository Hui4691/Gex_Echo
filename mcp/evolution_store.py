"""Controlled evolution ledger for universal PM layers. Human approval is attested, not inferred."""
import difflib
import hashlib
import json
import os
import re
import tempfile
from datetime import datetime, timezone
from pathlib import Path

from filelock import FileLock

MAX_CONTENT_BYTES = 262144
NEW = "new"
CORE_TARGETS = ("主控工作模式规范.md", "产品分析框架.md", "个人产品判断准则.md")
LAYERS = ("core", "skill", "standard")
SIGNOFF_RE = re.compile(r"正式签发|已签发|签发结案|可以签发了|已授权先行签发|先行签发")
SIGNOFF_PENDING_RE = re.compile(r"待.{0,8}签发|未.{0,4}签发|暂未.{0,8}签发|如.{0,12}签发|提交.{0,8}签发|交.{0,8}签发")
SIGNOFF_PROVISIONAL_RE = re.compile(r"先行签发|先签发|授权.{0,6}签发")


def _stamp(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def _now() -> str:
    return datetime.now(timezone.utc).isoformat(timespec="seconds")


def _atomic_write(path: Path, data: bytes) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp = tempfile.mkstemp(dir=path.parent, prefix=".pm-evo-", suffix=".tmp")
    try:
        with os.fdopen(fd, "wb") as file:
            file.write(data)
            file.flush()
            os.fsync(file.fileno())
        os.replace(tmp, path)
    finally:
        Path(tmp).unlink(missing_ok=True)


def _text_field(value, name, limit=4000) -> str:
    text = str(value or "").strip()
    if not text:
        raise ValueError(f"{name} 不能为空。")
    if len(text.encode("utf-8")) > limit:
        raise ValueError(f"{name} 过长。")
    return text


def signoff_evidence(checkpoint_text: str, quote: str) -> dict:
    quote = _text_field(quote, "signoff_quote")
    if quote not in checkpoint_text:
        raise ValueError("signoff_quote 必须是进度与决策.md 中的连续原文。")
    matched, pending = [], []
    for number, line in enumerate(checkpoint_text.splitlines(), 1):
        if SIGNOFF_RE.search(line):
            is_pending = bool(SIGNOFF_PENDING_RE.search(line) or SIGNOFF_PROVISIONAL_RE.search(line))
            (pending if is_pending else matched).append(number)
    if not matched:
        raise ValueError("该需求尚无已确认签发记录；待签发、计划签发或仅有先行签发时不能提出进化候选。")
    quote_lines = [number for number, line in enumerate(checkpoint_text.splitlines(), 1) if quote in line]
    if not any(number in matched for number in quote_lines):
        raise ValueError("签发原话所在行不是已确认签发行，或仍含待签发/条件签发表述。")
    return {"quote": quote, "lines": quote_lines, "kind": "formal"}


class EvolutionStore:
    def __init__(self, core: Path, skills: Path, standards: Path, root: Path):
        self.core = core
        self.skills = skills
        self.standards = standards
        self.root = root
        self.ledger_path = root / "ledger.json"
        self.history = root / "history"
        self.lock_path = root / ".evolution.lock"

    def _empty(self) -> dict:
        return {"version": 1, "candidates": [], "changes": []}

    def _load(self) -> dict:
        if not self.ledger_path.is_file():
            return self._empty()
        try:
            data = json.loads(self.ledger_path.read_text(encoding="utf-8-sig"))
        except json.JSONDecodeError as exc:
            raise ValueError("进化台账不是合法 JSON，请先修复台账。") from exc
        if data.get("version") != 1 or not isinstance(data.get("candidates"), list) or not isinstance(data.get("changes"), list):
            raise ValueError("进化台账结构不受支持。")
        return data

    def _save(self, ledger: dict) -> None:
        self.root.mkdir(parents=True, exist_ok=True)
        _atomic_write(self.ledger_path, (json.dumps(ledger, ensure_ascii=False, indent=2) + "\n").encode("utf-8"))

    def _target(self, layer: str, target: str, allow_new: bool = False) -> tuple[Path, str, bool]:
        if layer not in LAYERS:
            raise ValueError("layer 仅支持 core、skill、standard。")
        normalized = str(target or "").strip().replace("\\", "/").rstrip("/")
        parts = normalized.split("/")
        if (not normalized or any(not p or p in {".", ".."} for p in parts)
                or re.search(r'[<>:"|?*\x00-\x1f]', normalized)):
            raise ValueError("target 含有空段、路径跳转或非法字符。")
        if layer == "skill":
            if len(parts) != 2 or parts[1] != "SKILL.md" or not re.fullmatch(r"[a-z0-9]+(?:-[a-z0-9]+)*", parts[0]):
                raise ValueError("第 2 层请使用 target='<技能目录名>/SKILL.md'。")
            path = self.skills / parts[0] / "SKILL.md"
            if not path.is_file() and allow_new:
                return path, f"{layer}:{normalized}", True
        else:
            if len(parts) != 1:
                raise ValueError("该层仅支持单文件名。")
            name = parts[0]
            if layer == "core":
                if name not in CORE_TARGETS:
                    raise ValueError("第 1 层仅允许修改：" + "、".join(CORE_TARGETS))
                path = self.core / name
            else:
                if name.lower() == "readme.md":
                    raise ValueError("standards/README.md 仅作导航，不作为进化目标。")
                path = self.standards / name
        if not path.is_file():
            raise ValueError(f"进化目标不存在：{layer}:{normalized}")
        return path, f"{layer}:{normalized}", False

    def propose(
        self,
        checkpoint_path: Path,
        checkpoint_text: str,
        project: str,
        task: str,
        layer: str,
        target: str,
        title: str,
        signal: str,
        action: str,
        applicability: str,
        counterexample: str,
        verification: str,
        user_quote: str,
        signoff_quote: str,
        proposed_content: str,
        independent_cases: list[str] | None = None,
        before_example: str = "",
        after_example: str = "",
        regression_notes: str = "",
        allow_new: bool = False,
    ) -> dict:
        signoff = signoff_evidence(checkpoint_text, signoff_quote)
        user_quote = _text_field(user_quote, "user_quote")
        if user_quote not in checkpoint_text:
            raise ValueError("user_quote 必须是同一份进度与决策.md 中的连续原文；请先把真实批注记入断点。")
        cases = [_text_field(item, "independent_cases 条目", 1000) for item in (independent_cases or []) if str(item).strip()]
        before_example = str(before_example or "").strip()
        after_example = str(after_example or "").strip()
        regression_notes = str(regression_notes or "").strip()
        for value, label in ((title, "title"), (signal, "signal"), (action, "action"),
                             (applicability, "applicability"), (counterexample, "counterexample"),
                             (verification, "verification")):
            _text_field(value, label)
        proposed_content = str(proposed_content or "").replace("\r\n", "\n").strip() + "\n"
        if len(proposed_content.encode("utf-8")) > MAX_CONTENT_BYTES:
            raise ValueError("候选正文过长。")
        path, target_key, is_new = self._target(layer, target, allow_new)
        base_bytes = path.read_bytes() if path.is_file() else b""
        base_text = base_bytes.decode("utf-8-sig").replace("\r\n", "\n")
        if not is_new and proposed_content == base_text.strip() + "\n":
            raise ValueError("候选内容与当前版本相同，无需提出进化。")
        if is_new and layer != "skill":
            raise ValueError("仅允许申请新增技能候选。")
        if layer == "skill":
            front = proposed_content.split("---", 2)
            if len(front) < 3 or front[0].strip():
                raise ValueError("技能候选必须保留 YAML frontmatter。")
            fields = dict(
                re.findall(r"^(name|description):\s*(.+)$", front[1], flags=re.MULTILINE)
            )
            skill_name = target.split("/")[0]
            if fields.get("name") != skill_name or not fields.get("description"):
                raise ValueError("技能候选的 name 必须与目录一致，并保留单行 description。")
            if len(proposed_content.splitlines()) > 500:
                raise ValueError("技能候选超过 500 行，请拆分或精简。")
        checks = [
            {"name": "confirmed_signoff", "passed": True, "detail": f"已确认签发行：{signoff['lines']}"},
            {"name": "user_quote_in_checkpoint", "passed": True, "detail": "用户批注已在该需求断点留痕"},
            {"name": "scope_and_counterexample", "passed": True, "detail": "已声明适用条件与失效情形"},
        ]
        if layer == "core":
            passed = len(cases) >= 2
            checks.append({"name": "independent_cases>=2", "passed": passed,
                           "detail": f"独立案例 {len(cases)} 个；至少 2 个，建议来自不同项目"})
            if target == "个人产品判断准则.md":
                section_count = len(re.findall(r"^##\s+", proposed_content, flags=re.MULTILINE))
                passed = section_count <= 15
                checks.append({"name": "criteria_sections<=15", "passed": passed,
                               "detail": f"二级准则/章节 {section_count} 个，上限 15；优先合并而非堆叠"})
        else:
            passed = bool(before_example and after_example and regression_notes)
            checks.append({"name": "before_after_and_regression", "passed": passed,
                           "detail": "须提供修改前失败样例、修改后检查方式与回归结果"})
        if is_new:
            checks.append({"name": "new_skill_package_test", "passed": False,
                           "detail": "新增外围工具技能须先完成脚本封装与实测；本候选仅登记，暂不合入"})
        revision = _stamp(json.dumps({
            "layer": layer, "target": target_key, "title": title, "content": proposed_content,
            "cases": cases, "before": before_example, "after": after_example,
            "regression": regression_notes, "signoff": signoff,
        }, ensure_ascii=False, sort_keys=True).encode("utf-8"))
        candidate = {
            "id": "", "status": "ready_for_approval" if all(c["passed"] for c in checks) else "blocked",
            "revision": revision, "created_at": _now(), "project": project, "task": task,
            "checkpoint_path": str(checkpoint_path), "checkpoint_revision": _stamp(checkpoint_path.read_bytes()),
            "layer": layer, "target": target_key, "title": title, "signal": signal, "action": action,
            "applicability": applicability, "counterexample": counterexample, "verification": verification,
            "user_quote": user_quote, "signoff": signoff, "independent_cases": cases, "is_new": is_new,
            "before_example": before_example, "after_example": after_example, "regression_notes": regression_notes,
            "base_revision": NEW if is_new else _stamp(base_bytes), "proposed_content": proposed_content,
            "patch": "".join(difflib.unified_diff(
                base_text.splitlines(keepends=True), proposed_content.splitlines(keepends=True),
                fromfile=f"a/{target_key}", tofile=f"b/{target_key}", n=3,
            )), "checks": checks,
        }
        self.root.mkdir(parents=True, exist_ok=True)
        with FileLock(str(self.lock_path), timeout=8):
            ledger = self._load()
            seq = len(ledger["candidates"]) + 1
            candidate["id"] = f"EVO-{datetime.now(timezone.utc):%Y%m%d}-{seq:04d}-{revision[:8].upper()}"
            ledger["candidates"].append(candidate)
            self._save(ledger)
        return {key: value for key, value in candidate.items() if key != "proposed_content"}

    def list(self, candidate_id: str = "", include_content: bool = False) -> dict:
        ledger = self._load()
        candidates = [c for c in ledger["candidates"] if not candidate_id or c["id"] == candidate_id]
        if candidate_id and not candidates:
            raise ValueError("未找到该进化候选。")
        changes = [c for c in ledger["changes"] if not candidate_id or c["candidate_id"] == candidate_id]
        rows = []
        for candidate in candidates:
            row = dict(candidate)
            if not include_content:
                row.pop("proposed_content", None)
            path = self._target(candidate["layer"], candidate["target"].split(":", 1)[1], allow_new=True)[0]
            if path.is_file():
                row["target_current_revision"] = _stamp(path.read_bytes())
            else:
                row["target_current_revision"] = NEW if candidate.get("is_new") else None
            row["is_stale"] = row["target_current_revision"] not in (candidate["base_revision"], _stamp(candidate["proposed_content"].encode("utf-8")))
            rows.append(row)
        return {"candidates": rows, "changes": changes}

    def apply(self, candidate_id: str, expected_revision: str, approval_quote: str) -> dict:
        approval_quote = _text_field(approval_quote, "approval_quote", 2000)
        if not re.fullmatch(r"[0-9a-f]{64}", expected_revision or ""):
            raise ValueError("请传入 list_evolution 返回的候选 revision。")
        self.root.mkdir(parents=True, exist_ok=True)
        with FileLock(str(self.lock_path), timeout=8):
            ledger = self._load()
            candidate = next((c for c in ledger["candidates"] if c["id"] == candidate_id), None)
            if not candidate:
                raise ValueError("未找到该进化候选。")
            if candidate["revision"] != expected_revision:
                raise ValueError("候选版本已变化，请重新读取并确认。")
            if candidate["status"] != "ready_for_approval":
                raise ValueError(f"候选状态为 {candidate['status']}，不能合入。")
            if candidate.get("is_new"):
                raise ValueError("新增外围技能候选须完成脚本封装与实测后，另行走合入流程。")
            if approval_quote == candidate["signoff"]["quote"]:
                raise ValueError("合入进化候选需要用户对当前修改的独立批准，不能复用需求签发原话。")
            checkpoint = Path(candidate["checkpoint_path"])
            checkpoint_bytes = checkpoint.read_bytes() if checkpoint.is_file() else b""
            if _stamp(checkpoint_bytes) != candidate["checkpoint_revision"]:
                raise ValueError("需求断点在候选提出后已变化，请重新核对签发状态并提出候选。")
            signoff_evidence(checkpoint_bytes.decode("utf-8-sig"), candidate["signoff"]["quote"])
            path, target_key, _ = self._target(candidate["layer"], candidate["target"].split(":", 1)[1], allow_new=True)
            current = _stamp(path.read_bytes())
            if current != candidate["base_revision"]:
                raise ValueError("目标文件在候选提出后已变化，请基于最新内容重新提出。")
            new_bytes = candidate["proposed_content"].encode("utf-8")
            if _stamp(new_bytes) != _stamp(candidate["proposed_content"].encode("utf-8")):
                raise ValueError("候选内容校验失败。")
            folder = self.history / candidate_id
            _atomic_write(folder / "target.before.md", path.read_bytes())
            _atomic_write(folder / "target.applied.md", new_bytes)
            _atomic_write(path, new_bytes)
            change = {
                "id": f"CHG-{len(ledger['changes']) + 1:04d}-{datetime.now(timezone.utc):%Y%m%dT%H%M%SZ}", "candidate_id": candidate_id,
                "action": "apply", "target": target_key, "before_revision": current,
                "after_revision": _stamp(new_bytes), "approval_quote": approval_quote,
                "approved_at": _now(), "backup": str(folder / "target.before.md"),
            }
            ledger["changes"].append(change)
            candidate["status"] = "applied"
            candidate["applied_change_id"] = change["id"]
            self._save(ledger)
            return {"applied": True, "candidate": candidate_id, "change": change, "path": str(path)}

    def rollback(self, change_id: str, expected_revision: str, approval_quote: str) -> dict:
        approval_quote = _text_field(approval_quote, "approval_quote", 2000)
        if not re.fullmatch(r"[0-9a-f]{64}", expected_revision or ""):
            raise ValueError("请传入当前目标文件 revision。")
        with FileLock(str(self.lock_path), timeout=8):
            ledger = self._load()
            change = next((c for c in ledger["changes"] if c["id"] == change_id), None)
            if not change or change["action"] != "apply":
                raise ValueError("仅支持回滚 apply 变更。")
            candidate = next(c for c in ledger["candidates"] if c["id"] == change["candidate_id"])
            layer, name = change["target"].split(":", 1)
            path = self._target(layer, name)[0]
            current = _stamp(path.read_bytes())
            if current != expected_revision or current != change["after_revision"]:
                raise ValueError("当前目标版本与该变更结果不一致，不能直接回滚。")
            change_index = next(i for i, c in enumerate(ledger["changes"]) if c["id"] == change_id)
            later = [c for i, c in enumerate(ledger["changes"])
                     if c["target"] == change["target"] and i > change_index]
            if later:
                raise ValueError("该目标已有后续变更，请按逆序处理，避免覆盖新内容。")
            backup = Path(change["backup"])
            if not backup.is_file():
                raise ValueError("找不到合入前备份，无法自动回滚。")
            folder = self.history / change["candidate_id"]
            _atomic_write(folder / f"{change_id}.before-rollback.md", path.read_bytes())
            restored = backup.read_bytes()
            _atomic_write(path, restored)
            rollback_record = {
                "id": f"CHG-{len(ledger['changes']) + 1:04d}-{datetime.now(timezone.utc):%Y%m%dT%H%M%SZ}", "candidate_id": change["candidate_id"],
                "action": "rollback", "target": change["target"], "rollback_of": change_id,
                "before_revision": current, "after_revision": _stamp(restored),
                "approval_quote": approval_quote, "approved_at": _now(),
            }
            ledger["changes"].append(rollback_record)
            candidate["status"] = "rolled_back"
            self._save(ledger)
            return {"rolled_back": True, "change": rollback_record, "path": str(path)}
