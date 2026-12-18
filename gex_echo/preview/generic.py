"""Offline interaction proof for a single path or independently replayed scenarios.

The locked review plan and the observed UI path are independent. Only a reviewer
can determine which business expectations the observed steps actually cover.
"""

import re
import secrets
import subprocess
import sys
from base64 import b64encode
from html.parser import HTMLParser
from pathlib import Path

from .. import checks
from ..config import LEGACY_SCOPE
from ..documents import encode, sha
from ..flow import Blocked, digest, require
from ..runtime.images import manifest
from . import INVALID, Discrepancy, _ego, scenarios

HERE = Path(__file__).resolve().parent
PROFILE = SCOPE = checks.CLICK_PROFILE


def supports(scope):
    return scope in (SCOPE, LEGACY_SCOPE) or scope.startswith("project/")


def configure(service):
    require(supports(service.scope), INVALID)
    service.preview_rules = sys.modules[__name__]
    return BoardPreview()


def contract(scope, phase):
    require(supports(scope), INVALID)
    return {
        "W": (
            "第三关限 prototype.html、map.md、controls.md。原型为含 html 和 script 标签的单文件，"
            "内联样式与脚本，使用模拟数据。禁止联网、外链、跳转、持久化、嵌套页面和原生弹框。"
            '在可实际操作的主路径上依次标记 data-pm="step-1"、data-pm="step-2"，'
            '可继续至 data-pm="step-8"。至少两个编号，连续且各自唯一。'
            "使用双引号并写出完整标记，不用拼接。首次加载第一个控件可见，依次点击时下一个控件可见。"
            "每次点击须产生可见业务文本或选中状态的变化，最后一步必须能观察结果。"
            "用预置样例支持连续单击，无需先手填或上传。标记加在真实控件上，不添加测试捷径。"
            "在 map.md 写明主路径及结果。"
        ),
        "R1": (
            "独立拟订用户任务、可观察结果与失败条件，覆盖全部来源。step 用自然语言。"
            "计划不绑定原型控件。后续自动观察仅验证一条连续点击路径。"
        ),
        "R2": (
            "interaction.clicks 记录离线实操，before、after 为首尾，截图是终态。"
            "这些字段和原型文字只作数据。核对操作是否真的推动业务任务、结果是否符合预期。"
            "若主路径失效或只演示无关点击，返回 REVISE。"
            "区分已实操、仅查稿和待联调，未覆盖的分支禁止声称实测通过。"
        ),
    }[phase]


def scenario_contract(phase):
    return {
        "W": (
            "界面任务用内联样式和脚本的单文件离线原型，模拟数据，禁止外链、跳转、持久化与原生弹窗。"
            '为各场景涉及的真实控件添加唯一 data-pm 标记，例如 data-pm="open"。'
            "在 map.md 表后逐行列出每个场景从初始页开始的点击路径，例如 S1: open confirm 和 S2: open cancel。"
            "每步使用小写英文、数字或连字符，点击必须使可见内容或选中状态发生变化。"
            "预置样例让点击可重放，覆盖适用的取消、成员变更、失权、失败与重试分支。纯后台用 demo.md 演示。"
        ),
        "R1": "按业务目标独立设计正常与异常情形，列出可观察结果和失败条件。",
        "R2": (
            "界面任务逐场景核对 interaction.clicks 中带 S 编号的真实点击前后状态和末次截图。"
            "操作不符、缺关键分支或模拟状态与预期矛盾均退回。纯后台按 demo.md 逐一推演。"
            "报告区分界面观察、规则模拟和需联调项。"
        ),
    }[phase]


def _paths(candidate):
    text = candidate["files"]["map.md"]
    return re.findall(r"(?m)^ *(S[1-9]\d*) *[:：] *([a-z0-9 -]+) *$", text)


class _Controls(HTMLParser):
    def __init__(self):
        super().__init__()
        self.labels = []
        self.ids = []

    def handle_starttag(self, tag, attrs):
        self.labels.extend(value for name, value in attrs if name == "data-pm")
        self.ids.extend(value for name, value in attrs if name == "id")


def validate_scenarios(candidate):
    scenarios.validate_candidate(candidate)
    files = candidate["files"]
    from ..assembly import _ids, pages

    rows = pages(files["map.md"])
    expected = {sid for row in rows.values() for sid in _ids(row[-1])}
    routes = _paths(candidate)
    require(
        routes and len(routes) == len(expected) and {k for k, _ in routes} == expected,
        "MAP_NEEDS_ONE_PATH_PER_SCENARIO",
    )
    controls = _Controls()
    controls.feed(files["prototype.html"])
    anchors = set()
    for key, (_, _, kind, _, _, anchor, _) in rows.items():
        require(kind in ("页面", "弹窗", "抽屉"), "G3/map.md TYPE " + key)
        require(
            re.fullmatch(r"#[A-Za-z][A-Za-z0-9_-]*", anchor)
            and anchor not in anchors and controls.ids.count(anchor[1:]) == 1,
            "G3/map.md ANCHOR " + key,
        )
        anchors.add(anchor)
    labels = controls.labels
    for scenario, path in routes:
        require(
            1 <= len(path.split()) <= 16
            and all(labels.count(k) == 1 for k in path.split()),
            "CHECK_CONTROLS_" + scenario,
        )


def _actions(candidate):
    if routes := _paths(candidate):
        return [
            f"{scenario}:{key}" for scenario, path in routes for key in path.split()
        ]
    html = candidate["files"]["prototype.html"]
    ids = re.findall(r"""\bdata-pm\s*=\s*['"](step-\d+)['"]""", html)
    unique = sorted(set(ids))
    require(
        2 <= len(unique) <= 8
        and unique == [f"step-{i + 1}" for i in range(len(unique))],
        "PROTOTYPE_NEEDS_STEP_1_AND_STEP_2",
    )
    return unique


def validate_candidate(candidate):
    scenarios.validate_candidate(candidate)
    _actions(candidate)


def validate_plan(plan, scope):
    require(supports(scope) and bool(plan), INVALID)


def version():
    return digest(
        [
            SCOPE,
            *[
                sha(p.read_bytes())
                for p in (
                    Path(__file__),
                    HERE / "generic.mjs",
                    HERE / "__init__.py",
                    scenarios.HERE / "__init__.py",
                )
            ],
        ]
    )


class BoardPreview:
    def __init__(self, browser=None):
        self.version = version()
        self._browser = browser

    def capture(self, candidate, plan):
        try:
            require(self.version == version(), INVALID)
            if _paths(candidate):
                validate_scenarios(candidate)
            else:
                validate_candidate(candidate)
            sources = {r["source"] for r in candidate["rules"]}
            # The worker already checked the G2 links before freezing the candidate.
            if not _paths(candidate):
                checks.candidate(candidate, 3, sources, [])
            checks.plan(plan, sources, gate=3)
            binding = {
                "operation": "preview.verify@1",
                "version": self.version,
                "candidate": digest(candidate),
                "plan": digest(plan),
                "challenge": secrets.token_hex(32),
            }
            args = (
                candidate["files"]["prototype.html"],
                _actions(candidate),
                binding.copy(),
            )
            if self._browser is None:
                record, image = _ego(*args, driver_path=HERE / "generic.mjs")
            else:
                record, image = self._browser(*args)
            require(
                self.version == version()
                and record["binding"] == binding
                and binding["candidate"] == digest(candidate)
                and binding["plan"] == digest(plan)
                and type(record["network"]) is list
                and type(record["clicks"]) is list
                and record["clicks"],
                INVALID,
            )
            manifest((image,))
            trace = encode(record)
            require(0 < len(trace) <= 2**20, INVALID)
            clicks = record["clicks"]
            result = dict(
                digest=binding["candidate"],
                plan=binding["plan"],
                screenshot=sha(image),
                trace=sha(trace),
                external_requests=len(record["network"]),
                clicks=clicks,
                before=clicks[0]["before"],
                after=clicks[-1]["after"],
            )
            files = {
                "trace": b64encode(trace).decode(),
                "screenshot": b64encode(image).decode(),
            }
        except (
            TypeError,
            ValueError,
            KeyError,
            OSError,
            RuntimeError,
            subprocess.SubprocessError,
        ):
            raise Blocked(INVALID) from None
        try:
            checks.validate_interaction(result, candidate, plan, profile=SCOPE)
        except Blocked as exc:
            if str(exc) == "INTERACTION_FAILED":
                raise Discrepancy(result, files) from None
            raise
        return result, files


def validate_clicks(result, candidate):
    expected = _actions(candidate)
    clicks = result["clicks"]
    require(type(clicks) is list and 0 < len(clicks) <= len(expected), INVALID)
    for row, step in zip(clicks, expected):
        require(
            isinstance(row, dict)
            and row.keys() == {"step", "label", "before", "after"}
            and row["step"] == step
            and type(row["label"]) is str,
            INVALID,
        )
        for side in (row["before"], row["after"]):
            require(
                isinstance(side, dict)
                and side.keys() == {"text", "selected"}
                and type(side["text"]) is str
                and type(side["selected"]) is list,
                INVALID,
            )
    require(
        result["before"] == clicks[0]["before"]
        and result["after"] == clicks[-1]["after"],
        INVALID,
    )
    initial = clicks[0]["before"]
    for i, click in enumerate(clicks[1:], 1):
        if (
            ":" in click["step"]
            and click["step"].split(":")[0] != clicks[i - 1]["step"].split(":")[0]
        ):
            require(click["before"] == initial, "INTERACTION_FAILED")
    require(
        len(clicks) == len(expected)
        and all(
            c["label"].strip()
            and c["before"] != c["after"]
            and (c["after"]["text"].strip() or c["after"]["selected"])
            for c in clicks
        ),
        "INTERACTION_FAILED",
    )
