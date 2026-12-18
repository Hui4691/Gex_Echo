# 工作流与数据约定

## 从用户操作定位实现

| 操作 | 维护入口 | 必须保持的行为 |
| --- | --- | --- |
| 发起需求 | [board.rs](../crates/gex-cli/src/board.rs)、[execution.rs](../crates/gex-storage/src/workflow/execution.rs) | 任务绑定输入版本。后续更新不能悄悄替换已确认依据。 |
| 生成与核对 | [lib.rs](../crates/gex-engine/src/lib.rs)、[mod.rs](../crates/gex-knowledge/src/disclosure/mod.rs)、[mod.rs](../crates/gex-core/src/checks/mod.rs) | W 起草，R1 独立制定检查计划，R2 结合原文与候选稿验收。关卡编号不决定模型身份。 |
| 真人决策 | [local.rs](../crates/gex-cli/src/local.rs)、[multica.rs](../crates/gex-cli/src/board/multica.rs)、[replies.rs](../crates/gex-core/src/replies.rs) | 先校验来源、操作者和当前版本。回复按完整指令解析。看板直接回复当前通知，另发更正评论须带匹配的 `V… R…`。 |
| 重审与交付 | [mod.rs](../crates/gex-storage/src/workflow/mod.rs)、[compose.rs](../crates/gex-core/src/checks/compose.rs)、[lib.rs](../crates/gex-delivery/src/lib.rs) | 重审从最早受影响关开始。合成时复用有效版本，已失效的稿件、旧决定和候选记忆不能混入正式交付。 |

## 四关与真人审阅

需求分析 → 产品设计 → 交互验证 → 规格交付。v2 的 1、2、4 次审阅分别在 G4、G2/G4、逐关停下。风险可以增加审阅次数。`BUNDLED` 是等待合并审阅的草稿，`HUMAN` 等待本人决定，二者都不能当作已签认。

- G1 的 W 和 R2 在 `PASS` 时分别提交本期整体 `disposition`。R2 看正文，不接收 W 的选择。合法值为 `proceed`（实施）、`defer`（暂缓）、`stop`（不做）。缺失、越界或冲突进入返修，两次返修仍未解决转 `ARBITRATION`。
- 暂缓和不做都停在 G1 等本人确认。“通过”确认的是通知中展示的建议。暂缓后可用“恢复：条件变化”重新分析。否定句、后续批次及局部功能描述不能代替整单决定。
- `NEEDS_INPUT` 等待补充。只有提问已指定 `reopen_gate` 并提示重审时，普通答复才从指定关重新确认。主动纠正上游决定用“更正G1：具体变化”，编号取最早受影响关，不得指定未来关。

## 版本与存储

字段以 [schema.sql](../gex_echo/schema.sql) 和 [flow.sql](../gex_echo/flow.sql) 为准。变更时检查 [流程测试](https://github.com/Hui4691/Gex_Echo/blob/v0.0.2/gex_echo/tests/test_flow.py) 和 [看板回复测试](https://github.com/Hui4691/Gex_Echo/blob/v0.0.2/gex_echo/tests/test_mc_reply.py)。

| 对外字段或标识 | 来源与约束 |
| --- | --- |
| `task_id`、`generation` | 对应 `attempt.task`、`attempt.gen`。同一任务只允许一个当前版本，每关至多一个有效版本。 |
| `rev` | 对外取事件 `event.seq`，与内部 `attempt.rev` 分开。旧通知不得决定新版本。 |
| `request_id`、`nonce` | 校验请求重放、挑战有效期与绑定内容。同一决定不能产生两次副作用。 |
| `memory.version` | 跨需求复用只接受本人选定的条目。撤销保留历史，读取时核对有效性。 |

## 用量与披露

- 在本地 v2 项目用 `gex-rs evolution list` 找到任务号，执行 `gex-rs evolution usage <任务号>`。看板用 `gex-rs board [--config <文件>] usage <任务号> [--key <项目键>]`。看板查询只读已有账本，不启动轮询。两者都返回 totals、各关 gates 和逐次 calls。
- 每份落账回执的 previous 和最终调用各计一次。gen、retry、phase、round、action 标识版本、重试、角色、轮次和模型动作，outcome 记录本阶段宿主判定。复用同一回执不重复计数。未取得有效回执的中断调用不在统计内。调用记录保留在本地。
- input_tokens 包含缓存部分。Codex 的 cached_input_tokens 已含在输入中。Claude 的输入合计为普通输入、缓存读取与创建之和。output_tokens 与 reasoning_tokens 不重复相加。费用沿用客户端报告的美元值，可能与账单结算不同。旧回执及缺少字段的调用保留 null，该列不完整时合计也为 null。prompt_bytes 和 image_bytes 只表示发送的数据大小。
- `memory personal` 支持可选的 gates。示例 `[{"source":"工作约定","summary":"核对下游何时收到变更","gates":[2]}]`。编号为不重复的 1 至 4，省略时沿用全部关卡。建单时冻结，只有工作端获得匹配摘要。项目知识权限、旧任务快照和 G4 的独立复述保持原约定。
- 已知相关的材料合并一次 READ，存在顺序依赖时分轮。已提供的同版 G1 全文不重复列入补读目录。单次调用内相同附图复用图片序号并保留原附图号。新调用仍收到必要图片，G3 验收截图单独绑定。
- G1 预检保留分析正文、规则锚点和编号一致性，语义由 R2 逐项核对。原型允许 Location 文案，脚本及事件中的导航仍受限制。真实交互继续用离线驱动验证。

## 按任务和角色披露

- 项目 MCP 随安装提供 `mcp/workflow-v2.json`。完整通道新断点记录 `workflow=v2`。第二关明确功能落点、上下游接入和场景验证，第三关才确认页面结构、地图和交互。无版本的历史单继续原关卡，`open_work` 和 `save_progress` 返回的 `workflow_gate` 为准。快速通道和签认锁不变。安装目录缺少新版标记时使用原协议，无法写回 v2 断点。
- `read_skill` 先读入口及参考路径。只读通用技能可省略项目，项目专用技能须传所属 `project`。单份用 `reference`，多份用同一技能返回的 `references` 路径数组，两者互斥。每批最多 8 份、正文合计 256 KiB，重复项或不在目录内的路径整批拒绝。同一上下文已有的同版材料可复用，独立验收所需证据仍须独立提供。
- v2 从 `gex_echo/skills/v2.json` 组合当关和当角色指令。原 `contracts.json` 为历史兼容导出，v1 继续使用。W 依据已知事实自修，R1 按业务结果独立拟定计划，G1 首项须有独立反例。只有 R2 能返回 REVISE。关键事实无法查明时各端可返回 NEEDS_INPUT。
- G3 的 map.md 每场景一条路径，最多 16 步。原点击标记继续可用。示例 `S1: fill@query enter@query hover@details file@cover escape@query`。标记对应唯一可见、有名称的 data-pm 控件。fill 取 data-pm-value 的非空样本，最多 128 个 UTF-16 单元。file 只使用宿主生成的 sample.png。回放记录操作前后可观察状态及末屏截图，输入值、焦点和文件名不能单独证明业务结果。页面数据使用模拟值，外网与本机文件路径仍受限。

## Multica 接单

- 已有卡片以平台返回的字段为准。成员本人创建，或智能体代建且 requester_id 为绑定的本人，才通过发起人校验。继续验证私有项目、工作区、负责人、状态与依赖。附件须由本人上传，回复只认本人原评论。代建不授予代审批权限。用 `gex-rs board check-issue <任务标识或 UUID>` 只读核验接单条件，命令不登记任务或发送评论。
- 针对 Multica 0.16.1 的快速建单，须由本人直接触发，选择绑定智能体，选择绑定项目或留空。核对守护进程标记、当前运行、工作区、精确归因和私有项目后，按原文首行取标题，正文保留多行需求。沿用平台明确指定的优先级、截止日期与附件。每个运行 ID 在私有 inbox 记录一次创建尝试。创建结果不明确时先查原运行和看板，避免重复提交。
- 快速建单与正式接单分别执行。已存在的卡片无需重建。旧运行已结束且无接单凭据时，可从原卡重新运行。子任务、群组派单、依赖未解除或请求人未核实的任务不自动接单。

### Multica 原生队列恢复

排队文件须同时有对应原生进程持有的锁。遗留文件不触发接单，原卡重新发起时可继续使用。运行消息在状态变化时更新。

已通知且等待本人确认、补充或仲裁的原生卡，在没有活跃连接且平台读取失败或归属校验失败时，当前看板进程延后五分钟再轮询。该卡有新的活跃连接时立即解除延迟。执行中的任务、尚未通知的版本和其他渠道不适用。调度退避只存在内存中，保留原任务、版本、审批与交付记录。恢复时重新核实卡片和回复。

## 产品方案与证据

新 v2 单冻结 `product_version`，绑定基础协议和各关角色指引。未携带此标识的历史任务沿用原约定。分关加载工作、盲审和复核指引，保留原有方法目录、必读条件及授权范围。

- G1 从真实场景推导目标，核实当前能力与缺口，比较复用、更简路径、可行性及大致做法。`scope.md` 是方向与编号规则的唯一来源。多分支或交接同时提交 `facts.md` 和 `flow.md`，前者可供 current 取证，后者的图外说明可供 process 取证。简单任务可合写。
- G2 从 G1 全文形成产品计划。例如“查到自己可处理的工单”，要说明在已有队列复用哪些筛选，权限变更怎样影响查询和提交，失败后如何恢复。`design.md` 给出功能位置、上下游职责和实施顺序，`sequence.md` 描述协作，`scenarios.md` 分别验证可处理和失去权限等结果。删除一项改造仍能完成全部目标时，优先简化。
- G3 验证实际入口、操作和异常恢复。G4 用已批规则、场景、路径与版本合成交付。两关工作端及复核端保留目标，按需 READ 前述现状与流程附件。验收计划端只接收允许披露的上游材料。
- 本机操作者明确要求重跑待确认的 G1 时，可执行 `gex-rs board reanalyze mc_<卡片UUID> <代次> <修订号>`。核对原卡、通知、版本和材料后重新冻结当前项目资料与方法。保留原需求、问答和历次稿件。过期、已有待处理答复、材料变化或特殊实现授权时拒绝。该操作不签认，执行后仍按原审阅策略停审。
