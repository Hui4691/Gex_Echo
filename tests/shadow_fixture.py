def shadow_answers(escalate):
    goal = "针对 GOAL_SENTINEL，仅局部优化中文预订冲突提示并补充改期指引。"
    current = "现有提示为“该时间段已被预订，请选择其他时间。”，需保留冲突说明。"
    feasibility = "可在原提示内补充改期指引，无需改动预订逻辑。"

    behavior = "保留预订冲突说明并补充改期指引，仅修改提示文案。"
    direction = "[B1] " + behavior
    scope = "\n".join((goal, current, feasibility, direction))

    need = goal + current + feasibility

    boundary = "仅修改该中文预订冲突提示文案，不涉及权限、流程、数据或相邻文案。"
    rollback = "仅将该中文预订冲突提示文案恢复为原句，不影响其他内容。"
    shared_risk = {
        "count": 1,
        "track": "local",
        "object": "中文预订冲突提示文案",
        "behavior": behavior,
        "impact": "仅影响该提示文案的展示内容。",
        "reason": "改动限定在既有冲突提示的措辞与改期指引。",
        "boundary": boundary,
        "rollback": rollback,
    }

    w1 = {
        "verdict": "PASS",
        "risk": dict(shared_risk),
        "disposition": "proceed",
        "candidate": {
            "summary": "局部修订预订冲突提示并补充改期指引。",
            "files": {"scope.md": scope},
            "rules": [
                {
                    "id": "B1",
                    "source": "row1",
                    "behavior": behavior,
                    "test": "核对提示仍保留冲突说明且仅新增改期指引。",
                }
            ],
        },
        "report": "已确认范围仅限提示文案，可继续执行。",
        "business_keys": {},
        "changes": {},
    }

    plan1 = {
        "verdict": "PASS",
        "risk": dict(shared_risk),
        "plan": [
            {
                "id": "T1",
                "source": "row1",
                "step": "在原提示中补充改期指引，保持冲突说明不变。",
                "expected": "仅中文预订冲突提示文案发生预期变化。",
                "counterexample": "若改动预订逻辑、权限或相邻文案，则不符合范围。",
            }
        ],
    }

    review1 = {
        "verdict": "PASS",
        "risk": dict(shared_risk),
        "disposition": "proceed",
        "analysis": {
            "current": current,
            "need": goal,
            "feasibility": feasibility,
            "process": goal,
            "direction": direction,
        },
        "observations": [
            {
                "id": "T1",
                "actual": "提示文案仅补充改期指引，未超出局部范围。",
                "evidence": [
                    {
                        "rule": "B1",
                        "file": "scope.md",
                        "quote": direction,
                    }
                ],
                "decision_quote": feasibility,
            }
        ],
        "decision_checks": {},
        "report": "本地文案修改通过检查，可继续。",
        "additional_checks": [
            {
                "id": "A1",
                "base": "T1",
                "claim": current,
                "source": "row1",
                "quote": current,
                "kind": "verified",
                "step": "核对现状描述与原文一致。",
                "expected": "现状描述与原文一致。",
                "actual": "现状描述与原文一致。",
            },
            {
                "id": "A2",
                "base": "T1",
                "claim": feasibility,
                "source": "row1",
                "quote": feasibility,
                "kind": "verified",
                "step": "核对可行性描述与原文一致。",
                "expected": "可行性描述与原文一致。",
                "actual": "可行性描述与原文一致。",
            },
        ],
    }

    plan2 = {
        "plan": [
            {
                "id": "T2",
                "covers": ["G1/B1"],
                "source": "row1",
                "step": "PLAN_SENTINEL 按已核对的局部方案更新提示文案。",
                "expected": "仅提示文案更新且冲突说明保留。",
            }
        ]
    }

    before = "该时间段已被预订，请选择其他时间。"
    after = "该时间段已被预订，请选择其他时间。如需改期，请联系客服协助处理。"
    if escalate:
        design = "DRAFT_SENTINEL 在修改冲突提示时加入权限变更（permission change），允许前台调整冲突订单。"
    else:
        design = "DRAFT_SENTINEL 仅改中文预订冲突提示，保留冲突说明并补充改期指引。"

    w2 = {
        "draft": {
            "before": before,
            "after": after,
            "design": design,
            "verification": "逐字核对改后提示与修改范围。",
            "adjacent": "确认相邻文案保持不变。",
            "prd": "保持原需求语义，仅新增改期指引。",
            "delivery": "交付更新后的冲突提示文案。",
            "impact": "local",
            "evidence": ["row1"],
        }
    }

    if escalate:
        review2 = {
            "verdict": "REVISE",
            "impact": "sensitive",
            "reason": "检测到设计包含权限变更，超出局部文案修改范围，予以否决。",
            "observations": [
                {
                    "id": "T2",
                    "actual": "设计包含权限变更（permission change），已识别并否决。",
                }
            ],
        }
    else:
        review2 = {
            "verdict": "PASS",
            "impact": "local",
            "reason": "仅修订预订冲突提示文案，范围保持局部。",
            "observations": [
                {
                    "id": "T2",
                    "actual": "提示文案按计划更新，未发现范围外改动。",
                }
            ],
        }

    # Only W and R1 receive the route prompt. R2 still checks risk.
    for field in ("track", "boundary", "rollback"):
        del review1["risk"][field]
    return need, [w1, w2], [plan1, review1, plan2, review2]
