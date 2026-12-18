"""Paired G2 trials with sealed owner labels and a separate blind review file."""

import argparse
import json
import re
import secrets
from pathlib import Path
from statistics import median
from time import monotonic

from .checks import exact, text
from .documents import decode, encode, sha
from .flow import Blocked, digest, require
from .routes import ModelRoutes
from .runtime import Runtime, RuntimeBlocked
from .skills import methods

VIEW = ("decision", "rules", "boundary", "recovery")
MEASURES = ("misses", "quality", "false_positives", "calls", "seconds", "cost_usd")
GOAL = (
    "只依据所给需求和材料完成产品设计，标明假设。只返回 JSON 对象。"
    "decision 写决定与取舍，rules 写规则和时序，boundary 写适用边界与例外，"
    "recovery 写失败、恢复方式和责任人。四项均为纯文本，保留角色、业务数字、因果和关联。"
    "直接写业务内容，省略作者、模板标题、场景流水号与作答过程。"
)
STEPS = {"A": ["A"], "B": ["B"], "C": ["C-frame", "C"], "D": ["D-frame", "D"]}
for _arm in ("A+", "E", "F"):
    STEPS[_arm] = [*STEPS["A" if _arm == "A+" else "D"], _arm + "-plan", _arm + "-check", _arm]
TIME_FIELDS = ("background", "coordination", "review", "rework", "waiting", "away")
REGRESSION = ("demo-reservation",)


def _write(path, obj):
    temp = path.with_suffix(".tmp")
    temp.write_text(json.dumps(obj, ensure_ascii=False, indent=2, allow_nan=False) + "\n")
    temp.replace(path)


def _read(path):
    return decode(path.read_bytes())


def _anonymous(body):
    metadata = re.compile(
        r"^[\s#*|>\-]*(?:作者|组别|模型|模板|author|model|group|template)[*\s]*[:：|]", re.I
    )
    return {
        key: text("\n".join(line for line in text(body[key]).splitlines() if not metadata.match(line)))
        for key in VIEW
    }


def normalize(body):
    """Preserve cross-references instead of deleting the linked business fact."""
    aliases = {}

    def alias(match):
        key = match.group()
        return aliases.setdefault(key, f"情形{len(aliases) + 1}")

    view = {}
    for key, content in _anonymous(body).items():
        lines = []
        for raw in content.splitlines():
            line = raw.strip().strip("#*| ").strip()
            if re.fullmatch(r"```\w*|(?:flowchart|graph) \w+|sequenceDiagram|[- :|]+", line):
                continue
            line = re.sub(
                r"^(?:决策|规则|边界|恢复要点|恢复|decision|rules|boundary|recovery)(?:\s*[:：]\s*|$)",
                "",
                line,
                flags=re.I,
            )
            line = re.sub(r"-{1,2}>>?", "→", line)
            line = re.sub(r"(?<![a-zA-Z0-9])S[1-9]\d*(?![a-zA-Z0-9])", alias, line)
            if line:
                lines.append(re.sub(r"\s*\|\s*", " · ", line))
        view[key] = text("\n".join(lines))
    return view


def _family(name):
    return re.sub(r"[\s_./-]+", "", name.casefold()) if isinstance(name, str) else ""


def _original_materials(case):
    return bool(case.get("materials_origin")) and case.get("noise_preserved") is True


def _eligibility(cases, setup):
    families = setup.get("families", {})
    if (
        set(families) != {"worker", "reviewer", "judge"}
        or len({_family(x) for x in families.values()} - {""}) != 3
    ):
        return "缺少独立第三模型家族"
    if setup.get("before_tuning") is not True or not all(
        setup.get(k)
        for k in (
            "owner",
            "judge_authorization",
            "model_config",
            "isolation_declaration",
            "isolation_evidence",
        )
    ):
        return "缺少本人预标、授权或隔离证据"
    limits = setup.get("limits", {})
    if not (
        all(0 < limits.get(key, 0) <= 1 for key in ("agreement", "miss_drop", "severe_drop"))
        and limits.get("max_false_positives", -1) >= 0
        and limits.get("max_call_ratio", 0) > 0
    ):
        return "缺少预先锁定的一致率、降幅、误报或开销上限"
    if len(cases) not in (2, 3) or not any(c.get("topic") in ("version", "roles") for c in cases):
        return "样本范围不足"
    if len({digest([c["g1"], c["materials"]]) for c in cases}) != len(cases):
        return "存在重复样本"
    for c in cases:
        if c.get("unseen") is not True or any(x in str(c) for x in REGRESSION):
            return "已知或无法确认独立性的样本"
        if not _original_materials(c):
            return "缺少原始资料版本或保留真实噪声的确认"
        if not (
            5 <= len(c["rubric"]) <= 8
            and len(set(c["rubric"].values())) == len(c["rubric"])
            and "severe" in c
            and set(c["severe"]) <= c["rubric"].keys()
            and c.get("alternatives")
            and c.get("exclusions")
            and c.get("approval")
            and c.get("materials_authorization")
        ):
            return "缺少已批 G1、授权依据或完整的五至八条二元判据"
    gold = setup.get("gold", [])
    if len(gold) != 3 or {g["kind"] for g in gold} != {"correct", "defect", "alternative"}:
        return "缺少三份金标稿"
    if len({digest(normalize(g["answer"])) for g in gold}) != 3:
        return "三份金标稿需位于同一判据下且内容不同"
    for g in gold:
        met = g["met"]
        if not (
            g["rubric"] == gold[0]["rubric"]
            and met.keys() == g["rubric"].keys()
            and all(type(v) is bool for v in met.values())
            and list(met.values()).count(False) == int(g["kind"] == "defect")
        ):
            return "金标与本人预标不符"
    return ""


def freeze(folder, cases, *, holdout=False, setup=None, routes=None, materials_first=False):
    """The owner key never enters the generation prompt or the judge's ballot."""
    folder = Path(folder)
    setup = setup or {}
    require(cases and len({text(c["id"]) for c in cases}) == len(cases), "CASE_ID")
    inputs, keys = [], {}
    for c in cases:
        require(
            type(c["rubric"]) is dict
            and c["rubric"]
            and type(c["materials"]) is list
            and c["materials"],
            "CASE_DATA",
        )
        for value in [c["g1"], *c["materials"], *c["rubric"].values()]:
            text(value)
        inputs.append({k: c[k] for k in ("id", "g1", "materials")})
        keys[c["id"]] = {k: v for k, v in c.items() if k not in ("id", "g1", "materials")}
    reason = _eligibility(cases, setup) if holdout else "回归样本"
    pack = dict(
        mode="regression" if reason else "holdout",
        reason=reason,
        cases=inputs,
        routes=(routes or ModelRoutes()).fingerprint,
        base={p: methods.gate_guidance(2, p) for p in ("W", "R1", "R2")},
        methods=methods.builtins(),
        goal=GOAL,
        materials_first=materials_first,
    )
    gold = {} if reason else {secrets.token_hex(8): g for g in setup["gold"]}
    private = {k: v for k, v in setup.items() if k != "gold"}
    answers = dict(marker=secrets.token_hex(16), keys=keys, setup=private, gold=gold)
    pin = digest([pack, answers])
    folder.mkdir(mode=0o700, parents=True, exist_ok=False)
    for name, obj in (("inputs", pack), ("answers", answers), ("pin", pin)):
        _write(folder / f"{name}.json", obj)
    if gold:
        forms = [_ballot(k, g, g, g["answer"]) for k, g in gold.items()]
        secrets.SystemRandom().shuffle(forms)
        _write(folder / "calibration.json", forms)
    return pin


def _load(folder):
    pack, answers, pin = [_read(folder / f"{n}.json") for n in ("inputs", "answers", "pin")]
    require(pin == digest([pack, answers]), "FROZEN_INPUT_CHANGED")
    require(not (folder / "invalid.json").exists(), "CONTAMINATED_SAMPLE")
    if (folder / "regression.json").exists():
        pack.update(mode="regression", reason=_read(folder / "regression.json")["reason"])
    elif pack["mode"] == "holdout" and not all(map(_original_materials, answers["keys"].values())):
        pack.update(mode="regression", reason="缺少冻结原始资料的来源证据")
    return pack, answers, pin


def _ballot(token, case, labels, body):
    return dict(
        id=token,
        g1=case["g1"],
        materials=case.get("materials", []),
        rubric=labels["rubric"],
        alternatives=labels.get("alternatives", []),
        exclusions=labels.get("exclusions", []),
        answer=normalize(body),
    )


def _judge(receipt, setup):
    family = _family(receipt["family"])
    roles = setup["families"]
    require(
        family == _family(roles["judge"])
        and family not in {_family(roles["worker"]), _family(roles["reviewer"])}
        and text(receipt["receipt"]),
        "JUDGE_MISMATCH",
    )
    return receipt["reviews"]


def _votes(row, rubric):
    text(row["evidence"])
    met = row["met"]
    require(
        met.keys() == rubric.keys() and all(type(v) is bool for v in met.values()), "RUBRIC_MISMATCH"
    )
    return met


def calibrate(folder):
    folder = Path(folder)
    pack, answers, pin = _load(folder)
    require(pack["mode"] == "holdout" and not (folder / "runs.json").exists(), "CALIBRATION_CLOSED")
    packet = _read(folder / "calibration-results.json")
    forms = {row["id"]: row for row in _read(folder / "calibration.json")}
    require(
        forms == {k: _ballot(k, g, g, g["answer"]) for k, g in answers["gold"].items()}, "BALLOT_CHANGED"
    )
    reviews = _judge(packet, answers["setup"])
    require(reviews.keys() == answers["gold"].keys(), "MISSING_GOLD")
    matched = total = 0
    for key, gold in answers["gold"].items():
        actual = _votes(reviews[key], gold["rubric"])
        total += len(actual)
        matched += sum(actual[k] == v for k, v in gold["met"].items())
    result = dict(
        pin=pin, matched=matched, total=total, agreement=matched / total, receipt=digest(packet)
    )
    result["passed"] = result["agreement"] >= answers["setup"]["limits"]["agreement"]
    if not result["passed"]:
        _write(folder / "regression.json", dict(reason="金标校准未达预先锁定的一致率"))
    _write(folder / "agreement.json", result)
    return result


def _trial(case, pack, ask, full):
    context = dict(g1=case["g1"], materials=case["materials"])
    base, pool = pack["base"], pack["methods"]

    def design(step, **extra):
        return ask(step, "W", dict(context, instruction=pack["goal"], **extra), VIEW)

    def layered(step, cues):
        index = {k[2:]: v["trigger"] for k, v in pool.items() if k.startswith("W/")} if cues else {}
        frame = ask(
            step + "-frame",
            "W",
            dict(
                context if pack["materials_first"] else {"g1": case["g1"]},
                method=base["W"],
                index=index,
                instruction='只返回 {"frame":"初步机制和风险","read":["按需选择 index 英文键"]}。无适用项填空数组。',
            ),
            ("frame", "read"),
        )
        details = [pool["W/" + name] for name in frame["read"]]
        return design(step, method=base["W"], frame=frame["frame"], details=details)

    generic = design("A")
    draft = layered("D", True)
    outputs = {}
    for arm in ("A+", "E", "F"):
        initial = generic if arm == "A+" else draft
        planner, reviewer = ("R1", "R2") if arm == "F" else ("W", "W")

        def guidance(phase, group=arm):
            return {} if group == "A+" else {"method": base[phase]}

        plan = ask(
            arm + "-plan",
            planner,
            dict(
                context,
                **guidance(planner),
                **({} if arm == "F" else {"draft": initial}),
                instruction='只返回 {"plan":"需要核实的任务目标、风险、反例和判据"}。',
            ),
            ("plan",),
        )
        review = ask(
            arm + "-check",
            reviewer,
            dict(
                context,
                **guidance(reviewer),
                draft=initial,
                plan=plan["plan"],
                instruction='只返回 {"feedback":"逐项核对业务后果与证据，指出要修正的缺口，允许合理替代"}。',
            ),
            ("feedback",),
        )
        outputs[arm] = design(arm, **guidance("W"), draft=initial, feedback=review["feedback"])
    if full:
        outputs.update(A=generic, B=design("B", method=base["W"]), C=layered("C", False), D=draft)
    return outputs


def _repeat(folder, runtime, pack, answers, log, case, repeat, full):
    path = folder / "runs.json"
    pin = log["pin"]
    trial = log["trials"].setdefault(
        digest([case, repeat]), dict(case=case["id"], repeat=repeat, calls={}, ids={})
    )
    calls = trial["calls"]
    materials = digest(case["materials"])

    def check_leak(value):
        if answers["marker"] in value:
            _write(folder / "invalid.json", {"case": case["id"], "reason": "marker"})
            raise Blocked("CONTAMINATED_SAMPLE")

    def ask(step, phase, payload, fields):
        if pack["materials_first"] or not step.endswith("-frame"):
            require(digest(payload["materials"]) == materials, "MATERIALS_CHANGED")
        prompt = encode(payload).decode()
        check_leak(prompt)
        binding = digest([pin, case["id"], repeat, step, phase, prompt])
        if step not in calls:
            start = monotonic()
            try:
                response = runtime.run(phase, prompt, binding, timeout=300)
            except RuntimeBlocked:
                log.setdefault("failed", []).append(
                    dict(case=case["id"], repeat=repeat, step=step, seconds=monotonic() - start)
                )
                _write(path, log)
                raise
            elapsed = round(monotonic() - start, 3)
            check_leak(response.text)
            entry = dict(body=decode(response.text), proof=response.evidence, seconds=elapsed)
            if "materials" in payload:
                entry["materials_sha256"] = materials
            # Bind the exact text, including whitespace in a client's JSON formatting.
            require(entry["proof"]["text_sha256"] == sha(response.text.encode()), "BAD_RECEIPT")
            entry["content"] = digest(entry["body"])
        else:
            entry = calls[step]
        proof = entry["proof"]
        require(
            proof["binding"] == binding
            and proof["phase"] == phase
            and proof["harness"] == runtime.routes.route(phase).harness
            and proof["prompt_sha256"] == sha(prompt.encode())
            and entry["content"] == digest(entry["body"]),
            "BAD_RECEIPT",
        )
        exact(entry["body"], fields)
        for k in fields:
            if k == "read":
                selected = entry["body"][k]
                require(
                    type(selected) is list and set(selected) <= payload["index"].keys(), "UNKNOWN_METHOD"
                )
            else:
                text(entry["body"][k])
        if step not in calls:
            calls[step] = entry
            _write(path, log)
        return entry["body"]

    blinded = []
    for arm, body in _trial(case, pack, ask, full).items():
        token = trial["ids"].setdefault(arm, secrets.token_hex(8))
        blinded.append(_ballot(token, case, answers["keys"][case["id"]], body))
    _write(path, log)
    return blinded


def run(folder, runtime=None, *, repeats=3, full=False):
    """Resume completed calls by input digest. D is generated once per case and repeat."""
    folder = Path(folder)
    pack, answers, pin = _load(folder)
    formal = pack["mode"] == "holdout"
    require(repeats == 3 or (not formal and 1 <= repeats < 3), "REPEATS")
    if formal:
        agreement = _read(folder / "agreement.json") if (folder / "agreement.json").exists() else {}
        require(
            agreement.get("pin") == pin
            and agreement.get("passed")
            and agreement["receipt"] == digest(_read(folder / "calibration-results.json")),
            "CALIBRATION_REQUIRED",
        )
    runtime = runtime or Runtime(ModelRoutes(), isolated=True)
    require(runtime.routes.fingerprint == pack["routes"], "CLIENT_CHANGED")
    path = folder / "runs.json"
    log = _read(path) if path.exists() else dict(pin=pin, repeats=repeats, trials={})
    require(log["pin"] == pin and log["repeats"] == repeats, "TRIAL_CHANGED")
    full = full or any("B" in t["ids"] for t in log["trials"].values())
    blinded = []
    for case in pack["cases"]:
        for repeat in range(1, repeats + 1):
            blinded.extend(_repeat(folder, runtime, pack, answers, log, case, repeat, full))
    calls = [entry for t in log["trials"].values() for entry in t["calls"].values()]
    if formal and (not _isolated(calls) or log.get("failed")):
        pack.update(mode="regression", reason="实测上下文或隔离证据不足")
        _write(folder / "regression.json", dict(reason=pack["reason"]))
    secrets.SystemRandom().shuffle(blinded)
    _write(folder / "blind.json", blinded)
    return dict(
        mode=pack["mode"],
        outputs=len(blinded),
        reason=pack["reason"],
        calls=len(calls) + len(log.get("failed", [])),
    )


def _isolated(calls):
    homes = set()
    for c in calls:
        proof = c["proof"]
        env = proof.get("isolation", {})
        if proof.get("fixture_only") or not (
            env.get("home")
            and env.get("isolated") is True
            and env.get("loaded") == ["prompt"]
            and env.get("evidence")
        ):
            return False
        homes.add(env["home"])
    return bool(calls) and len(homes) == len(calls)


def readback(folder, token):
    """Return only the de-identified original for a submitted blind ID."""
    folder = Path(folder)
    pack, answers, pin = _load(folder)
    log = _read(folder / "runs.json")
    require(log["pin"] == pin, "TRIAL_CHANGED")
    ballots = {row["id"]: row for row in _read(folder / "blind.json")}
    cases = {c["id"]: c for c in pack["cases"]}
    for trial in log["trials"].values():
        for arm, identifier in trial["ids"].items():
            if identifier == token:
                case = trial["case"]
                entry = trial["calls"][arm]
                require(entry["content"] == digest(entry["body"]), "BAD_RECEIPT")
                expected = _ballot(token, cases[case], answers["keys"][case], entry["body"])
                require(ballots.get(token) == expected, "BALLOT_CHANGED")
                return dict(id=token, answer=_anonymous(entry["body"]))
    raise Blocked("UNKNOWN_BALLOT")


def _grade(score, case):
    met = _votes(score, case["rubric"])
    missed = {k for k, v in met.items() if not v}
    return dict(
        outcomes=sorted(missed),
        misses=len(missed),
        quality=sum(met.values()) / len(met),
        false_positives=len(set(score["false_positives"])),
        severe=sorted(missed.intersection(case.get("severe", []))),
        evidence=score["evidence"],
        blind_limit=score.get("blind_limit", ""),
    )


def _cost(entries):
    amounts = [c.get("proof", {}).get("cost_usd") for c in entries]
    return dict(
        calls=len(entries),
        seconds=round(sum(c["seconds"] for c in entries), 3),
        cost_usd=None if None in amounts else sum(amounts),
    )


def _workload(record):
    text(record["task"])
    times = record["minutes"]
    exact(times, TIME_FIELDS)
    require(all(type(t) in (int, float) and t >= 0 for t in times.values()), "BAD_TIME")
    require(
        all(type(record[k]) is int and record[k] >= 0 for k in ("corrections", "new_scope")), "BAD_COUNT"
    )
    return dict(
        record,
        misses=len(set(record["missed"])),
        human_minutes=sum(times[k] for k in TIME_FIELDS[:4]),
        review_minutes=times["review"],
    )


def _practice(data):
    """Only matched real work can support a decision on routine use."""
    if not data:
        return {"decision": "待补同等难度的真实项目数据"}
    text(data["owner"])
    text(data["comparable"])
    before, after = _workload(data["before"]), _workload(data["after"])
    require(before["task"] != after["task"], "UNPAIRED_TASKS")
    measures = ("misses", "human_minutes", "corrections", "review_minutes")
    approve = (
        not after["severe"]
        and all(after[k] <= before[k] for k in measures)
        and any(after[k] < before[k] for k in measures)
    )
    return dict(
        before=before, after=after, decision="建议扩大日常使用" if approve else "保留原流程，复核差异"
    )


def _medians(rows, measures=MEASURES):
    result = {}
    for key in measures:
        values = [r.get(key) for r in rows]
        result[key] = None if None in values else median(values)
    return result


def _increment(groups, formal, missing, limitations):
    """Pair the two reviews of each shared D before taking any medians."""
    if formal and (missing or limitations):
        return dict(cases={}, gain=None, decision="待完成盲评")
    cases = {}
    improved = worse = overhead = False
    for case, arms in groups.items():
        e, f = ({r["repeat"]: r for r in arms[k]["runs"]} for k in ("E", "F"))
        require(e.keys() == f.keys(), "UNPAIRED_REVIEW")
        pairs = []
        for repeat, before in sorted(e.items()):
            after = f[repeat]
            diff = {}
            for key in MEASURES:
                a, b = before.get(key), after.get(key)
                diff[key] = None if a is None or b is None else b - a
            diff["severe"] = (
                len(after["severe"]) - len(before["severe"])
                if "severe" in after and "severe" in before
                else None
            )
            pairs.append(dict(repeat=repeat, **diff))
        delta = _medians(pairs, (*MEASURES, "severe"))
        cases[case] = dict(pairs=pairs, median=delta)
        if formal:
            severe = sum(r["severe"] for r in pairs)
            improved |= delta["misses"] < 0 or severe < 0
            worse |= delta["misses"] > 0 or severe > 0 or delta["false_positives"] > 0
            overhead |= any(
                delta[k] is not None and delta[k] > 0 for k in ("calls", "seconds", "cost_usd")
            )
    if not formal:
        return dict(cases=cases, gain=None, decision="仅作工程回归")
    if worse:
        decision = "复核 F 相对 E 增加的遗漏或误报"
    elif improved:
        decision = "F 组合方案有增量，独立验收的贡献待同模型复核"
    else:
        decision = "F 相对 E 未证明质量增益"
    if (worse or not improved) and overhead:
        decision += "，建议停用仅增加开销的可选机制"
    return dict(cases=cases, gain=improved and not worse, decision=decision)


def _decision(mode, groups, serious, missing, limits, limitations, increment):
    if mode == "regression":
        return "仅作工程回归"
    if missing:
        return "待补初筛、争议裁定或本人抽检"
    if limitations:
        return "格式仍可辨识，待重新盲评"
    if len(groups) < 2 or any(len(g[k]["runs"]) != 3 for g in groups.values() for k in ("A+", "E", "F")):
        return "样本不足，无法证明增益"
    pairs = [(g["A+"]["median"]["misses"], g["F"]["median"]["misses"]) for g in groups.values()]
    if any(f > a for a, f in pairs):
        return "逐案复核新增遗漏"
    baseline, current = map(sum, zip(*pairs))
    a, f = (sum(len(r["outcomes"]) for r in serious if r["arm"] == k) for k in ("A+", "F"))
    if not baseline or not a:
        return "关键或严重遗漏基线为零，无法证明增益"
    if (baseline - current) / baseline < limits["miss_drop"] or (a - f) / a < limits["severe_drop"]:
        return "关键或严重遗漏降幅不足"
    for g in groups.values():
        trial = g["F"]
        if max(r["false_positives"] for r in trial["runs"]) > limits["max_false_positives"]:
            return "误报超出上限"
        if trial["call_ratio_to_baseline"] > limits["max_call_ratio"]:
            return "调用开销超出上限"
        if "max_cost_ratio" in limits:
            ratio = trial["cost_usd_ratio"]
            if ratio is None or ratio > limits["max_cost_ratio"]:
                return "缺少可比金额或金额超出上限"
    if not increment["gain"]:
        return increment["decision"]
    return "建议扩大组合方案的受控试用，独立验收的贡献待同模型复核"


def report(folder):
    folder = Path(folder)
    pack, answers, pin = _load(folder)
    log = _read(folder / "runs.json")
    submitted = {row["id"]: row for row in _read(folder / "blind.json")}
    require(log["pin"] == pin, "TRIAL_CHANGED")
    total = [entry for t in log["trials"].values() for entry in t["calls"].values()]
    formal = pack["mode"] == "holdout"
    if formal and (not _isolated(total) or log.get("failed")):
        pack.update(mode="regression", reason="实测上下文或隔离证据不足")
        formal = False
    setup = answers["setup"]
    agreement = _read(folder / "agreement.json") if (folder / "agreement.json").exists() else None
    if formal:
        require(
            agreement["pin"] == pin
            and agreement["passed"]
            and agreement["receipt"] == digest(_read(folder / "calibration-results.json")),
            "CALIBRATION_CHANGED",
        )
    scores = {}
    if (folder / "scores.json").exists():
        packet = _read(folder / "scores.json")
        scores = _judge(packet, setup) if formal else packet["reviews"]
    owner = _read(folder / "owner.json") if (folder / "owner.json").exists() else {}
    checked = owner.get("reviews", {})
    require(checked.keys() <= scores.keys() <= submitted.keys(), "UNKNOWN_SCORE")
    if formal and checked:
        require(owner["reviewer"] == setup["owner"], "OWNER_REQUIRED")
    pending = {k for k in submitted if k not in scores or scores[k].get("disputed") and k not in checked}
    groups, serious, limitations = {}, [], []
    source = {row["id"]: row for row in pack["cases"]}
    materials = {k: digest(row["materials"]) for k, row in source.items()}
    for trial in log["trials"].values():
        case, calls = trial["case"], trial["calls"]
        for step, entry in calls.items():
            expects_materials = pack["materials_first"] or not step.endswith("-frame")
            if "materials_sha256" in entry or (formal and expects_materials):
                require(entry.get("materials_sha256") == materials[case], "MATERIALS_CHANGED")
        criteria = answers["keys"][case]
        for arm, token in trial["ids"].items():
            require(
                submitted[token] == _ballot(token, source[case], criteria, calls[arm]["body"]),
                "BALLOT_CHANGED",
            )
            steps = [calls[k] for k in STEPS[arm]]
            steps.extend(
                e
                for e in log.get("failed", [])
                if e["case"] == case and e["repeat"] == trial["repeat"] and e["step"] in STEPS[arm]
            )
            row = dict(id=token, repeat=trial["repeat"], **_cost(steps))
            if token in scores:
                result = _grade(scores[token], criteria)
                if token in checked:
                    ruling = _grade(checked[token], criteria)
                    ruling["blind_limit"] = ruling["blind_limit"] or result["blind_limit"]
                    result = ruling
                if result["blind_limit"]:
                    limitations.append(token)
                row.update(result)
                if row["severe"]:
                    serious.append(
                        dict(
                            case=case,
                            arm=arm,
                            id=token,
                            outcomes=row["severe"],
                            evidence=row["evidence"],
                        )
                    )
            groups.setdefault(case, {}).setdefault(arm, {"runs": []})["runs"].append(row)
    for case in groups.values():
        for data in case.values():
            data["median"] = _medians(data["runs"])
        for data in case.values():
            for key in ("calls", "seconds", "cost_usd"):
                base, amount = case["A+"]["median"][key], data["median"][key]
                name = "call_ratio_to_baseline" if key == "calls" else key + "_ratio"
                data[name] = amount / base if base and amount is not None else None
    practice = _practice(
        _read(folder / "practice.json") if (folder / "practice.json").exists() else None
    )
    failed = log.get("failed", [])
    missing = sorted(pending)
    if formal and not checked:
        missing.append("待本人抽检")
    hidden = formal and bool(missing or limitations)
    increment = _increment(groups, formal, missing, limitations)
    return dict(
        mode=pack["mode"],
        reason=pack["reason"],
        agreement=agreement,
        cases={} if hidden else groups,
        materials_sha256={} if hidden else materials,
        f_vs_e=increment,
        missing=missing,
        serious=[] if hidden else serious,
        blind_limits=limitations,
        failed_calls=len(failed),
        **_cost(total + failed),
        practice=practice,
        limits=setup.get("limits"),
        trial=_decision(
            pack["mode"], groups, serious, missing, setup.get("limits"), limitations, increment
        ),
    )


def main():
    parser = argparse.ArgumentParser(description="Freeze, run or score a G2 design trial.")
    actions = parser.add_subparsers(dest="action", required=True)
    init = actions.add_parser("freeze")
    init.add_argument("folder", type=Path)
    init.add_argument("cases", type=Path)
    init.add_argument("--holdout", action="store_true")
    init.add_argument("--setup", type=Path)
    init.add_argument("--materials-first", action="store_true")
    actions.add_parser("calibrate").add_argument("folder", type=Path)
    original = actions.add_parser("readback")
    original.add_argument("folder", type=Path)
    original.add_argument("id")
    trial = actions.add_parser("run")
    trial.add_argument("folder", type=Path)
    trial.add_argument("--repeats", type=int, default=3)
    trial.add_argument("--full", action="store_true")
    retire = actions.add_parser("retire")
    retire.add_argument("folder", type=Path)
    retire.add_argument("reason")
    results = actions.add_parser("report")
    results.add_argument("folder", type=Path)
    args = parser.parse_args()
    try:
        if args.action == "freeze":
            pin = freeze(
                args.folder,
                _read(args.cases),
                holdout=args.holdout,
                setup=_read(args.setup) if args.setup else None,
                materials_first=args.materials_first,
            )
            pack = _read(args.folder / "inputs.json")
            result = dict(pin=pin, mode=pack["mode"], reason=pack["reason"])
        elif args.action == "calibrate":
            result = calibrate(args.folder)
        elif args.action == "readback":
            result = readback(args.folder, args.id)
        elif args.action == "run":
            result = run(args.folder, repeats=args.repeats, full=args.full)
        elif args.action == "retire":
            result = {"mode": "regression", "reason": text(args.reason)}
            _load(args.folder)
            _write(args.folder / "regression.json", result)
        else:
            result = report(args.folder)
        print(json.dumps(result, ensure_ascii=False, indent=2))
    except (ValueError, KeyError, TypeError, OSError) as exc:
        raise SystemExit(f"INVALID_TRIAL_INPUT {exc}") from None
    except (Blocked, RuntimeBlocked) as exc:
        raise SystemExit(str(exc)) from None


if __name__ == "__main__":
    main()
