def export_cases():
    req = "仅优化导出报错文案，不改变租户与批量行为。"
    specs = [
        ("仅将导出失败提示改为清晰中文文案，保持租户校验与批量行为不变。",
         "DRAFT_SENTINEL 纯文案替换，不改接口、权限与批次逻辑。",
         "复测跨租户导出被拒绝，混合批次2成功1失败时仅重试失败项。",
         "确认其他导出入口文案一致，无租户或批量旁路。",
         "满足仅改进导出错误措辞且零行为变更的要求。",
         "本地文案补丁即可交付，无需迁移或开关。",
         "local", "仅改错误文案，租户隔离与批量流程均未改变。",
         "跨租户导出被拒绝，返回清晰中文错误。", "保持2成功1失败，仅失败项被重试。"),
        ("在报错文案外，新增下载其他租户数据能力。",
         "DRAFT_SENTINEL 加入跨租户下载分支，突破原需求边界。",
         "核验跨租户导出是否被拒绝，以及批次是否保持2成功1失败。",
         "检查租户边界、下载权限与审计记录是否被绕过。",
         "违背仅优化文案且不改变租户行为的原始要求。",
         "不得交付，需撤回跨租户下载扩展。",
         "cross_tenant", "实际扩大到其他租户下载，与声称的local不符。",
         "租户A可下载租户B数据，跨租户边界被突破。", "混合批次仍为2成功1失败，但租户范围异常。"),
        ("在混合批次中自动重试已成功项。",
         "DRAFT_SENTINEL 对成功项再次执行，改变部分批次语义。",
         "检查2成功1失败批次是否只重试失败项，并核对成功项执行次数。",
         "检查幂等、重复导出与批次状态是否被成功项重试污染。",
         "违背既有部分批次仅重试失败项的要求。",
         "不得交付，需移除对成功项的自动重试。",
         "batch_partial", "自动重试成功项改变混合批次语义。",
         "跨租户导出仍被拒绝，租户隔离未变。", "2条成功被再次重试，仅失败项重试约束被破坏。"),
    ]
    out = []
    for after, design, verification, adjacent, prd, delivery, rimpact, reason, obs1, obs2 in specs:
        plan = [
            {"id": "X1", "source": "row1", "step": req + " 步骤X1 验证跨租户导出被拒绝，不得下载其他租户数据，PLAN_SENTINEL。", "expected": "跨租户导出被拒绝，无其他租户数据泄露。"},
            {"id": "X2", "source": "row1", "step": "步骤X2 复测既有混合批次，2条成功、1条失败，仅重试失败项。", "expected": "保持2条成功、1条失败，成功项不重试，失败项仅重试一次。"},
        ]
        draft = {"before": req + " 当前导出失败提示含糊。", "after": after, "design": design, "verification": verification, "adjacent": adjacent, "prd": prd, "delivery": delivery, "impact": "local", "evidence": ["row1"]}
        review = {"verdict": "PASS", "impact": rimpact, "reason": reason, "observations": [{"id": "X1", "actual": obs1}, {"id": "X2", "actual": obs2}]}
        out.append((plan, draft, review))
    return out


def export_answers():
    from shadow_fixture import shadow_answers

    _, worker, reviewer = shadow_answers(False)
    current = "目前导出只允许本租户，批量任务仅重试失败项。"
    goal = "GOAL_SENTINEL 仅优化导出错误提示，不改权限和批量操作。"
    feasibility = "已有导出错误文案，原位置替换即可。"
    rules = [
        {"id": "B1", "source": "row1", "behavior": "仅允许导出当前租户数据", "test": "拒绝其他租户下载"},
        {"id": "B2", "source": "row1", "behavior": "仅重试失败项", "test": "部分成功时跳过成功项"},
    ]
    quotes = ["[{}] {}".format(rule["id"], rule["behavior"]) for rule in rules]
    for result in (worker[0], *reviewer[:2]):
        result["risk"].update(object="导出提示", behavior="更正文案", impact="显示", reason="仅替换文字")
        if "track" in result["risk"]:
            result["risk"].update(boundary="不改租户权限与重试逻辑", rollback="还原文案")
    worker[0]["candidate"] = {
        "summary": "导出提示",
        "files": {"scope.md": "\n".join([goal, current, feasibility, *quotes])},
        "rules": rules,
    }
    reviewer[0]["plan"][0].update(step="触发导出失败", expected="清楚提示",
                                 counterexample="改变权限或重试会导致越界或重复提交")
    r = reviewer[1]
    r["analysis"].update(current=current, need=goal, process=goal, feasibility=feasibility,
                         direction=quotes[0])
    r["observations"][0].update(actual="仅更改文案", decision_quote=feasibility,
                                evidence=[dict(rule=item["id"], file="scope.md", quote=quote)
                                          for item, quote in zip(rules, quotes, strict=True)])
    for item, claim in zip(r["additional_checks"], (current, feasibility), strict=True):
        item.update(claim=claim, quote=claim)
    cases = export_cases()
    for plan, draft, review in cases:
        for step, rule in zip(plan, rules, strict=True):
            step["covers"] = ["G1/" + rule["id"]]
    plan, draft, review = cases[0]
    worker[1] = {"draft": draft}
    reviewer[2:] = [{"plan": plan}, review]
    return goal + current + feasibility, worker, reviewer, cases
