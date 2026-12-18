# Gex Echo Community

[English](README.en.md) · [工作流与数据约定](docs/engineering-contracts.md) · [Apache 2.0](LICENSE)

Gex Echo 帮产品经理把一条需求推进到研发和测试可以接手的交付包。一个 AI 负责设计，另一个独立验收，产品负责人决定取舍。**同一条业务规则从需求分析沿用到原型、PRD 和验收用例，改动时能追溯到最初的决定。**

## 一条需求如何交付

| 阶段 | 要回答的问题 | 后续如何复用 |
| --- | --- | --- |
| 1 · 需求分析 | 谁遇到了什么问题？业务现在怎么走，系统能否支持？ | 一份 `scope.md` 记录现状、业务流程、可行性和方向，作为设计边界和 PRD 背景。 |
| 2 · 产品设计 | 哪些规则决定结果？权限、例外和失败如何处理？ | 用编号关联业务规则、时序和场景，供原型与测试复用。 |
| 3 · 交互验证 | 用户能否完成任务？操作结果是否符合规则？ | 有界面时验证可交互原型，后台流程用场景演示。功能地图把页面或节点连回场景。 |
| 4 · 规格交付 | 研发和测试能否据此实现、验收？ | 组装有效版本，补齐技术依赖、测试步骤与发布要求，确认后导出交付包。 |

## 谁负责判断

- **工作端**按当前关卡读取目标、约束和资料目录，需要时再查原文。关键事实不足时，流程会停下来向负责人提问。
- **验收端**先根据原始需求写检查计划和反例，再看候选稿并逐项验证。退回后要复验原问题。第一关双方独立判断本期是否值得实施。
- **主服务**保存版本和证据，核对回复人、任务和修订号。前提变化时，从最早受影响的一关重审，保留更早的有效成果。
- **产品负责人**默认逐关确认，也可用 `gex init --reviews 2` 在第二、四关确认，或用 `--reviews 1` 合并到最后。每关都经过独立验收，风险升高时会增加确认次数。

## 什么能留给下一条需求

| 内容 | 使用范围 |
| --- | --- |
| [个人偏好](skills/gex-init-personal-memory/SKILL.md) | 只提供给工作端，保存在 `~/.config/gex-echo-community/personal.json`。 |
| [项目知识](skills/gex-init-project-memory/SKILL.md) | 有来源的事实与约束保存在项目的 `.gex/knowledge.json`，供双方核对。 |
| 业务决定 | 负责人明确选中的条目才在同一项目复用，可追溯和撤销。 |
| [检查方法](gex_echo/evolution.py) | 结单后可针对漏检提出改进，经过复验和单独批准才启用，可回退。 |

两类记忆初始均为空。按需让客户端读取上表中的初始化技能，预览内容和保存位置后再确认。已创建的任务继续使用原有快照。

## 快速开始

在 Linux 上克隆仓库后，从源码根目录执行。使用系统 Python 3.13 或 3.14，离线测试用模拟角色，无需模型账号。

```bash
/usr/bin/python3 -m venv .venv
.venv/bin/python -m pip install -r gex_echo/requirements.txt
.venv/bin/python -B -m unittest discover -s gex_echo/tests -t .
export PATH="$PWD/scripts:$PATH"
gex --help
```

真实任务默认由 Codex CLI 起草，Claude Code 验收。分别安装并登录后，用 `.venv/bin/python -B -m gex_echo.runtime` 检查客户端。交互回放还需要 Node.js、Chromium 和 Ego Browser。

进入源码之外的业务项目目录，准备好 UTF-8 需求文件，再执行以下命令。

```bash
gex init --name "项目名称"
gex new "需求标题" --file requirement.md
gex run
gex status
```

查看本版文件后，用 `gex reply 任务ID 修订号 '回复内容'` 回复当前通知。缺信息用 `补充：具体事实`，要修改用 `退回：修改意见`，推翻前关决定用 `更正G1：新前提`，关号换成最早受影响的一关。

**“通过”表示接受当前建议。** 第一关建议暂缓或不做时，通过会暂缓或终止整单。暂缓后可用 `恢复：条件变化` 重新分析。

## 接入与数据边界

- 本地项目用 `.gex/` 保存任务记录，默认交付目录为 `deliveries/`。请在业务仓库中忽略这两个目录。真实任务会将选中的上下文发送给模型服务。
- [Multica 看板](deploy/board.example.json)与终端共用四关逻辑，分别保存任务记录。看板服务会收到评论和附件。将配置放在 `~/.local/share/gex-echo-community/board/board.json`，按安装位置调整[服务文件](deploy/)。
- [MCP 入口](mcp/server.py)独立管理项目登记、记忆和审批。启用前，在源码根目录运行 `.venv/bin/python -m pip install -r mcp/requirements.txt`。

原型回放只验证交互，实际权限和接口仍需在目标环境联调。

采用 [Apache License 2.0](LICENSE)。PRD 技能保留[原许可](gex_echo/skills/pm-prd/LICENSE)和[第三方署名](gex_echo/skills/pm-prd/NOTICE)。
