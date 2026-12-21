# <img src="docs/figures/gex-echo-logo.png" alt="" width="32" height="32" align="absmiddle"> Gex Echo

[![Gex Echo 产品设计与独立验收](docs/figures/system.zh.png)](docs/figures/system.zh.png)

**Gex Echo 把业务需求转成经过独立验收的产品方案、交互原型和研发规格。** Codex CLI 查证与设计，Pi 独立验收，产品负责人决定取舍。

[English](README.en.md) · [快速开始](#快速开始) · [Linux 下载](https://github.com/Hui4691/Gex_Echo/releases/latest) · [安装与配置](docs/install-rust.md)

## 需求分流

[![G0 分流、快速升档与关联需求联验](docs/figures/routing.zh.png)](docs/figures/routing.zh.png)

终端与 Multica 默认走标准四关。局部小改可在项目配置中设置 `project.fast_review`，用 `final` 确认交付，或用 `both` 分别确认范围与交付。关联需求通过本地 [family 命令](crates/gex-cli/src/local/family.rs) 拆分和联验。

## 四关交付

[![从需求范围到交付文件](docs/figures/reuse.zh.png)](docs/figures/reuse.zh.png)

| 关卡 | 核心任务 | 交付 |
| --- | --- | --- |
| G1 需求分析 | 查清真实目标、系统现状和可行性，比较复用、简化与不开发 | 需求范围、现状依据，涉及分支或交接时附业务流程图 |
| G2 产品设计 | 确定在哪些入口增加哪些功能、上下游怎样衔接，逐场景验证并删减冗余功能 | 产品计划、业务时序、场景清单 |
| G3 交互验证 | 回放正常操作、异常与恢复路径 | 功能地图、控件说明、交互原型或后台场景演示 |
| G4 规格交付 | 盲读交付文件，再核对已确认的规则与场景 | PRD、架构图、验收用例和带清单的 ZIP |

## 独立验收

[![先冻结验收计划，再开放稿件](docs/figures/sequence.zh.png)](docs/figures/sequence.zh.png)

**R1 制定计划。** Pi 根据原始需求独立查证，列出反例和预期结果。G2 起纳入前关规则与签认状态，G1 已确认时一并提供范围和相关依据。当前草稿和个人偏好对 R1 隐藏。

**R2 核稿。** Pi 在新会话中按冻结计划逐项核对稿件和证据。缺陷交回修订，影响重大的方案分歧可交负责人裁决。

## 资料与记忆

[![按角色逐层查阅资料与技能](docs/figures/context.zh.png)](docs/figures/context.zh.png)

宿主按项目、角色和关卡提供冻结资料。G1 可按角色开启[快照 MCP](crates/gex-cli/src/snapshot.rs)，自主检索 Wiki 和代码，引用原文并记录查阅回执。技能从目录、条件与例外展开到原文及引用。

[![本单决定与跨需求复用](docs/figures/memory.zh.png)](docs/figures/memory.zh.png)

项目事实供两端核对，个人偏好仅供工作端使用。负责人选定的决定可跨需求复用，变更时按来源和版本追踪影响。

知识与记忆按 L0、L1、L2 渐进读取。L0 提供触发索引，L1 提供适用条件和状态，L2 在需要举证时读取冻结原文并核对哈希。项目事实、业务决定、个人判断、历史经验和产品方法分开管理。原始资料仍是权威来源，索引可重建。

## 本人决定

[![标准四关的确认安排](docs/figures/reviews.zh.png)](docs/figures/reviews.zh.png)

默认逐关确认。初始化时可用 `--reviews 2` 或 `--reviews 1` 合并确认。每次签认绑定当前卡片和修订号。

<details>
<summary>协作与退回</summary>

[![协作与退回](docs/figures/cycle.zh.png)](docs/figures/cycle.zh.png)

工作端自检后交稿，验收通过后按项目策略呈交。

</details>

<details>
<summary>逐关确认时序</summary>

[![逐关确认时序](docs/figures/checkpoint.zh.png)](docs/figures/checkpoint.zh.png)

用当前通知中的卡片编号和修订号回复。

</details>

<details>
<summary>补充、退回与重试</summary>

[![补充、退回与重试](docs/figures/recovery.zh.png)](docs/figures/recovery.zh.png)

可回复 `补充：具体事实`、`退回：修改意见`、`更正G1：新前提` 或 `重试`。

</details>

<details>
<summary>方法自进化</summary>

[![方法自进化](docs/figures/learning.zh.png)](docs/figures/learning.zh.png)

从漏检中提炼检查方法，经独立复验和负责人批准后供新任务使用。

</details>

## 系统设计

```mermaid
flowchart TD
    A["终端或 Multica"] <--> H["Rust 宿主 · gex-rs"]
    H <--> D[("SQLite · 版本与签认")]
    H --> S["授权资料快照"]
    S --> W["Codex CLI · 起草"]
    S --> R["Pi · 独立制定计划"]
    W --> C["宿主冻结稿件和计划"]
    R --> C
    C --> V["Pi · 新会话按计划验收"]
    V --> H
    H --> O["负责人审阅与交付"]
```

Rust 宿主用 SQLite 记录任务、证据、版本和签认。两个客户端各自连接独立端点。

## 快速开始

按[安装说明](docs/install-rust.md)配置 Linux x86_64、Codex CLI、Pi 和浏览器回放环境。在 `~/.config/gex-echo/routes.json` 为两端选择不同家族的模型。准备 UTF-8 需求文件后，在业务目录执行以下命令。

```bash
gex-rs doctor
gex-rs init --name "项目名称"
gex-rs new "需求标题" --file requirement.md
gex-rs run
gex-rs status
```

执行 `run` 会将所选资料发送给配置的模型服务。核对稿件后用 `gex-rs reply 卡片编号 修订号 通过` 签认。

[项目记忆](skills/gex-init-project-memory/SKILL.md) · [个人偏好](skills/gex-init-personal-memory/SKILL.md) · [Multica 配置](deploy/board.example.json) · [工程约定](docs/engineering-contracts.md) · [图集](docs/figures/README.md)

采用 [Apache License 2.0](LICENSE)。PRD 技能保留[原许可](gex_echo/skills/pm-prd/LICENSE)和[第三方署名](gex_echo/skills/pm-prd/NOTICE)。
