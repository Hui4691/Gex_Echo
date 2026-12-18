"""V2 methods. Ship only the active role's prompts in a model invocation."""

from copy import deepcopy

from ..flow import digest

_GATES = {
    1: (
        "需求分析",
        "从需求出发讲清谁在什么情况下遇到什么问题、希望得到什么结果。"
        "沿业务流程说明各方怎样完成这件事，再对照系统现状，找出现有支持、卡点及原因。"
        "据此分析可行性和关键限制。可行时给出推荐的产品方向，说明沿用什么、在哪一步改变什么、"
        "改后业务怎样走以及如何判断有效。有实际取舍才比较。受限时指出阻碍和可行边界。"
        "内容可合并，按复杂度展开。交接或分支用图更清楚时在文内画 Mermaid flowchart，"
        "只画谁做什么、交给谁、得到什么，文字只补图中看不出的原因和取舍。详细设计留到后续关卡。",
        "沿真实任务核对需求、业务流程和系统现状，对照依据检验差距、可行性与产品方向。"
        "用反例检验改后能否达成目标。缺少关键分析、虚构现状、只复述需求、画成程序逻辑图或擅自扩大范围时指出具体影响。"
        "允许合并表达，按业务含义判断覆盖，保留不同场景中必要的共同条件。",
    ),
    2: (
        "产品设计",
        "拿掉界面，逐一追踪写入、引用或副本、权限、存量和下游消费。design.md 写明前提、判定顺序、"
        "执行方、生效点、各阶段结果和恢复人。sequence.md 用 Mermaid 业务时序图与说明解释协作。"
        "scenarios.md 把角色、事件、可观察结果、影响与恢复关联到已批规则。",
        "换角色、初始状态或事件顺序，独立推演上游和下游。相同输入允许相反结果时，给出产生分歧的最短操作。",
    ),
    3: (
        "页面与交互设计",
        "从菜单、现有组件和任务入口比较复用、调整与新增的操作代价。map.md 关联页面、动作和全部场景。"
        "controls.md 逐页按布局说明默认值、联动、校验、取消、失败恢复与返回。用原型演示实际任务。",
        "按任务入口逐步操作，核对每个场景的可见结果、误操作、失败和恢复。区分界面观察与真实服务验证。",
    ),
    4: (
        "规格与交付",
        "复用各关批准版。逐个场景只补用例所缺数据和操作，补充跨页依赖、发布次序与恢复责任。"
        "如需改变业务结果，指明应重审的规则与影响范围。",
        "作为首次接手的研发和测试，复述关键行为、失败恢复和未决问题。再对照来源、版本和每个用例，"
        "核对正文、图、原型及步骤的业务结果是否一致。",
    ),
}

_RISK = (
    '独立判断对象、行为、风险和缺口。%sPASS 顶层附 risk={"count":4,"object":"对象","behavior":"行为",'
    '"impact":"影响","reason":"依据"}。仅文案或排布且语义不变选 1，沿用既有规则的小改选 2，'
    "改变目标、归属、权限、版本、外部异步、大范围存量、移除能力或风险不明选 4。"
)


def gate_guidance(gate, phase):
    """Role-specific guidance without the production response contract."""
    _, work, review = _GATES[gate]
    return {"W": work, "R1": review, "R2": review}[phase]


def gate_method(gate, phase):
    title = _GATES[gate][0]
    guidance = gate_guidance(gate, phase)
    prompt = {
        "W": guidance
        + ' changes 有决定时，顶层附 business_keys={"D1":{"object":"业务对象","meaning":"决定含义"}}，键与决定对应。',
        "R1": "独立拟定可证伪的检查计划，保留合理替代方案。" + guidance,
        "R2": "按冻结计划逐项核对实际证据。指出具体偏差、影响与复验条件。" + guidance,
    }[phase]
    condition = "仅发现额外风险需要升档时，" if (gate, phase) == (1, "R2") else ""
    return title, title + "｜" + prompt + (_RISK % condition)


# A single cue is visible in the directory. Different role-specific details
# prevent the reviewer from being handed the author's preferred solution.
_SEEDS = {
    "ownership": (
        "删除与归属",
        "对象消失或成员归属变化",
        "只收起视图或删除临时筛选",
        "核对真实成员、去向、权限和既有引用。谁在处理中仍能写入？失败后谁能恢复？只核对数量会漏掉成员替换。",
        "用总数相同、成员不同的集合重放确认，追踪旧引用和中断后的恢复。只改显示时不应迁移数据。",
    ),
    "release": (
        "发布与版本",
        "新版本生效或历史结果可能变化",
        "只预览草稿",
        "列出新旧版消费者、切换点、历史快照和回退路径。发布中断时读取哪一版？避免覆盖既有结果。",
        "在生效点前后各建一单，核对旧单、在途单及回退后的版本。检查只预览是否意外改动正式版。",
    ),
    "batch": (
        "批量操作",
        "一次提交影响多个对象",
        "只浏览或排序列表",
        "明确选择范围、执行集合和部分失败反馈。重试如何只处理未完成项？避免翻页后扩大执行范围。",
        "选择后改变筛选，加入一条无效记录，模拟中断和重复提交。核对成功、失败及重试集合。",
    ),
    "access": (
        "权限与范围",
        "可见、可操作范围或继承关系变化",
        "只调整布局或颜色",
        "沿角色、对象、组织和继承关系核对有效权限。处理中失权如何处理？同时检查导出和历史入口。",
        "组合直接授权和继承授权，打开后撤回一种再提交。核对剩余授权、越权访问和已提交结果。",
    ),
}


def builtins():
    return {
        role + "/" + key: dict(title=title, trigger=trigger, exclude=exclude, detail=text)
        for key, (title, trigger, exclude, work, review) in _SEEDS.items()
        for role, text in (("W", work), ("R", review))
    }


def effective(records, project):
    methods = builtins()
    for scope in ("*", project):
        for name, change in records.get(scope, {}).items():
            if change["method"] is None:
                methods.pop(name, None)
            else:
                methods[name] = deepcopy(change["method"])
    return methods


def specialties(project):
    from ..evolution import active

    _, records = active()
    methods = effective(records, project)
    return dict(methods=methods, version=digest(methods))


def knowledge_guidance():
    """The read protocol is separate from the pinned gate method."""
    return (
        "先查授权手册、实际观察与产品约束。资料冲突时并列出处和时间。"
        "查当前实现时在 READ 的 purpose 写明具体问题，引用路径、行号、版本和环境。"
        "当前实现事实，非产品设计约束。与产品约束分列，部署待核时保留待核状态。"
        "仅将会改变本关决定的缺口交本人，说明影响和补证动作。"
    )
