"""Compose the reviewable package from the active G1–G3 ledger snapshots.

Only files in the assembled candidate go to recipients. Source pins and the
worker's delta stay in the vault for replay when signing the same package.
"""

import re
from copy import deepcopy
from html import escape

from . import checks
from .documents import mermaid_sources, sha
from .flow import digest, require

TEMPLATE = "pm.assembly/1"
SCENARIOS = ("编号", "规则", "角色", "前提", "事件", "预期", "影响", "恢复")
PAGES = ("编号", "名称", "上级", "类型", "入口", "操作", "锚点", "场景")


def _table(body, columns, prefix):
    rows = [
        tuple(cell.strip() for cell in line.strip().strip("|").split("|"))
        for line in body.splitlines()
        if "|" in line
    ]
    require(
        len(rows) >= 3
        and rows[0] == columns
        and len(rows[1]) == len(columns)
        and all(re.fullmatch(r":?-+:?", cell) for cell in rows[1]),
        "TABLE " + "|".join(columns),
    )
    result = {}
    for row in rows[2:]:
        key = row[0]
        require(
            len(row) == len(columns)
            and all(row)
            and key not in result
            and re.fullmatch(prefix + r"[1-9]\d*", key),
            "TABLE_ROW " + key,
        )
        result[key] = row[1:]
    return result


def scenarios(text):
    return _table(text, SCENARIOS, "S")


def pages(text):
    rows = _table(text, PAGES, "P")
    seen = set()
    for key, (_, parent, *_) in rows.items():
        if re.fullmatch(r"P[0-9]+", parent):
            require(parent in seen, "G3/map.md PARENT " + key)
        else:
            require(all(part.strip() for part in parent.split("/")), "G3/map.md MENU " + key)
        seen.add(key)
    return rows


def _ids(cell):
    return [s.strip() for s in re.split("[,，、]", cell)]


def _sections(text, prefix):
    parts = re.split(r"(?m)^##[ \t]+(" + prefix + r"[1-9]\d*)[ \t]*\r?$", text)
    keys = parts[1::2]
    require(
        not parts[0].strip().lstrip("#").strip() or parts[0].strip().startswith("# "),
        "SECTION_HEADER " + prefix,
    )
    require(len(set(keys)) == len(keys), "DUPLICATE_SECTION " + prefix)
    sections = {key: checks.text(body) for key, body in zip(keys, parts[2::2])}
    if prefix == "P":
        # Preserve line endings, nested markup and trailing whitespace for amendment checks.
        return sections
    return {k: v.strip() for k, v in sections.items()}


def _diagram(body, name):
    for code in mermaid_sources(body):
        if re.match(r"(?:" + name + r")\b", code) and len(code.splitlines()) > 1:
            break
    else:
        require(False, "DIAGRAM " + name)
    require(re.sub(r"```mermaid[\s\S]*?```", "", body).strip(), "DIAGRAM_NOTES " + name)
    return "```mermaid\n" + code + "\n```"


def validate(data, gate, upstream=None):
    files = data["files"]
    if gate == 1:
        if "flow.md" in files:
            _diagram(files["flow.md"], "flowchart|graph")
        elif fences := re.findall(r"(?m)^```mermaid\b", files["scope.md"]):
            require(len(fences) == 1, "G1/scope.md MULTIPLE_DIAGRAMS")
            _diagram(files["scope.md"], "flowchart|graph")
    elif gate == 2:
        _diagram(files["sequence.md"], "sequenceDiagram")
        rows = scenarios(files["scenarios.md"])
        ids = {key for row in rows.values() for key in _ids(row[0])}
        rules = {rule["id"] for rule in data["rules"]}
        require(ids == rules, f"G2/scenarios.md RULES {sorted(ids ^ rules)}")
    elif gate == 3:
        paths = pages(files["map.md"])
        controls = _sections(files["controls.md"], "P")
        require(list(controls) == list(paths), "G3/controls.md PAGE_ORDER " + ",".join(paths))
        ids = {sid for path in paths.values() for sid in _ids(path[-1])}
        if upstream:
            rows = scenarios(upstream["files"]["scenarios.md"])
            covered = {key for row in rows.values() for key in _ids(row[0])}
            require(covered == {r["id"] for r in data["rules"]}, "G2_SCENARIO_REQUIRED")
            expected = set(rows)
            require(ids == expected, f"G2/scenarios.md -> G3/map.md {sorted(ids ^ expected)}")
        if "demo.md" in files:
            for key, (_, _, kind, _, _, anchor, _) in paths.items():
                require(kind == "节点" and anchor == "-", "G3/map.md NODE " + key)
            for sid in sorted(ids):
                require(
                    re.search(rf"(?<![A-Za-z0-9]){sid}(?!\d)", files["demo.md"]),
                    "G3/demo.md MISSING_SCENARIO " + sid,
                )
        else:
            from .preview.generic import validate_scenarios

            validate_scenarios(data)
    else:
        meta = data["assembly"]
        checks.exact(meta, ("template", "versions", "sources", "delta", "cases", "outputs"))
        require(meta["template"] == TEMPLATE, "ASSEMBLY_VERSION")
        validate_package(files, meta["outputs"], meta["cases"])


def validate_package(files, outputs, case_hashes):
    """Available without the task's internal judgments or worker summary."""
    names = set(checks.required_files(4, files, workflow="v2"))
    require(
        files.keys() in (names, names | {"guide.md"}) and outputs.keys() == files.keys(),
        "INVALID_FILES",
    )
    cases = _sections(files["acceptance.md"], "S")
    for sid, expected in case_hashes.items():
        require(
            sid in cases and sha(cases[sid].encode()) == expected,
            f"G2/scenarios.md {sid} -> acceptance.md FROZEN_CASE_CHANGED",
        )
    require(cases.keys() == case_hashes.keys(), "UNAPPROVED_SCENARIO")
    for name, body in files.items():
        require(sha(body.encode()) == outputs.get(name), "FILE_CHANGED " + name)
        if name.endswith(".md"):
            for link in re.findall(r"\]\(([^)\s]+)", body):
                require(
                    link.partition("#")[0] in files or link.startswith("#"), "OFFLINE_LINK " + name
                )


def _relations(paths, scenarios_by_id):
    """The editable G3 map is the single input to both chart and test paths."""
    graph = ["```mermaid", "flowchart LR"]
    steps = {sid: [] for sid in scenarios_by_id}
    menus = {}
    for key, (title, parent, kind, entry, action, _, ids) in paths.items():
        graph.append(f'  {key}["{escape(title)} · {kind}"]')
        if parent not in paths:
            parent_id, path = None, ()
            for part in parent.split("/"):
                path += (part.strip(),)
                if path not in menus:
                    menus[path] = f"M{len(menus) + 1}"
                    graph.append(f'  {menus[path]}["{escape(path[-1])}"]')
                    if parent_id:
                        graph.append(f"  {parent_id} --> {menus[path]}")
                parent_id = menus[path]
            parent = parent_id
        graph.append(f'  {parent} -->|"{escape(entry)}"| {key}')
        for sid in _ids(ids):
            steps[sid].append(f"{key} {title} · {action}")
            graph.append(f'  {key} -->|"{escape(action)}"| {sid}')
    for sid, (_, _, _, event, _, _, _) in scenarios_by_id.items():
        graph.append(f'  {sid}["{sid} {escape(event)}"]')
    graph.append("```")
    return "\n".join(graph), steps


def _prose(text, rules):
    """Keep signed prose, moving standalone rule anchors to the common rule table."""
    anchors = {checks._quote(rule) for rule in rules}
    return "\n".join(
        line for line in text.splitlines() if line.strip().lstrip("-*+ ") not in anchors
    ).strip()


def _guide(rows, steps):
    by_role = {}
    for sid, (_, role, condition, event, result, _, recovery) in rows.items():
        by_role.setdefault(role, []).append(
            f"### {sid} {event}\n\n{condition}\n\n"
            + "\n".join(f"{i}. {step}" for i, step in enumerate(steps[sid], 1))
            + f"\n\n{result}。{recovery}"
        )
    return (
        "# 操作指南\n\n"
        + "\n\n".join(
            f"## {role}\n\n" + "\n\n".join(sections) for role, sections in by_role.items()
        )
        + "\n"
    )


def acceptance_limits(scope):
    """Keep explicit applicability notes even on legacy unnumbered briefs."""
    prose = re.sub(r"```[\s\S]*?```", "", scope)
    return list(
        dict.fromkeys(
            m[1].strip()
            for m in re.finditer(
                r"(?m)^\s*(?:[-*+] )?(?:现状限定|适用范围|范围约束|适用边界|验收范围|试点范围|业务边界|本期范围)[：:]([^\n]+)",
                prose,
            )
            if m[1].strip()
        )
    )


def compose(prior, delta, *, carry_limits=True):
    """No file lookup, guessing a revision or model call during composition."""
    require(len(prior) == 3, "INCOMPLETE_CHAIN")
    checks.exact(
        delta,
        {"summary", "cases", "rollout"}
        | ({"guide"} if isinstance(delta, dict) and "guide" in delta else set()),
    )
    checks.text(delta["summary"])
    require(
        type(delta.get("guide", False)) is bool and isinstance(delta["rollout"], str), "BAD_DELTA"
    )
    for gate, item in enumerate(prior, 1):
        checks.candidate(
            item,
            gate,
            {r["source"] for r in item["rules"]},
            [p["rules"] for p in prior[: gate - 1]],
            workflow="v2",
            upstream=prior[1] if gate == 3 else None,
        )

    demand, design, experience = (item["files"] for item in prior)
    rows = scenarios(design["scenarios.md"])
    require(
        type(delta["cases"]) is dict and delta["cases"].keys() <= rows.keys(), "UNKNOWN_SCENARIO"
    )
    for value in delta["cases"].values():
        checks._rule_text(value)
    rules = prior[2]["rules"]
    paths = pages(experience["map.md"])
    controls = _sections(experience["controls.md"], "P")
    graph, steps = _relations(paths, rows)
    demo = "demo.md" in experience
    entry = "[场景演示](demo.md)" if demo else "[交互原型](prototype.html)"

    intro = [_prose(demand["scope.md"], rules)]
    scope_destinations = ["prd.md"]
    review_flow = []
    if "flow.md" in demand:
        # Preserve the exact composition of packages already approved with a separate flow.
        intro.extend(
            [
                _prose(demand["facts.md"], rules),
                "## 业务流程",
                "[可编辑图源](flow.md)",
                demand["flow.md"],
            ]
        )
        review_flow = ["### 业务流程", _diagram(demand["flow.md"], "flowchart|graph")]
    elif mermaid_sources(demand["scope.md"]):
        review_flow = ["[业务流程](prd.md#背景与目标)"]
        scope_destinations.append("acceptance.md")

    prd = [
        "# 产品需求规格",
        "## 背景与目标",
        *intro,
        "## 产品设计",
        _prose(design["design.md"], rules),
        "### 业务规则",
        "| 规则 | 验收场景 |\n| --- | --- |\n"
        + "\n".join(
            "| "
            + checks._quote(rule)
            + " | "
            + "、".join(sid for sid, row in rows.items() if rule["id"] in _ids(row[0]))
            + " |"
            for rule in rules
        ),
        "### 业务时序",
        "[可编辑图源](sequence.md)",
        design["sequence.md"],
        "## 场景与恢复",
        design["scenarios.md"],
        "## 处理节点" if demo else "## 页面与交互",
        "[功能地图](map.md) · [功能架构](architecture.md) · [验收用例](acceptance.md)",
    ]
    table = [
        "| 节点与触发 | 演示 | 详细说明 |" if demo else "| 归属与入口 | 原型 | 详细说明 |",
        "| --- | --- | --- |",
    ]
    for key, (title, parent, kind, trigger, action, anchor, _) in paths.items():
        parent = paths[parent][0] if parent in paths else parent
        link = entry if demo else f"[查看原型](prototype.html{anchor})"
        table.append(
            f"| {parent} → {title}（{kind}） · {trigger} | {link} | [{action}](#{key.lower()}) |"
        )
    prd.append("\n".join(table))
    # The table is an index. Rich details retain their own headings and nested content.
    for key, body in controls.items():
        prd.append(f"## {key}\n\n" + _prose(body, rules))
    if delta["rollout"].strip():
        prd.extend(["## 依赖、上线与恢复", delta["rollout"]])

    limits = []
    if carry_limits:
        limits = [
            v
            for v in acceptance_limits(demand["scope.md"])
            if v not in design["scenarios.md"] and not any(v in r["test"] for r in rules)
        ]
        if limits and "acceptance.md" not in scope_destinations:
            scope_destinations.append("acceptance.md")
    acceptance = [
        "# 验收用例",
        f"{entry} · [功能地图](map.md) · [业务时序](sequence.md)",
        *review_flow,
        *(["### 验收范围", "\n".join("- " + v for v in limits)] if limits else []),
        "### 规则判据",
        "\n".join("- " + checks._quote(r, "test") for r in rules),
    ]
    case_hashes = {}
    for sid, (links, role, condition, event, expected, impact, recovery) in rows.items():
        case = [f"**{event}** · {links}", f"- 角色与前提　{role}，{condition}"]
        if sid in delta["cases"]:
            case.append("- 测试数据与操作　" + delta["cases"][sid])
        case.extend(
            [
                "- 操作路径　" + " → ".join(steps[sid]),
                "- 预期　" + expected,
                "- 影响　" + impact,
                "- 恢复　" + recovery,
            ]
        )
        body = "\n".join(case)
        case_hashes[sid] = sha(body.encode())
        acceptance.append(f"## {sid}\n\n{body}")

    files = {
        "prd.md": "\n\n".join(filter(None, prd)) + "\n",
        "acceptance.md": "\n\n".join(acceptance) + "\n",
        "architecture.md": "# 功能架构\n\n[功能地图](map.md)\n\n" + graph + "\n",
        "sequence.md": design["sequence.md"],
        "map.md": experience["map.md"],
    }
    if "flow.md" in demand:
        files["flow.md"] = demand["flow.md"]
    name = "demo.md" if demo else "prototype.html"
    files[name] = experience[name]
    if delta.get("guide"):
        files["guide.md"] = _guide(rows, steps)

    destinations = {
        "scope.md": scope_destinations,
        "facts.md": ["prd.md"],
        "flow.md": ["flow.md", "prd.md", "acceptance.md"],
        "design.md": ["prd.md"],
        "sequence.md": ["sequence.md", "prd.md"],
        "scenarios.md": ["prd.md", "architecture.md", "acceptance.md"],
        "controls.md": ["prd.md"],
        name: [name],
        "map.md": ["map.md", "prd.md", "architecture.md", "acceptance.md"],
    }
    if delta.get("guide"):
        for source in ("scenarios.md", "map.md"):
            destinations[source].append("guide.md")
    sources = {
        f"G{gate}/{key}": {"sha256": sha(body.encode()), "uses": destinations[key]}
        for gate, item in enumerate(prior, 1)
        for key, body in item["files"].items()
    }
    sources["G3/controls.md"]["blocks"] = {k: sha(v.encode()) for k, v in controls.items()}
    meta = dict(
        template=TEMPLATE,
        versions=[digest(item) for item in prior],
        sources=sources,
        cases=case_hashes,
        delta={k: deepcopy(v) for k, v in delta.items() if k != "summary"},
        outputs={k: sha(v.encode()) for k, v in files.items()},
    )
    return dict(files=files, rules=deepcopy(rules), summary=delta["summary"], assembly=meta)


def verify(prior, final):
    """Rebuild against the active approvals, never against a self-declared input."""
    meta = final["assembly"]
    delta = dict(meta["delta"], summary=final["summary"])
    expected = compose(prior, delta)
    if final != expected and acceptance_limits(prior[0]["files"]["scope.md"]):
        # Already signed packages predate the explicit scope note.
        legacy = compose(prior, delta, carry_limits=False)
        if final == legacy:
            expected = legacy
    for key, value in expected["assembly"]["sources"].items():
        require(meta["sources"].get(key) == value, f"STALE_SOURCE {key} -> {value['uses']}")
    require(meta["versions"] == expected["assembly"]["versions"], "STALE_VERSION")
    validate(final, 4)
    require(final == expected, "ASSEMBLY_MISMATCH")
