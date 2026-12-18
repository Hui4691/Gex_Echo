"""V2 methods. Ship only the active role's prompts in a model invocation."""

import json
from copy import deepcopy
from pathlib import Path

from ..flow import digest

_DATA = json.loads(Path(__file__).with_suffix(".json").read_text(encoding="utf-8"))
_GATES = {int(k): v for k, v in _DATA["gates"].items()}
_RISK = _DATA["risk"]
_SEEDS = _DATA["seeds"]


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
    return _DATA["knowledge"]
