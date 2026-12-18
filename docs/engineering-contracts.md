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
