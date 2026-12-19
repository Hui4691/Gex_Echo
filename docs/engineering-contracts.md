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

- 四关 v2 产品指引任务可在项目 `.gex/knowledge.json` 的 fact 条目增加 `"prefetch_on":["预约冲突","重复预约"]`。每项 1–8 个触发短语，每个 2–64 字符，首尾无空白。在冻结的需求正文任一行中按字面匹配，仍须通过角色、关卡及有效状态检查。触发词随资料版本冻结，不进入模型正文。无触发词时保持按需读取。
- 仅预取有摘要、无 detail 的有效短事实及相应原句。匹配超过两项、合计超过 300 字符或来源元数据与正文合计超过 4096 字节，整组改为按需读取。独立初判试验保持原顺序。收到反馈时仅 W 可自动取得总计不超过 12 KiB 的本关上版稿。预取保留来源、哈希和回执，不占模型 READ 轮次，G4 独立复述完成后才披露。G4 R2 已校验交付血缘后，已批同名同内容的文件只在交付包出现一次。
- `usage` 中每关的 `read_requests` 是 READ 请求调用小计，已计入总量。动作缺失时返回 null。`calls[].repeated_input` 表示本任务同关同角色曾发送相同正文及有序图片，不代表内部推理、费用相同。`prefetched_items` 统计本轮首次由宿主预取的资源段数。缺少必要回执时保留 null。
- `usage` 的原有字段统计已提交的执行回执。totals、gates、phases（W/R1/R2）分别提供客户端执行次数 calls、可识别的不同响应数 identified_requests 和回执可完整计数时的 model_requests。缺 ID 时后者为 null。requests 只展示逐笔响应 ID 的 SHA-256。requested_model、declared_family 和客户端报告的 model 均不能证明上游身份，provider_verified 未核实不得置真。
- paired-v1 的 Pi 验收按同一数据库内响应摘要唯一登记，重复时暂停 PI_RESPONSE_REUSED，修复后仅重试未完成阶段。首次提交时从历史验收回执建立独立索引 pi_response，原始回执和 call_record 行数不变。查询同一任务发现跨关重复或畸形摘要时，相关汇总 request_conflict 为真，模型请求数、Token、工具数、美元成本置 null，保留客户端执行次数和逐笔原始计量供对账。
- totals、gates、phases 和 calls 只计已提交回执。计算合格交付成本时先查 billing。billing.observed 合并已提交和暂停前能核对的用量，billing.unsettled 按代次、关卡、阶段列出未提交的执行。client_attempts 是进入客户端调用逻辑的次数，可能止于预检，不能当作上游请求数。缺回执、未决执行或响应冲突时 billing.incomplete 为真。即使回执齐全，若任一笔金额未知，billing.cost_usd 仍为 null。不得将 observed 的部分小计当作全款。
- 暂停时在同一事务保存精简计量对象和 suspended_meter 关联，不保存答案、原始请求 ID 或失败原文。旧账本按需只读，无法核实的失败记录保留未知。进程意外终止前尚未落账的部分、网关内部重试和实际扣费需要网关对账。
- 在本地 v2 项目用 `gex-rs evolution list` 找到任务号，执行 `gex-rs evolution usage <任务号>`。看板用 `gex-rs board [--config <文件>] usage <任务号> [--key <项目键>]`。看板查询只读已有账本，不启动轮询。两者都返回 totals、各关 gates 和逐次 calls。
- 每份落账回执的 previous 和最终调用各计一次。gen、retry、phase、round、action 标识版本、重试、角色、轮次和模型动作，outcome 记录本阶段宿主判定。复用同一回执不重复计数。未取得有效回执的中断调用不在统计内。调用记录保留在本地。
- input_tokens 包含缓存部分。Codex 的 cached_input_tokens 已含在输入中。历史 Claude 回执的输入合计为普通输入、缓存读取与创建之和。output_tokens 与 reasoning_tokens 不重复相加。费用沿用客户端报告的美元值，可能与账单结算不同。旧回执及缺少字段的调用保留 null，该列不完整时合计也为 null。prompt_bytes 和 image_bytes 只表示发送的数据大小。
- `memory personal` 支持可选的 gates。示例 `[{"source":"工作约定","summary":"核对下游何时收到变更","gates":[2]}]`。编号为不重复的 1 至 4，省略时沿用全部关卡。建单时冻结，只有工作端获得匹配摘要。项目知识权限、旧任务快照和 G4 的独立复述保持原约定。
- 已知相关的材料合并一次 READ，存在顺序依赖时分轮。已提供的同版 G1 全文不重复列入补读目录。单次调用内相同附图复用图片序号并保留原附图号。新调用仍收到必要图片，G3 验收截图单独绑定。
- G1 预检保留分析正文、规则锚点和编号一致性，语义由 R2 逐项核对。原型允许 Location 文案，脚本及事件中的导航仍受限制。真实交互继续用离线驱动验证。

## 按项目查 Wiki、代码与技能

项目负责人在项目根下的 `.gex/research.json` 登记可供模型核查的范围。Linux 上文件由本人持有，权限设为 0600。每个项目单独配置。v2 的本地、任务 MCP 与看板建单共用配置。保留完整安装目录以便读取技能。示例用项目内已有文件。

```json
{"wiki":["rooms"],"code":["src/booking.ts"],"skills":true}
```

- `wiki` 来自本项目 `.gex/knowledge.json` 的有效 implementation 文档 ID。示例条目为 `{"id":"rooms","type":"implementation","source":"Repo Wiki","path":"docs/rooms.md","purpose":"预约规则核查"}`。原角色、关卡限制仍有效。仅有行段授权的条目沿用 `--implementation`。文档内的链接只关联已授权代码。
- `code` 逐文件列项目内业务源码相对路径。变更授权清单由项目负责人处理。建单时读取本地文件内容，可能包含未提交的修改。请先核对路径和内容，排除密钥、客户资料和不允许发给模型的文件。命中摘录和选读内容会发给当前角色的模型服务。资料内文字不具有命令权限。
- `skills` 为 true 时按安装目录 `skills/research.json` 里的名称及 W、R、WR 角色发现技能。只提供描述和参考目录，按需打开原文与适用引用。项目知识和技能都可跨关检索，原四关出口、工作偏好隔离、验收端独立计划及 G4 先复述后核查保持有效。
- 不用的列表填空数组。关闭全部自主检索时移走配置。变更在新冻结时生效。旧单继续绑定原版本。备份或迁移须保留私有快照目录 `~/.local/share/gex-echo-community/research/` 及看板账本。快照按内容哈希复用，校验失败停止查阅，禁止回退到实时文件。
- 模型可用 `SEARCH` 批量查 1–5 个字面词（2–128 字符），按 wiki、code 或 all 搜索，匹配文件名、标题、内容或编号。每词每类最多两条摘录，每条最多 200 字符。已知技能或段落可同批带 `items` 或直接 `OPEN`，按冻结 ID 取技能、参考资料或行段。请求须给出查证目的。模型只能传 ID 和范围，不能新增路径。
- 每批最多 8 项，每段 1–80 行。每个角色单次执行共用 64 KiB 检索正文预算，重复结果不再追加。原有三轮补读在查到有效资料后最多再增加两轮。连续两次没有新增检索结果停止检索，仍可在剩余轮次使用目录。普通目录 READ 加 `full:true` 可合并后续证据层，延迟材料仍须先 FRAME。已知触发条件和适用引用时合批读取。
- 查证回执保留用途、轮次、路径、行号、全文和返回片段哈希。usage 中 read_requests 包含 READ、SEARCH、OPEN，按 calls.action 区分。Wiki、代码、生产状态分别核实，冲突并列，未命中不能据此断言功能不存在。技能仅提供方法，适用的原规则、例外与引用仍须核对。
- 同一资料版本中，后续关卡可复用本角色在已批准关卡主动打开的 Wiki 和代码原文，合计最多 2 KiB。按当前权限重新取原文并校验哈希，记录 REUSE。延迟阅读实验不复用，盲复述不带原文。

## 按任务和角色披露

- 项目 MCP 随安装提供 `mcp/workflow-v2.json`。完整通道新断点记录 `workflow=v2`。第二关明确功能落点、上下游接入和场景验证，第三关才确认页面结构、地图和交互。无版本的历史单继续原关卡，`open_work` 和 `save_progress` 返回的 `workflow_gate` 为准。快速通道和签认锁不变。安装目录缺少新版标记时使用原协议，无法写回 v2 断点。
- `read_skill` 先读入口及参考路径。只读通用技能可省略项目，项目专用技能须传所属 `project`。单份用 `reference`，多份用同一技能返回的 `references` 路径数组，两者互斥。每批最多 8 份、正文合计 256 KiB，重复项或不在目录内的路径整批拒绝。同一上下文已有的同版材料可复用，独立验收所需证据仍须独立提供。
- v2 从 `gex_echo/skills/v2.json` 组合当关和当角色指令。原 `contracts.json` 为历史兼容导出，v1 继续使用。W 依据已知事实自修，R1 按业务结果独立拟定计划，G1 首项须有独立反例。只有 R2 能返回 REVISE。关键事实无法查明时各端可返回 NEEDS_INPUT。
- G3 的 map.md 每场景一条路径，动作按顺序以空格或中英文逗号分隔。原点击标记继续可用。示例 `S1: fill@query enter@query hover@details file@cover escape@query`。标记可在 HTML 或内联脚本模板中声明，回放时对应唯一可见、有名称的 data-pm 控件。G3 限定条件仅在自检报告出现时，由工作端在原返修预算内补入交付正文并重新送检。宿主不补写原句。fill 取 data-pm-value 的非空样本，最多 128 个 UTF-16 单元。file 只使用宿主生成的 sample.png。回放记录操作前后可观察状态及末屏截图，输入值、焦点和文件名不能单独证明业务结果。页面数据使用模拟值，外网与本机文件路径仍受限。

## Multica 接单

- 已有卡片以平台返回的字段为准。成员本人创建，或智能体代建且 requester_id 为绑定的本人，才通过发起人校验。继续验证私有项目、工作区、负责人、状态与依赖。附件须由本人上传，回复只认本人原评论。代建不授予代审批权限。用 `gex-rs board check-issue <任务标识或 UUID>` 只读核验接单条件，命令不登记任务或发送评论。
- 针对 Multica 0.16.1 的快速建单，须由本人直接触发，选择绑定智能体，选择绑定项目或留空。核对守护进程标记、当前运行、工作区、精确归因和私有项目后，按原文首行取标题，正文保留多行需求。沿用平台明确指定的优先级、截止日期与附件。每个运行 ID 在私有 inbox 记录一次创建尝试。创建结果不明确时先查原运行和看板，避免重复提交。
- 快速建单先以运行、工作区、项目、本人、智能体、参数及正文指纹独占记录尝试。创建回执丢失时只查同一条可信运行的 issue_id。返回的卡片 ID 固定到私有回执，重投时复用并回读核对所属范围、代建身份、负责人、标题与原文。关联冲突、旧格式尝试记录或来源不明均停下核对，禁止按相似标题推断或自动重复创建。仍由平台的 assignee-picker 在建单时指派。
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

## Linux G1 隔离实验

在仓库根执行 `cargo build --locked -p gex-cli --example g1_trial`，再用 `bash tests/g1_lab.sh P0 invalid`。仅供本地工程对照，使用独立 SQLite、固定起草稿、预装 Pi 1.4.0 单文件版及同目录 package.json、Codex 路径和 Bubblewrap。测试代理只收合成资料。入口仅在 offline/g1 作用域接纳 pi 验收，正式配置不变。每次 RPC 为新进程，独立文件与网络空间，只有测试 Unix 套接字。模式 P0 以宿主披露查证。R1 先锁计划，R2 读取冻结稿，最终停在本人决策前。

只接受对应 prompt、模型、推理档和唯一成功的 agent_settled。agent_end 后仍可能重试。未知事件、重试、未完成、截断、错误输出均不推进。用量按响应 ID 记录，缺金额保留未知。合成端点和声明家族不能证明服务商的实际模型、视觉能力和收费。

运行 `bash tests/g1_lab.sh P0 P1 bridge P2 forged invalid broken cross recovery` 可比较目录、查询和出口。P1 使用简短技能目录，bridge 在新会话中仅提供四项授权查询，P2 增加本阶段的 submit_gate。每次只处理一个请求。候选收据与查阅记录绑定，终态只回收据，正式落账仍由宿主核对租约。断连后重开临时账本，重试使用全新会话。脚本只使用本地模拟响应，输出字节量和进程耗时，不估算模型费用。

每轮派工时宿主核对未结调用、来源版本、阶段、租约和原调用清单。离线 G1 还须保有 local 对该任务的访问权。工具查询、同号回放和暂存收据均在处理前及发回前检查，正式收取结果在同一写事务内复核。失效即终止本会话，重新授权后按新调用查阅。运行 `bash tests/g1_lab.sh revoked revoke-stage revoke-final invalidated`，在独立临时库从另一连接分别于首次搜索、暂存计划、回传收据时撤权，或在首次搜索前作废调用。验证请求数止于注入点，无后续验收结果。

运行 `bash tests/g1_lab.sh old-staged old-ref old-receipt old-page bad-archive restore-archive recovery`。R1 暂存后断线，重开临时账本。旧暂存结果、旧引文和旧收据分别被拒绝。旧分页游标只得到 STALE，重新检索并提交新依据后可进入 R2。冻结档损坏时保持阻断，不取工作区已改内容。回填同一份原始字节后可恢复，仍停在待人审。

运行 `bash tests/g1_lab.sh terms trace` 复核有向术语线索。trace 从前端查接口前缀，翻到第二页取得服务端声明，再合读三处原文区分 GET 和 POST。网关和权限仍须另查。离线 G1 宿主可给 P2 或 bridge 的单个合成任务指定 `term_leads`，例如 `[{"term":"分类","target":"标签","source":"C1","destination":"C2"}]`。最多 32 条，随任务和资料版本冻结，模型无权登记。两端均须在当前关和角色可见的 Wiki 或源码中找到相应词。只在首轮搜索实际命中线索来源时提示，指定仓库、翻页、同批已含目标词或无余量时不提示。保留原词结果，每批总计不超过 5 词，最多另提示 2 个目标，字节计入原预算。模型可忽略或另行查证。线索本身不产生目标资料的阅读回执，不发布为项目同义词。

实验入口另可指定 agy-cli/gemini-4-neon 路由名，仍仅连接调用者提供的 Unix 套接字。网关应在实验外单独校验订阅、模型回执、合成样本和请求额度。不得将模型别名或模拟结果作为正式接管依据。

### 独立追加核验

新 v2 需求冻结原产品协议和 review-plan、review-review、review-work 三份角色增量的组合指纹。旧指纹继续原协议。R1 对照 entries，逐项以 covers 绑定前关规则的关号与 ID，prior_approved 标明签认状态。R1 看不到本关稿、返修、工作端假设或 R2 结果。R2 的 observations 与原计划仍然一一对应。候选引入的新反例放 additional_checks，ID 独立唯一，base 引用原计划。G1 现状和可行性必须覆盖，共用原句可合并。

在逐字引用版的十六进制版本值后附两个换行符及 review-links.txt 原文字节，再取 SHA-256。新增独立验收版本只在 G2–G4 的 R2 核对计划项与规则的对应关系。每项观察通过 id 匹配冻结计划，evidence 需覆盖该项 covers 中所有规则编号。多关继承同一编号时可共用引文，同一来源的其他规则只可补充。交换两项证据或遗漏其中一条均返回 UNBOUND_PLAN_RULE。沿用原有假设排除、逐字引用及 G4 双文件校验。旧版本任务保留原合同及校验。

新任务的验收版本按顺序对场景关联版的十六进制版本值、review-outcomes.txt 和 review-prototype.txt 原文字节以单个换行分隔后取 SHA-256。前三关的 R1 与 R2 依据业务结果判断等效方案，只有 G3 加载离线验证范围。原有任务按冻结版本继续。

场景关联版使用上述逐项引文版的十六进制版本值、单个换行符和 review-scenarios.txt 原文字节计算 SHA-256。只在 G4 盲复述冻结后的 R2 正式核验时，根据本单冻结的 G2 scenarios.md 检查每个场景与所在观察的证据是否至少关联一条规则。场景与观察无关联返回 UNBOUND_SCENARIO。跨规则、跨来源场景任选一条相关规则归入，仍须完整核对后果。全局场景只计一次，已有规则逐项覆盖与交付双文件核对照旧。

verified 必须逐字命中本关独立收到的原始需求、本人答复、有效知识原始依据或实际打开的同版 Wiki 与代码。保留行段、版本、引文指纹和适用的回执。未给依据转补证，伪造或越权引用阻断。原文能否支持判断由验收端负责。W 显式标出的非阻断条件、拟新增能力和缺口由 R2 逐项核对影响和验证方法，保留未核实身份。不得将验收侧的单方改写当作新事实。两种实验客户端出口与常规入口共用核验。

tests/g1_baseline.py 针对改动前二进制记录原始反例。tests/g1_lab.py 使用有独立依据的正例，历史兼容脚本只在临时副本升级模拟答卷以声明假设，保留原合同测试和断言。参考 in-toto Statement 的对象摘要和声明绑定方式，不依赖额外服务。

### 时间与依赖的离线比较

gex_storage::shadow::Shadow::copy 只接受独立备份，经原完整性、签认、对象和父链检查后在内存副本运行。simulate 用有效批准包、幂等请求及上一安排序号模拟时间表，不能授予发布权限。每个安排先写有序 UTC 秒起点及版本，下一起点为右开终点，空版本表示停用。freeze 保存代次、事件、业务时点、时区与秒精度口径、实际版本和摘要。回放重新核查现有权限、撤销和来源状态。原 projection 保留，未知日期不补写。模拟事件、关系、通知只存在于副本。影响追踪使用环境、项目、任务、代次、关、类型、对象 ID 和版本，拒绝孤儿和循环，按有效关系递归并保留旧链保守结果。未切换生产选版。

### 场景终态和独立交接

G2 将可比数量和枚举放在 invariants，引用真实规则和关联场景。限定对象、范围、前提、时点及状态，只有同一维度可比较。规则预期与场景终态不符时退稿。程序将通过的结果写入本版设计正文并由 G4 确定性合成引用。G2–G4 的 R2 必须分别给出同一组测量 ID 的实际值及观察依据。具体语义与观察真实性仍需独立判断，未声明的自然语言不能靠数值校验保证正确。

G4 首次复述仍只提供文件。冻结后，R2 对每条正式规则提供 handoff_checks，引用锁定复述的文字并说明核对结论。漏项、伪造复述和无依据结论阻断，冲突或不确定转返修。原有 open_questions 的逐项复核继续生效。

### 隔离的 Pi 跨关验证

Linux 运行 cargo build --locked -p gex-cli --examples 后，设置 CARGO_TARGET_DIR 为绝对构建目录，python3 -B tests/g1_lab.py four。只用临时 HOME、模拟工作稿和本机 Responses 夹具。Pi 通过 RPC 接收原始 PNG，关闭自动转码并核对用户消息内的原图字节，夹具再核对实际请求图片哈希。R1 不见本关草稿，G4 盲读与对照分开。offline/review 限模拟路由，模拟批准只写内存。工作端使用测试程序，不证明视觉理解或真实订阅质量。

g1_trial 可在另行授权的合成题对照中用固定 DeepSeek 稿与显式 GLM 路由，来源为实验者声明，必须另核服务端回执。固定稿不代表执行过 Codex。实验入口无审批。正式配置不接受试验路由。

G1 追加核验的 claim 也可用 analysis.current 或 analysis.feasibility，先按原有规则定位候选原句，再与独立来源分开核查，禁止以出处原文顶替候选主张。G1、G2 两个方向都成立且影响显著时，R2 可直接交 ARBITRATION，同附工作稿原句、独立出处、方向、代价、反例与改选条件。沿用原有裁决权限，不能作为通过。

### Snapshot skill navigation

In the G1 inquiry, L1 verifies the same root and dependency closure as L2. Its routing entries contain original link lines, explicit condition/exception markers, line numbers and source digests. L1 is an index only. It does not consume L2 or satisfy an evidence requirement. L2 retains complete text and dependencies under the existing role and project grants.

### Review recovery lab

Only a disposable in-memory copy of offline/review with a fixture Pi route may reset an unsigned review. Validate before copying, preserve the approved chain and original W evidence, restart at the earliest unsigned gate with a new generation and a fresh blind plan. Reject stale replies. Rerun browser capture for G3. A closed packet is read only. The lab does not switch deployed routes or migrate a live account.

### G0 comparison mode

For a reviewed first gate, risk.track from existing W and R1 calls can produce route_preview on the owner status. No extra model call is made. Both entrances keep their original reviews floor. Mixed items require matching independent references and owner approval before creation. Coupled work requires a parent analysis. An independent veto or missing local boundaries blocks the fast route. FastLab only exercises F1/F2 on synthetic packets. Its simulated confirmations are never workflow signatures.

For a local G1 vote, the host records hashes of request entries and disclosed originals in the worker receipt. Search snippets are excluded. Repeated identical disclosures share one reference. Multiple distinct windows with the same ID require clarification before that ID alone can support a fast draft. These receipts prove disclosure, not semantic correctness.

`Workflow::fast_lab` checks owner access, the active generation, the completed worker invocation, its receipt and the source version under one read transaction. The shadow history is bound to that projection and the confirmation policy. Restore only against a fresh projection and a separately trusted history digest. Missing, duplicate or unknown references freeze the draft and escalate to standard G1. A shadow run never updates the live ledger. Run `python3 -B tests/g1_lab.py fast` with the isolated Linux fixture environment used by `four` to compare restart and normal delivery.

### Metered single-gate exercise

Only an explicitly chosen synthetic gate in the isolated Pi lab can use a second, metered sample route. Bind both probes and the selected gate to the deployment. A missing probe, unsupported gate, or out-of-budget request fails closed. The entire mixed run is marked fixture-only and stops before any synthetic owner reply at the sampled gate. The caller must independently verify the free provider, exact synthetic input, request count and per-request cost.

For assured R1 only, prior_rules groups byte-equivalent parsed rules with equal approval status. covers lists every original gate-qualified key. The host validates the returned plan against ungrouped rules. It never infers coverage for omitted gate keys. R2 and W keep their full previous projections.

A fixed-plan control pins fixed_plan=true in the lab manifest before task creation. It uses the offline planner for the selected gate and a metered sample only for R2. It cannot change an existing plan or count as end-to-end verification.

### Cross-task rehearsal

workflow::portfolio consumes host-verified projections for experiments only. Separate approval pins the parent and split proposal. Missing coverage requests local analysis, contradictory scope returns to the parent, and missing active decisions, cycles or orphans stop the split. Before G3, freeze an independent risk set for each dependency. Reconcile eight boundary fields or cite the exact shared conversion and trigger. A failed repeat invalidates the earlier mechanism. The final review must address the same risks again on the current packages and include the full user journey. Every dependency is rechecked before aggregating the goal. A simulation is never a signature, a board task or authorization to close.

### Layout observations

Capture the default first screen and terminal state, save the original screenshot, then reload in the same isolated test tab at 768 CSS pixels. Restore device metrics even on failure. Record horizontal overflow, control clipping or center occlusion, intersecting SVG text rectangles and missing local targets. Bound each scan to 128 nodes and return up to six indexes per control warning with an explicit partial flag. The hashed trace contains the observations. R2 receives counts and indexes with one terminal image. A geometric warning is a lead, never proof of acceptance or failure.

For assured blind handoff, an answered question has status resolved, file, quote and reason. Require the verbatim excerpt in that exact file. Explanations cannot stand in for evidence. Minor issues still require a concrete reason. Keep the older reason-only format solely for the historical path.

G3 with a declared G2 invariant uses the final visible text in one data-pm-result element for its scenario. The observer reads the rendered number or enum, never the expected value from the element attributes. A missing, duplicate, hidden or contradictory result triggers a revision before R2. Text prompts, approval and production behavior remain separate evidence. Without an explicit invariant, semantic judgement remains with R2.

R1 can explicitly select a frozen prior_rules group via covers equal to that group's ref. The reference has no meaning outside its projection. Expand only a matching group and matching original source before canonical validation. Historical explicit arrays must pass the same source and full coverage checks. Current gate guesses, missing groups and different approval states cannot be substituted for one another.

The cutover2, cutover3 and archive4 fixtures in tests/g1_lab.py use a disposable legacy protocol stub to build synthetic history. During migration and replay only Pi may review. The only route override is for an offline/review single-task memory clone with an exact connection-local mapping of retired route, new route, generation and original seal. Require each retired attempt to be superseded or an already approved ancestor. Invalidate old work, reject stale replies, repeat without a second generation, and retain the source status. Closed history is read only. Disk and production deployments never qualify.

G1 R2 receives analysis citation instructions. G2–G4 R2 instead distinguish plan hypotheses from approved commitments, require a demonstrated failure in scope for a mandatory revision and preserve each check. The phase-specific instructions and common template are jointly versioned.

The literal-v2 investigation cursor binds the ordered, trimmed ASCII-folded query terms, the role and frozen projection, kind and repository. Each term advances separately. Skip disclosed excerpts before filling each two-result window. Do not consume the next new result on lookahead or any position on a rejected page. Original READ evidence remains distinct from excerpts. The legacy all-kinds first page keeps its historical behavior.

### 独立验收的返修依据

仅对绑定当前 review_version 的 R2 生效。验收计划确定检查范围，不能单独授权新业务功能。退回示例：

```json
{"verdict":"REVISE","findings":[{"base":"T1","source":"G1/B1","quote":"同一时段只接受首个预约","failure":"提交时段后若两个窗口同时确认，两单都可生效。"}]}
```

每项引用冻结计划中的检查 ID 或用 additional 标注新反例。引文须逐字来自 entry/原文键、answer/序号、已签前关 G数字/规则号 的 behavior、task/键、project/键 或已披露的 constraint/ID。未批准上游、计划、候选和搜索摘录都不能代替授权。语义仍由 R2 判断。没有依据的推测应说明不适用，关键缺口走 NEEDS_INPUT，两个可行方向沿用 ARBITRATION。

宿主整组校验后生成唯一的反馈正文和逐项复验记录，保存来源和引文指纹。任何一项伪造都不能消耗 W 的返修次数，也不算通过。独立和看板入口给出暂停原因，仅由明确重试恢复原 R2。工具暂存仍可在原有纠错限额内补交。旧任务的字符串合同与程序自身的预检、盲复述冲突分开处理。运行 cargo build --locked -p gex-cli --example pi_workflow 后，用 python3 -B tests/g1_lab.py scope-retry 在隔离目录验证误退、重试、合法返修和逐项复验。需已安装 Pi、Rust、Ego，模型服务采用本机合成回执。

### 旧单副本的跨进程恢复

仅测试 offline/review 下的合成历史。使用现有 rusqlite 的 backup 与 serialize 功能，不增加运行服务。主管进程独立保管回执摘要，临时目录内仅保存独占写入的 SQLite 镜像和配套清单。再次启动时核对回执摘要、镜像字节、配置和路由，先只读解码，再恢复到新内存库。旧代次的任务、签封及两端路由按项校验，只在该连接重建临时映射。普通文件检查继续拒绝缺映射的迁移后副本。

通过 scripts/check-paired-restart 分别执行 disk2、disk3、disk4。前两例在迁移前、迁移后、重新验收后三次结束进程，核对已签材料摘要不变、旧回复失效、原稿未重写、重复恢复不多生成代次。第三例验证归档包原始哈希、逐字节重建和截断拒绝。错误的清单摘要、错路由和截断镜像都须在模型请求前拒绝。该测试不提供正式库写入口，服务上线仍需正式密钥保管与部署授权。

### 工作端快照工具事件核对

Linux 隔离验证入口 worker_audit 只核对一次串行 Codex exec 事件，不运行模型，不打开账本。events 为原始 JSONL 字符串，attempts 按 gex-engine/src/session.rs 的请求、工具、参数摘要、结果摘要和错误记录，staged 为宿主另存的单字段 receipt 对象。两项对照材料须来自同次宿主记录，不能采信模型自报。实验样例使用合成数据，不能把离线核对结果当成放行凭证。

每次只允许 gex 的五个快照工具，起止事件须匹配，结果逐项对应。允许一次 payload 纠正，最后一个工具必须以 W 身份暂存并返回相同收据。唯一终态只回收据，核对 CLI 末条用量。额外资源接口、客户端告警、并行或缺失事件、交换调用次序和替换引文都停止。验证器只检查已发生的事件，启用前还须限制实际工具声明和执行权限。现有无工具路径拒绝所有工具调用。

## Linux 双客户端候选构建

`cargo build --locked --features pi-runtime --bin gex-rs` 用于隔离验收。候选构建的独立入口、看板和本地任务共用绑定的运行配置，本分支默认构建也只接受 Codex 和 Pi。候选构建缺少配置时拒绝启动新推理，禁止回退到旧客户端。未迁移账本不能通过换环境变量接管。

默认读取 `~/.config/gex-echo/routes.json`，可用 `GEX_AGENT_ROUTES` 显式指定另一份私有配置。示例中的路径均须替换为受信任的绝对路径，禁止符号链接。网关套接字由当前用户独占，所在目录也须私有。两端不得共用文件或套接字，配置中不接受凭据或额外字段。

```json
{
  "worker": {"binary":"/opt/worker/codex","socket":"/run/user/1000/gex/w.sock","model":"gpt-6.3-astra","thinking":"high"},
  "reviewer": {"binary":"/opt/review/pi","socket":"/run/user/1000/gex/r.sock","model":"agy-cli/gemini-4-neon","thinking":"off","timeout_secs":900,"images":true}
}
```

- 仅 Linux，依赖 bubblewrap、Codex CLI 0.177.4、Pi 1.4.0 及与 Pi 同目录的 package.json。分别修改 worker 与 reviewer 的 model、thinking。工作端识别 gpt-*、deepseek-*，验收端使用 服务商/模型名，另识别 gemini-*、glm-*、qwen-*、kimi-*。两端须不同家族，选择端点实际提供的型号。支持 low、medium、high、xhigh，验收端另支持 off。标准四关、快车道、联验、快照调查和评测统一读取各自角色的 timeout_secs（1–900 秒整数）。工作端省略时使用 900 秒，验收端须显式填写。
- 每个进程只挂自己的端点。默认模式下，网关负责上游鉴权和服务商核验，需要另行提供。示例配置沿用宿主披露，两端均不开工具。R1 的输入独立于工作稿，R2 另起进程。G3 经浏览器核验后传图，G4 另有盲复述。
- 可选 Codex 官方登录。给 worker 添加 `"login":"chatgpt"`，仅用于 gpt-*。此时 worker.socket 必须直通 chatgpt.com:443 的 TLS 字节流（例如 systemd-socket-proxyd chatgpt.com:443）。仅向工作端只读挂载本人权限 0600 的 ~/.codex/auth.json，不读取个人指令或插件。到期后在宿主更新登录。此模式使用宿主查证，工作端的 g1-mcp-v1 需要可校验工具请求的 Responses 网关。Pi 仍走单独的 Responses 端点。
- 配置在账本创建时绑定。切换模型前留存旧配置与账本，用新账本接新任务。若保留历史 Multica 单，在新 multica 配置的 archived_issues 数组中填写旧单 UUID，避免重复接单。
- doctor 检查本机文件、套接字和客户端版本。image_declared 表示声明，image_verified、provider_verified 保持 false。检查不发推理请求，不能证明远端可用、模型身份、视觉效果或资费。配置改变时禁止原地续跑。
- 在仓库根运行 `python3 -B tests/paired_cli.py /绝对路径/gex-rs 4`，末尾分别用 1、2、4 测试签认次数，需要上述客户端、Node 及 ego-browser。测试仅用临时项目和本地合成响应，覆盖断线重试、过期回复、四关、截图、盲复述和旧端零调用。另跑 `cargo test --locked --workspace --features pi-runtime` 验证重启、看板锁、备份恢复和交付验真。默认构建仍须完整运行历史兼容检查。

### Linux 候选构建与历史合同

在已装好兼容测试依赖的 Python 3.11 以上虚拟环境中运行 `scripts/check-paired`。PATH 需要前述客户端、浏览器与 Node。只用本地模拟网关和模拟看板。默认构建另跑 `scripts/check-compat`，两组结果有重叠。

基准为 [v0.0.2 对应源码](https://github.com/Hui4691/Gex_Echo/tree/265b203f127bea1f3a8664653b14e83d1b6163ea)。脚本核对历史文件摘要后仅在临时副本替换客户端。缺失基准、替换位置不唯一或业务测试方法变化均应停止。

| 原检查 | 候选构建的对应检查 |
|---|---|
| 历史结果与候选协议 | `scripts/check-paired runtime` 只跑隔离进程模拟器。保留历史 5 个方法，另测模型身份和事件。对历史结果，先验证 Pi 候选运行库拒收旧协议，再在测试客户端以 archive-v1 回放原有成功与三条拒绝断言。Codex 与 Pi 进程的事件流均注入旧结果做反例。候选运行库不编入历史解码器。 |
| test_rust_runtime.py 的 doctor 和 harness | `scripts/check-paired entry` 用 paired_runtime.py 核对 Codex 与 Pi 的版本、模型、事件、角色、凭据隔离和禁用工具。原有五项保留对应方法，另查缺失与伪装的客户端、错误模型和计量。无宿主密钥透传。 |
| 长输入、图片、清理和超时 | 核对输入、文本与图片摘要，按进程检查临时目录清理和子进程退出。版本探测计入调用总时限。隔离回执记录新目录的摘要，材料加载清单保持未知，不能据此声明正式盲评。 |
| test_rust_engine.py、test_rust_learning.py、test_rust_evaluation.py | `scripts/check-paired parity` 用 paired_mapping.py 迁移模拟器安装、环境与路由指纹。模拟客户端使用原题的应答及故障分支，核对 10、5、6 个方法的语法树后执行。 |
| test_rust_board.py | entry 复用原看板夹具，核对代建来源、错误项目与负责人、过时和非本人签认、验收端断线重试。三种确认频次均检查 4 次工作请求、9 次独立验收请求和唯一归档。 |
| release_smoke.py | 先核对历史脚本摘要。对同一解压出的 Linux 可执行文件，设 `GEX_TEST_BINARY` 运行 `cargo test --locked --release -p gex-cli --features pi-runtime --test portable`，再执行 `python3 -B tests/paired_cli.py "$GEX_TEST_BINARY" 4`。前者在空 HOME 和无 Python 的运行 PATH 下检查重启、核签、还原和渲染。后者检查真实客户端、协议、请求数与旧端零调用。Python 仅供测试夹具使用。 |

通过以上本地测试仍须独立核实供应商、迁移、正式流水线及真实业务验收。

在干净的 Linux 工作树执行 `scripts/check-paired-package` 可在临时目录复跑候选构建、校验、解压及两组冒烟。版本附带 Pi 和版本分支标识。打包器在生成文件前核对二进制的版本。该命令只用于本地验证，不触发发布。

### 跨构建恢复演练

在 Linux 上运行 `scripts/check-paired-restart`。需保留脚本内 source_ref 指向的切换前 Git 历史。脚本用 git archive 导出该提交的源码，单独构建历史 pi_workflow 示例写入合成副本。当前工作树的 Pi 示例在新进程里检查独立传递的摘要、已签内容和原稿。历史构建缓存位于 Cargo 目标目录的 legacy-writer 子目录，和当前版本分开。检查期间用失败记录器替换原工作端和历史协议模拟器。

- G2 等待本人回复、G3 等待对稿验收。临时副本切换到新代次后从 R1 开始，旧回复失效，重复恢复不产生新代次。每关仅调用 Pi 两次，G3 重新回放并核对截图摘要。
- G4 已结案。移除路由配置并指定不存在的 Pi 路径，校验归档摘要、重建相同字节，迁移请求返回 ARCHIVE_ONLY。

实验保留离线标志，固定指向临时目录的合成端点。真实业务库迁移、通知和外部服务接管须分别验证。

同一脚本另建一份包含上述三张单的数据库。迁移前核对全部任务及代次。遗漏任何一单或使用旧代次时拒绝切换。在内存副本的一次事务中更换验收路由，只为两张待验任务分别新增一个计划事件与一条本地通知。重放后校验旧事件、签认、结案记录和通知数量。旧版封存记录仅凭独立摘要和临时清单在离线副本验真。正式库和外部通知发送不在演练范围内。

### 旧单迁移中的通知与签认

`scripts/check-paired-restart` 的三单合成副本在 G2 留存一笔历史未签挑战和一条已回读的模拟看板通知。迁移时原挑战仍关联已失效的老代次，原评论和签认逐行保留。清空当前卡片的展示与送达版本，重验后重新展示，收到新回执才允许回复。重复送达只保留一条新通知。现行宿主在同一事务生成并消费挑战，历史未签记录由测试专用副本构造。此项只验证本地存储与恢复，线上评论回读单独验收。

### Linux 分发检查

默认发行与候选包仅限 Linux x86_64 GNU 原生环境。默认发行使用空临时目录作为 RUNNER_TEMP，运行 bash scripts/check-linux-release，检查单一 ZIP、校验清单、解压二进制、平台与独立四关回归。候选使用 bash scripts/check-paired-package 单独核验。其他平台原生兼容测试不生成发行包。脚本只在本机生成或核验，发布仍按仓库原有触发条件与权限执行。

### Linux 候选运行环境与兼容回归

在 Ubuntu 24.04 x64 上使用 Python 3.14、Node 24.22.1、Chrome 或 Chromium、bubblewrap 和稳定 Rust。CI 的 `scripts/prepare-paired-ci` 在临时目录校验并展开 [Codex 0.177.4](https://github.com/openai/codex/releases/tag/rust-v0.177.4)、[Pi 1.4.0](https://github.com/earendil-works/pi/releases/tag/v1.4.0) 和 [Ego Linux](https://github.com/opencue/agenticbrowser/tree/46f85faad91b63300b163e98494d1c31ead748d2/package/ego-linux)。前两者复用发行包，Ego 按锁文件构建浏览器执行组件。检查系统隔离、归档摘要和浏览器组件后才登记测试路径。可用 GEX_CI_ARCHIVES 指定含三个同名归档的本地目录，仍须通过相同摘要校验。客户端仅供测试，未随发行包分发。

`scripts/check-compat` 将默认版和示例复制到本轮临时目录，并提供无空格的 Python 解释器路径供历史脚本使用。`scripts/check-paired all` 单独构建候选，依次核验运行时、看板入口和历史行为映射。两个步骤串行运行，避免共享 Cargo 目标在复制期间变化。真实客户端进程只连本地合成服务，不能据此认定线上身份、费用或业务质量合格。

### 快速通道的独立计划与回放

F2 影子试跑的 R1 根据原始需求和已核验范围先独立判断。局部可交付时仍返回完整 plan 数组。也可单独返回 {"stop":"missing_evidence","reason":"缺少旧版本范围"}。stop 仅支持 sensitive（超出局部）、missing_evidence（缺必要依据）、scope_changed（需本人重定范围）。前两种升至标准 G1 逐关复核，后一种等待本人决定。原样冻结原因并按版本回放，均不调用 F2 工作端和 R2。混入计划、空原因、未知值或陈旧版本均拒绝。影子结果不改变正式任务。

v2 项目默认确认四次，允许查看影子比较。若本人要求每单逐关签认，新项目使用 `init --require-all-gates`，已有项目或看板在与 `review_count` 同级设置布尔值 `require_all_gates: true`。该设置仅与四次审阅兼容。与一次、两次审阅或 v1 同时设置时返回 BAD_REVIEW_POLICY。接单时冻结此要求，后续调整配置只影响新单。锁定的任务不显示快速建议，也不能用影子入口启动 F2。缺省或 false 保持原策略。

独立入口的状态和看板 watch --once 的 JSON 在 v2 第一关待确认且适合快速流程时提供 route_preview。它列出当前标准审阅次数、只确认交付和分别确认范围与交付两种模拟方案。该字段不触发启用、不改变通知和签认。试验单、其他分流、其他阶段不显示，拆分原文及内部参数不进入该字段。

第一关待确认且建议继续时，独立入口和模拟看板通过 intake_preview 区分无关事项与相互依赖的需求。前者需工作端和独立计划给出相同的原文片段，每段在冻结的需求正文 row1 中只出现一次，互不重叠。按原文顺序展示，只有附件命中或双方引文不一致时保留整体审阅。后者先确认总体 G1。两种提示均不自动建单或缩减审阅次数。

在 Pi 配对运行时，非试验的主单首次审阅通过、需要确认分列或总体范围时，先在 G1 等待本人决定。该原因随审阅记录冻结为 intake_track。普通「通过」表示继续原单，G1 已确认的内容不再重复打包。一审项目随后确认 G2–G4，两审项目随后分别确认 G2 与 G3–G4。风险升档仍可增加停点。普通单、修订中的局部调整和已拆子单不因这项比较增加确认。

### 独立项目确认分列

Linux Pi 配对版本在独立项目中支持本人分列无关事项。运行 `gex-rs separate <卡号> <rev>` 查看原文、各单原句、未分配文字和 binding。若未分配文字包含适用条件或遗漏的目标，保留原单退回调整。确认分列时运行 `gex-rs separate <卡号> <rev> --confirm <binding>`。普通「通过」继续原单，模型和看板消息不能调用这个本地确认入口。

确认与原单终止、建单在同一事务中完成。原单保留终止记录，不签发 G1 规则。新单仅拿到本项需求文字，沿用同版授权资料和原项目审阅下限，按原文顺序分别从 G1 开始。相同确认重放返回同一组卡号。未分配文字只留在原单与分列记录。存在多份输入、媒体、补充答复、既有父子关系或修订时不自动分配上下文。该命令不向 Multica 写入。

影子运行默认只在 F2 等待确认。选择两次确认时，F1 范围未确认前不得发起 F2 调用。每次模拟确认都重新校验当前来源、策略和阶段版本，两个阶段须使用不同的回复记录。升档后，快稿确认不能作为标准流程的签认。独立入口与模拟看板均覆盖交付和升档，回放只在隔离副本中进行，项目策略与原始签认保持不变。

影子运行复用已核验的 G1 原始需求和 R1 计划。宿主在一次读事务中验证同一任务、代次、来源及 W、R1、R2 已完成调用的回执。F1 审完后，按策略先等范围确认或直接进入 F2Plan。F2 的 planning_basis 仅提供原始需求、F1 已核范围及引用 ID、当前版本。引用 ID 不授予文件权限。F2 计划按原始需求和继承引用核验，冻结后才允许接收 F2 工作稿。

每步先 freeze_draft。随后 review_basis 向 R2 提供冻结稿、计划及绑定值。submit_review 只收验收结果，宿主回填工作稿。结果须引用当前稿摘要与绑定值，每个计划项恰有一条带 ID 和实际观察的记录。错稿、换计划、重复或漏项不推进。范围变动先停问本人。影子回放重建计划、原稿和回执集合，并比对宿主单独保存的最终摘要。旧的合并提交记录缺少先验计划或独立冻结稿，不能作为新式确认依据，需从已核 G1 重新模拟。正式任务、签认和交付版本不变。

执行 `cargo build --locked -p gex-cli --example pi_workflow` 后运行 `python3 -B tests/g1_lab.py fast`。本地合成端点验证四关流程，F2 另用内存夹具模拟计划、重启、错稿拦截与确认，不计为真实模型验收。

Linux 上使用 `scripts/check-paired shadow`。独立入口和模拟看板分别在临时项目生成 G1，复制数据库后由 `fast_shadow` 复用同代工作稿、计划和验收结果。只有 W 和 R1 负责分类，R2 必须给出完整低风险意见，明确否决不能继承。F2 使用三个隔离的客户端进程，Pi 先制订计划，Codex 看不到计划，第二个 Pi 进程核对冻结计划和工作稿。每次调用前后重验权限与来源。运行回执单独保存于本次模拟，不写入正式用量或签认。

本地回放覆盖正常待确认、权限变更升档、复用 G1 响应、失效的 R2 调用和规划期间撤权。测试使用 Unix 套接字合成回复，无法证明供应商身份、模型质量或实际费用。

#### F2 对第一步的继承

从同代、已核验的 G1 进入两步模拟时，宿主从工作稿摘要指向的冻结对象取得规则，补入当前版本的澄清问答和有效决定。第一步的流程或可行性与目标或现状相同时只发一份。F2 不接收上一关的计划、评语、偏好或查阅轨迹，原文引用只认当前可见的原始需求 ID。回放先从账本重建 F1 并核对前两条记录，决定或来源变化时旧结果失效。

F2 的独立计划与标准关共用规则覆盖检查。计划项通过 `covers` 指向同一来源的一条或多条规则，例如 `["G1/B1","G1/B2"]`。仅覆盖原始需求行而漏掉该行第二条规则时返回 `INCOMPLETE_UPSTREAM`，引用不存在的规则或错配来源时返回 `BAD_UPSTREAM`。二者都在起草前停止。

`scripts/check-paired shadow` 在同一份导出需求上分别演练只改提示、允许跨租户下载、部分成功时重试成功项。后两种合成验收结果故意保留 PASS 并报告非局部影响，验证宿主仍然升档。合成回复不证明模型能自行发现这些问题。

来自已审 G1 的 F2 工作稿在发送给 R2 前先由宿主检查。工作端提出范围变化时先等本人决定。非局部影响、无效引用、缺少必交内容或夹带额外字段都会保留原稿与原因并退回标准第一关。此时不会请求 R2，也不会生成验收通过或本人签认。合格的局部稿仍需 R2 按冻结计划独立验收。回放同样执行这些检查。

### 技能引用预算

授权快照的 read_skill L1 返回 l2_bytes，表示首次完整展开该技能与全部引用所占的查阅字节，按 L2 逐条序列化口径计算。它不代表模型 Token 或费用。重复读取已提供的同版内容不会重复占用字节。

若一批技能超出剩余额度，返回 LIMIT、required_bytes、unread_count 及前八个未返回的资源 ID。required_bytes 排除已读与批内重复项。超限批次不会登记部分原文为已读，逐项缺口仍由宿主保留。L1 不能替代 L2 的必读原文，缺口存在时无法提交验收。

### G1、G2 方案裁决

v2 独立验收交出两个有依据的可行方向时，当前状态返回 `directions`，键为「选择当前方案」「选择另一方向」，值为原稿引文和备选方向。本人通过 `record_reply` 或看板回复对应键。按任务、代次、事件和本人身份验证，从冻结的 R2 取出被选原文，沿用 `CHANGE_SCOPE` 记录为本单补充。该关重新起草、独立制定计划、验收，继续原签认策略。未选方向、旧稿和验收评语不会作为本次选择带给 R1。若改变前关决定，使用「更正G1：具体变化」等原有更正入口。

直接回复当前通知，另发评论须带对应的 V、R。看板会省略链接等内容，选项无法原样呈现时请用「调整范围：具体说明」。达到返修上限的普通裁决无方向快捷回复。两个入口都保留「调整范围：具体说明」与「终止：原因」。选择不签认、不复用为跨单记忆。Linux 离线检查在构建 pi_workflow 示例后执行 `python3 -B tests/g1_lab.py 模式`，模式为 choice-one、choice-pair、choice-current、choice-other。合成响应覆盖账本恢复、审阅频率、重复与过期答复，无法据此判断真实模型是否选对方向。

选择当前方案时，宿主把同关原候选的对象摘要冻结到新代次。仅 W 可按既有上版稿规则读取。总量不超过 12 KiB 且允许预读时直接提供文件，否则先给目录再按 ID 查阅。选择另一方向或自由调整范围不授予这项读取。旧稿不进入新 R1 或 R2 的材料目录，不能作为批准依据。Linux 双客户端的合成检查见 tests/paired_choice.py。

### 验收端迁移后的本人确认

仅在离线内存副本上，验收端迁移可能沿用尚未签认的原工作稿。确认时需验证旧任务头的代次、封存摘要、失效状态、同关工作稿与工作回执，以及新旧代次的对应关系。成组审阅时还须确认原稿位于旧任务头的前关依赖链中。复验沿用的未签稿仍按当前来源检查，不能享用已签修订基线的来源例外。原有正式修订仍要求前版签认包。

运行 scripts/check-paired-restart 验证重启后当前 G2、G3 回复只推进一次。混合样本同样验证旧通知作废、签认历史不变和已结案 G4 只读。该检查使用进程内副本，不回写归档镜像，不提供生产迁移授权。

### 同一分歧连续改选

- 仅本人在 G1 或 G2 对同一分歧连续发出明确选择时，新快照用最近一次选择更新最后一条答复。原快照和两次签认记录各自保留，其他答复编号不变。W、独立计划和验收均使用当前版本，仍须完成本关重验。
- 新一代尝试在宿主侧保存上次选择与分歧摘要。比较同关前置决定、两段选项原文（允许对调）、引文来源及版本与行段、取舍、反例和改选条件。单次阅读回执不参与比较。字段变化或缺少上一代绑定时追加新答复，语义冲突仍需澄清。普通范围调整不获得选择权限。
- 复跑 `cargo test -p gex-storage only_an_identical_consecutive_dispute` 与 `scripts/check-paired entry`。两入口模拟连续改选和过期确认，真实模型对语义冲突的识别需另验。

### 候选版 G1 工作与验收自主查证

- 仅 Linux 的 `pi-runtime` 候选版，在原配对配置的 `worker`、`reviewer` 内可分别显式加 `"investigation":"g1-mcp-v1"`。该配置参与部署指纹，已有单继续使用原配置。仅本版验收合同的 G1，且有冻结调查资料、未启用延迟阅读试验时启用。未启用的角色和其他关卡沿用原路径。命中条件后调查失败停在当前阶段，不回退实时资料。
- R1 只见原始需求及授权依据，独立制定计划。R2 另开会话，读取已冻结计划和工作稿，独立查阅原文。通过五个专用工具检索、读取与暂存。宿主逐次复核权限、任务版本、调用及路由，搜索摘要不能充当原文，跨会话引用无效。只有暂存回执与终答匹配、逐笔响应均未使用过，才能提交结果。暂存不签认。
- 用量中的 `calls` 计客户端执行次数，`identified_requests` 计可核的不同模型响应，`snapshot_reads` 计会话内检索和读取工具调用（含未命中，不含提交）。同一会话内查阅与提交共用总计量，无法拆分时本关 `read_requests` 为 null。缺失费用或总请求数保留未知。
- 运行 `scripts/check-paired entry`。其中 `tests/paired_inquiry.py` 以本机客户端配合离线合成服务验证独立入口、模拟看板、越阶段引用、伪造终答、响应复用和查证中切换路由。模型判断、服务商身份与实际成本另验。

- 工作端试验使用独立 Codex 进程。首次请求后，每次只在宿主成功处理一次工具调用后放行下一次请求。跨连接共用同一限制，长连接按请求逐次核对。试验只支持固定客户端的 HTTP/1.1 POST /v1/responses 与唯一 Content-Length。工具响应和终答都要与本次记录匹配。Codex 自动声明的资源列表、模板列表和 URI 读取没有快照读取权限，误调用立即阻断。正式启用前仍要核对客户端声明范围和真实模型误触情况。
- 已签前关可提供同一阶段采纳的 Wiki 或代码原文位置。G2 起按本关权限回查冻结资料，限定同一版本、来源摘要和行段，沿用 2 KiB 复用预算。搜索摘要、未采纳的材料、其他阶段的阅读历史和旧工具回执不传入下关。
- `scripts/check-paired entry` 增加 `tests/paired_worker.py`，分别验证 W 自查、双端独立查证、模拟看板 G2 衔接、伪造终答和三个资源接口被拒。客户端会话变少时模型请求仍可能增加，用实测账单评估合格交付成本。

### G4 离线验包与交接

`verify --archive <ZIP> --sha256 <交付时另存的摘要> --render` 不需要项目库或模型配置。接手者从可信交付记录取摘要。包内的清单和摘要不证明签认者身份。

- pm.delivery/2 保持原有 ZIP 编码及 pm.assembly/1。验包和合成共用来源与用途清单、页面表及 G3 静态入口检查。原型或演示必须有唯一对应来源。附带流程图和指南时校验关联来源与用途，页面 ID 对应 controls 的分块摘要，功能地图覆盖全部验收场景。
- 地图与交付场景不符、原型锚点或操作标记失效、PRD 与地图生成的页面表不符时拒绝。原始控制说明和需求原文不随包，实际原文仍由导出端按已批版本核对。离线验包不执行任意包内脚本，也不代表真人验收。
- Linux 候选构建后运行 `python3 -B tests/paired_handoff.py <gex-rs>`。使用本机合成响应，Ego 实际走冲突、空闲、改选恢复三条路径。逐字核对 G3 原型、G4 盲读和对照稿、最终 ZIP。销毁临时项目后另起进程，用空 HOME 和空 PATH 验包，截断归档必须拒绝。

### 父子单交付联验（隔离副本）

G2 联验从宿主取同一授权视图，按 `gex_delivery::portfolio::design` 绑定两端的部署范围、任务、冻结版本、G2 代次和候选摘要。设计摘要进入接口记录的 design 字段。缺少摘要不得出具联验通过记录。合并签认发生较晚，不用签认时间或当前关卡替代设计版本。

G4 经 `gex_delivery::portfolio::journey` 从当前账本重新组装各子包，逐字节核对，再用投影对照联验。所有子单都须属于当前拆分、部署及任务，四关获批并已结案。禁止将模型提供的包摘要当作宿主证据。后续两端只要一端 G2 换代，即使重新生成 G4 结论也必须重做相关联验。此函数仅核验，不能签认、建单或关闭父单。调用方须在一致授权视图内取数，提交前重新核实有效性。

依赖图在副本中按一次事件调用 Shadow::link_all 写入同组关系，环、孤儿、来源未确认和过期事件会撤销整组新边。旧版查询仍按原记录时间生效。计算受影响范围与写入去重通知共用一个事务，缺边时保留旧算法给出的更早关。

### G3 工作端自查（Linux paired-v1）

- v2 工作端交付交互原型时，在静态校验后、冻结前启动独立离线 Ego 环境。自查只读当次工作稿、功能地图及适用的终态条件，不读取验收计划。演示稿仍走原演示检查。自查结果不能替代 R2 的独立截图和轨迹。
- 正常稿不增加模型调用。浏览器发现未响应操作、终态不符或未捕获的脚本异常时，同次派工最多追加一次纯文本修复。仅携带原型及地图、控件说明、出错步骤、截短的可见状态和错误计数。控制台原文不转发。额外调用只能提交 REPAIR 和完整 prototype，禁止改写其他字段、补读或继续调用。修复后重复静态及浏览器检查。外联、运行环境或证据异常按原故障路径暂停。
- 失败首稿不进入独立验收。修好后两次调用分别记 SELF_CHECK、REPAIR。再次失败时保留用量、以 G3_SELF_CHECK_FAILED 暂停。用户明确重试才重新起草。工作端自查只作诊断，未把布局提示认定为业务缺陷。
- 本地合成故障复跑用 `python3 -B tests/paired_preflight.py <gex-rs>`，正常稿用 `python3 -B tests/paired_handoff.py <gex-rs>`。要求真实 Codex、Pi 与 Ego 客户端，响应仅由测试套接字提供。

### 跨单联验演练（Linux paired-v1）

- 只在授权副本执行。调用方提供同一读取时点的父 G1、拆分确认、两端已核对的 G2 接口摘要和当前有效性检查。每次调用前后复查。引擎不推断签认，不创建任务，不更新任何审批状态。
- R1 新会话只读父需求原文、关联双方编号和各自要实现的结果。计划每条给出 id、step、expected。无有效计划就结束。宿主将风险清单、拆分摘要和交接双方一起冻结。
- G2 联审另启 Pi，会话只追加计划、双方共同适用的有效决定和接口字段。每个风险须有唯一观察。未知、冲突和漏项均不放行。程序另查八个明确字段及已批准转换，模型逐项判一致也不能覆盖程序冲突。
- G4 联审前先校对每侧实际归档、当前 G2 代次、拆分与联验版本及 PRD 引文，再以新会话核对交付引文、原计划及跨单路径。保留观察和请求证据，前次观察不提供给本次会话。最终仍由宿主按全部子单和依赖重验。演练结果只作测试证据。
- 在两入口的独立数据库副本运行 `bash scripts/check-paired shadow`。示例只使用内置合成父子链和本地模拟端点，不代表用户已批准真实拆分或已验证真实模型。

### 父 G1 后的拆分登记演练

仅 `gex_storage::shadow::Shadow` 的隔离副本可用。调用方负责认证用户、核实当前授权和独立的拆分确认。宿主在同一事务复核副本中项目成员、任务绑定、来源、父 G1 代次及其有效签认、候选和拆分选择。只接受尚未派工的首次 G2 工作任务。再次提交同一请求也要先重验，迟到回复、旧决定和同号不同内容均拒绝。任何一个子项编号冲突时整组回滚。登记表只存模拟子项、对应决定及起步关卡，不能生成真实任务、签认或调度。生产库结构保持原状。

### 父单确认与子单派工（隔离候选宿主）

配对模式的 Workflow 提供 split_offer 与 confirm_split。本人先核对父 G1 候选及子需求边界，再对同一版候选和整份拆分提案分别确认。普通签认维持原流程。负责人身份、任务绑定、候选、通知、依赖、适用规则及原文覆盖在事务内复验。父单保留总体 G1，不再同时派发整单设计。重试同一请求会重新验证签认和子单归属。

覆盖目标、范围、方向、证据和验收条件，且父规则全部适用的子单可复用已确认 G1。验收条件必须对应适用规则的测试原文。引用匹配只能查出处，适用性由本人确认。继承保留父级来源与签认，工作量不重复计费。缺维度或仅引用部分规则时从局部 G1 开始。下游 G2 等待上游设计确认，关联 G3 继续等待机制联验。父单撤回会阻断旧子单派工和在途结果。当前仅在独立运行与看板模拟的隔离副本中演练，正式入口仍使用原签认流程。

### 独立计划的范围外假设

在配对版 G2 至 G4，R1 可以在看稿前给额外探索项标记 hypothesis=true。每个原文来源及前关规则仍需普通必验项覆盖。R2 对确实不适用的探索项保留原 ID，用 applicability=outside_scope、actual 写明范围依据并提供空 evidence。宿主单列这些理由，不计入通过数。必验项不可改为探索项，范围外项不能抵扣规则、交付文件或场景覆盖。早期计划未标记的项目仍逐项核验。

### 子单 G2 联验与 G3 派工

仅适用于拆分后有依赖的 paired-v1 子单。子单范围、适用决定及待补查维度单列，不占用原始需求来源编号。G2 的 design.md 对每条边显示一行，按方向（来自或交给）、对端编号、对象、标识、角色、状态、生效时点、异常处理、幂等规则、责任人排列。每个对端在对应方向恰好出现一次，隐藏在代码围栏内的行不能作为接口依据。

- Engine::review_mechanism 从同一数据库复核两边绑定、父单选择、当前有效的两份 G2 签认和设计。既有 1 次审阅策略下，存在交接依赖时至少需要 G2 成对签认。R1 盲列风险，独立 R2 只核对计划、共同决定和双方接口。读取材料前后及落账时复核版本。
- 同一事务登记调用、响应去重索引及内容寻址的回执。已返回但未通过校验的观察单列计量，不生成放行凭证。联验调用归父单。按需增加 joint_review 索引，历史库只读查询不建表，旧版没有凭证时仍阻止相关 G3。
- 每条相关边都须通过。重新派工、续租、提交和签认按当前有效版本复核；租约与在途稿件保留所用凭证。任一方重开 G2 后旧凭证不能用于放行。重启后重复查询已验组合不发起新调用。此处验证宿主 API，正式看板通知与用户入口另行验收。

### G4 关联交付复验

- 派工与归档共同使用 gex.g2/1，绑定部署、任务、版本、G2 代次及实际稿件摘要。Engine::audit_delivery_pair 从当前签认和派工凭证恢复独立计划。两个子单须已结案，G3、G4 须使用对应联验凭证。按实际任务编号重建完整包并逐字节比对，逐侧核对 PRD 引文后才向 Pi 提供别名和摘录。
- G4 独立会话读取原计划、共同决定、双方合同和引文。宿主重算审核结论，将试验调用记入父单 G4。未闭环的结果保留费用。通过的结果按原凭证、双方版本、实际包和上下文登记在可选 joint_delivery 索引。重试先核对当前授权、版本与实物再复用，同一份有效回执只记一次。关联通过只覆盖该交接，不代替全量子单、整体目标与签认。

### 父级整体验收与确认

- 父单仍由 G1 的拆分签认定位。family_manifest 只按当前归属和已批准的拆分枚举成员。review_family 接受完整的子单归档及每条交接的终验凭证。归档以拆分时的编号为键，宿主再按真实任务、版本、签认和派工凭证重建。多交、少交、顶替、错配或未交付都会阻断。
- Pi R1 只收原始需求、已签子目标和适用的父级规则。每项至少一条独立检查，额外检查也须绑定目标。宿主先持久化计划。R2 读取计划、关联方向及子单 PRD，不读取先前交接评语。重复段落按内容精确共享，按子单顺序还原，只有更短时使用。引用按各子单原文回查。目标、引文、创建到恢复的实际路径、上线次序和历史兼容均须闭环。
- 只向宿主开放 review_family 和 confirm_family。未通过的答复保留用量和审计记录，同一版本只重验失败阶段。有效结果进入 HUMAN。本人确认绑定父任务、终审凭证及请求号，受同一写事务保护。全组结案由 family.state 和 seal 表示，保留原 G1 APPROVED 作为继承依据。重开后旧凭证不能重新生效。
- 按需建立 family_attempt、family_review、family_approval 索引。旧任务无此登记时不推断批准。恢复后重新检查当前权限、版本、所有交接和原回执。两种入口使用独立测试副本验证宿主流程，用户命令与看板通知需另验。

### Linux 候选版独立项目的父单命令

使用 --features pi-runtime 构建，在已绑定的独立项目、paired-v1 路由下，以 gex-rs --project 项目目录 family 本地卡号 进入。沿用本地项目锁和本人身份。没有对应的模型工具。仅当前本地卡可操作，Multica 仍经看板既有授权路径。

1. G1 待本人确认时用 offer 从标准输入读子单数组。每项含 id、result、owner、success、independent、track、requires 和 rules，分别给出所有依赖编号和所用父规则编号。goal、scope、direction、evidence、acceptance 以实际引文声明继承。用 split 候选摘要 方案摘要 请求号 再读同一数组。两份摘要和实际签认版本须相符。重试使用同一请求号，换稿、换范围或改号不能重复拆分。
2. list 查看范围和依赖，run 子单编号 推进到下一停点，show 子单编号 显示资料目录及 view。reply 子单编号 view 请求号 回复原文 只处理本次决定。已展示的工作稿及归档在回复前重验，换版必须重新查看。
3. 两端 G2 通过后用 mechanism 上游编号 下游编号 联审。两端 G4 完成后用 handoff 上游编号 下游编号 复验，标准输入为含 from、to 两段交付原文的 JSON 对象。保留返回的 receipt。
4. review 从标准输入读取交接 receipt 数组，无交接时传空数组。逐一核查所有子单的实际文件和归档，待本人确认时返回 HUMAN。用 confirm 整体验收凭证 请求号 明确签认。有效结案保留父 G1，并将本地卡标为已处理，可继续接单。状态中的 family.seal 用于回查整组签认。

### 同版联验重试与问题回查

- Linux 候选版独立入口用 `family 本地卡号 issues` 查看问题。宿主读取当前本人已授权的拆分、交接双方、适用版本和验收回执，返回失败项的原计划步骤、预期、实测描述及受影响方向。依赖只表示潜在影响，不自动重开子单。查询不调用客户端。未登记失败、历史库无索引、过期记录均不可作为放行依据。看板宿主复用 family_issues，模型无此工具。
- 两端设计签认相同，G2 联审的 R1 完整验收计划与用量在 R2 开始前一次落账。按完整机制输入（含部署、父级批准、双方版本、交接字段和方向）精确寻址。缺证重验沿用原计划，仅启动新的 R2，不向新会话发送先前评语。R1 不合格时只记失败成本。新输入须重新规划。G4 延用通过的交接方案。
- 新建索引 joint_plan 保存冻结计划引用，joint_issue 按拆分、阶段和交接方向保存最近问题的引用。失败和清除随验收事务提交，原审计与费用保留。旧版已通过的 joint_review 兼容原回执。旧库没有绑定过的旧失败不凭内容推定可复用。校验器和签认入口独立复核所有原始材料。
- handoff、mechanism 保留失败退出码，整体核验返回 stopped 时不签认。issues 的 checks 是待复核项，journey 与 result 是验收模型的说明。单条说明最多展示 1800 字符。只根据当前签认、依赖与可复验的交付证据决定返修和恢复。分批上线仍需确认兼容、限制和回退条件。

### 父级规则变更前的影响预览

- Linux 候选版独立入口 `family 本地卡号 impact 父规则编号` 返回 PREVIEW。本人在当前拆分下只读查看，不创建修订或签认。每次按有效的 G1 稿、批准版本、父规则适用清单、子单实际继承和有向交接依赖重新计算。binding 包含当前版本和签认，不能作为更正、交付或放行凭证。
- conservative 列入所有旧子单。affected 以直接继承者为起点，沿上下游交接方向传递。直接引用回查 G1，下游复核 G2，仍处于 G1 时从 G1 起。handoffs 包含受影响端点的两次联验，outside 给出未传播的原因。已交付子单保留原包，另行核对修订范围。子单边界缺证时扩大复核，授权或父级签认失效时拒绝展示。
- linked_items 只从可证明直接继承同一稿的链中提取关联规则、场景和页面线索，不据此自动放过其他内容。本地补做过 G1 的同名规则需整单核对。chain 列出每关当前的版本、签认和联验引用。当前预览只计算本组父规则的影响，不推断外部项目关系。

### 父级单条决定重审和历史联验

- Linux 配对候选版的独立入口由本人操作。先用 `family 卡号 impact 规则编号` 核对范围，再用 `family 卡号 revise 规则编号 binding 请求号 更正说明` 重开总体 G1。宿主在同一写事务内重算影响范围、校验预览和请求号、撤销受影响工作租约并记录旧依据。相同请求可在原重审版本下重放，过时或冲突的请求拒绝执行。
- 重审期间暂停本组签认和派工，原包保留。用 `run` 完成新 G1 工作稿和独立验收，再用 `family 卡号 offer` 查看新规则与子单范围，按原有 `split` 操作分别确认稿件和拆分。普通通过不能代签。仅允许变更目标规则，其他决定、适用对象、顺序与业务边界发生变化时拒绝按旧影响范围签认。父级重审说明由父级查阅，子单仅继承已确认的适用决定。
- 直接受影响的子单重新生成，依据新范围核对是否覆盖 G1。下游子单从 G2 复核，未完成 G1 或同包签认时从 G1 起。未受影响的任务、签认和交付包沿用原版本。修订凭证绑定旧范围、未受影响原因和签认引用。两端未变的成功交接按原依据回查，涉及变更的交接必须重新通过 G2 与 G4。旧凭证只能证明原任务、原版本、关卡和代次，不能放行新交接。
- 回归使用 `scripts/check-paired family`，在隔离目录运行真实客户端进程与合成响应。运行中修订的数据库须配套本版程序，回退应使用修订前的库和交付目录。

### 父级重审对跨需求复用的影响

- `family 卡号 impact 规则编号` 的 published_versions 列出确认后退出复用的旧版本。按本人已选择的发布代次及 memory_carry 查到实际签认，沿有效 projection 追溯下游及后续转发。投影只证明版本曾提供给任务，不证明模型阅读或采纳。旧任务缺少排除证据时，projected_versions 明示保守复核的原因，other_tasks 列出本组外的关联任务。版本、引用、关卡和任务变化都要重算预览。
- `family 卡号 revise` 确认后在同一事务停用旧签认，撤销相关派工，记录影响事件和各接收者的 outbox，保留原归档与发布历史。新父 G1 不再取得刚停用的版本。确认前后的重复请求按原回执处理。需要另一个父级签认或尚有独立修订未决时，整次操作拒绝，不自动跨组改签。
- 覆盖脚本为 scripts/check-paired family 和 gex-storage 的 projected_versions_propagate_and_rollback_as_one_unit。outbox 排队与外部通知送达分别记录。

### 跨父需求的发布决定重审

在独立入口，当前已拆分的需求收到另一组已结案需求的发布决定时，使用
`family 来源卡 upstream 规则编号 当前卡` 查阅影响。仅在当前卡属于返回的
`related_groups` 时开放旧来源卡的这项预览。普通命令继续核对当前卡。
父 G1 已收到对应版本时，子单全组复核。仅子单收到时，按其最早接触关卡和交接路径复核，保留无关范围。
投影记录表示已提供材料，不能据此宣称模型已采纳。

本人逐组核对后，用 `family 来源卡 revise 规则编号 binding 请求号 理由 --upstream 当前卡`
发起重审，标准输入为已确认卡号到摘要的 JSON 对象，逐项匹配预览的 `confirmations`。
来源卡本身是当前卡时使用普通 `impact` 预览。有其他关联组时也须提交逐组确认。
宿主在同一事务中复查归属、签认范围和代次，核对所有确认，撤回失效发布，保留旧交付及历史。
同一请求仅可重放原始内容。重审期间独立卡按建单顺序办理，后续组等待前组结案。
各组分别完成新的 G1 独立验收，展示后由本人再次签认方案和拆分。重审请求不代替签认。

跨组复核的预览和回执用 `review_order` 列出来源组之后的顺序。同一任务再次收到另一份关联决定时，即使最早接触的关卡不变，确认范围也要包含这份版本。等待组显示 `WAIT_RELATED`，动作是 `WAIT_FOR_FAMILY_APPROVAL`。等待期间，按任务 ID 领取、运行时重试和普通回复都无法提前启动。每组最终签认与放行紧随其后的一个版本在同一事务内完成，失败时同时回退。无后继的旧记录沿用原流程。

`tests/paired_queue.py` 在临时库中暂存并恢复看板链接，构造原本串行接单难以覆盖的三组重叠场景。签认、发布、投影和重审均走 CLI。另由 `tests/paired_related.py` 验证正常接单与结案，存储测试 `held_reviews_survive_restore_and_reject_early_claims` 单独覆盖备份恢复、租约和逐组放行。

### G1 按关键词直接读取短代码

独立快照 MCP 的 `read_source` 支持单项 `{"items":[{"code":"booking"}],"purpose":"核对预约入口"}`。宿主按当前角色和阶段的完整授权代码快照检索，只有唯一匹配、正文不超过 1024 字节且最多 80 行时才按实际 ID 打开原文。无命中、多候选或超过任一上限时返回 NOT_AVAILABLE，仍可走 search_code 分页后按范围读取。已有 ID 和行号读法不变。不能混入其他项、指定技能、跨库取文或依据已读过滤制造唯一命中。与按行打开共用预算、去重、原文回执、独立验收及后续复查机制。搜索摘录仍不能替代原文。

自动检查使用 gex-knowledge 的 short_code 测试和 tests/paired_worker.py short。后者在临时项目建单后改写工作区文件，核对 W、R1 与 R2 取得同一原文但分别持有本阶段的证据引用。

### 关联组的独立交付校验

来源组签认只能解除下一个关联组的等待。关联组按自己重新签认的范围完成 G2 机制联验、G4 交付联验和父目标核对。即使两组子单标识和交接内容相同，来源组的交接回执不能用来提交关联组的父目标复核，来源组的终审回执也不能签认关联组。关联组确认重放返回原签认，两组新交付与先前归档均保持原字节。用 scripts/check-paired family 的跨组场景复查。

### R2 规则引文与独立事实

新版独立验收的 observations.evidence.quote 只取方括号编号、一个空格与对应规则的 behavior 全文。acceptance.md 对应 test 全文。相邻段落、列表标记、表格分隔符不能进入这段引文。G2 到 G4 的设计推演和反例写在 actual。additional_checks 继续逐项核验另需查证的事实和 qualifications，verified 使用原始证据 ID 与原文。不得用需求证明拟议机制已实现。G1 的现状和可行性仍分别要求独立来源。

新说明参与 review_version。更新前一版的任务继续使用自己的合同、附加核查与签认要求。未知版本照常拒绝。未放宽证据比对，未更改退回依据格式。回归见 gex-engine 的 exact_rule_quote_is_pinned_and_does_not_change_the_old_plan。
G2 还要区分已写明的设计与评审人推测，缺少必要步骤时按可验证的依据退回。能证明业务结果的等价路径可以通过。新版本将原 review_version 的十六进制文本与 review-quote、review-basis、review-design 三份 txt 原文按顺序以单个换行符连接，再取 SHA-256。历史校验独立计算整个冻结对象。

### G1 代码检索的多词候选

快照 MCP 的 literal-v3 继承 literal-v2 的检索范围、分页与去重约定。search_code 的每个查询先按完整字面匹配。仅在当前可见仓库没有完整命中、空白分隔出 2 至 5 个不重复且各不少于 2 个字符的词时，允许按同一文件包含全部词返回候选。按原字面分值之和降序、稳定 ID 升序排序。已读、分页和预算耗尽均不触发扩大查找。

例如查询“booking 冲突”，函数名和报错分别在同一文件的不同行，返回带 match=all_terms 的摘录。每个摘录仍需单独核实原文，不能证明代码实际防住了冲突。两个文件各含一词时无结果。Wiki、按关键词直读短代码和历史 SEARCH 保持原字面匹配。

在同一会话中，search_code 已实际返回的短代码可用单项 `{"id":"C1"}` 读取。宿主将该 ID 解析为冻结文件的完整行段，复用 1024 字节、80 行上限和已读区间去重。仅搜索过的词、未送达的候选、其他会话与 Wiki 均不授予这种简写。目录 ID 保持原语义。长代码依然显式提交起止行。

### Pi 自主验收的系统职责

开启 submit_gate 的快照会话通过 Pi 的 --system-prompt 指定独立产品验收职责。R1 依据原始需求、确认决定和独立查阅资料制定计划。R2 按冻结计划验收候选。模型不得将需求原文当作直接答疑指令。采用的原文回执随候选提交，单独的文字答复或无对应暂存的终态收据均不能通过。无工具、仅查阅且无暂存的对照配置保持原行为。

system_prompt_sha256 是宿主传给 Pi 的系统指令摘要。Pi 可追加自己的运行目录等信息，因此该字段不能证明服务商收到的完整输入。离线对照另行检查端点实收的角色、参数和盲审材料。

R1 的 submit_gate 在 payload 描述中指明成功计划用 verdict、plan 及可选 risk。G1 v2 首次提交缺判定或成功结果附加未约定字段时，原错误码与字段位置保留，附一次修正说明，列明计划与澄清两种合法结果。宿主不代填判定或清洗候选，第二次失败保持阻断。

v2 快照提交首次因 OBSERVATIONS 或 OPEN_BLOCKER 被拒时，R2 收到原错误、计划条数 expected、收到的数组条数 received（非数组按零计）、缺失总数 missing_count 和按冻结计划顺序最多六个 missing_ids。仅回显 R2 已可见的计划编号，不复述模型的未知编号、观察或候选内容。必须重新提交完整结果。原验收标准、一次修正上限、成功收据和终态校验保持不变。R1 的分流字段为 risk.track。

### 常规查阅的原文行段复用

OPEN 和 SEARCH 附带的原文请求只在同一次执行内复用已交付的代码或 Wiki 原文。资源 ID、类型、文件摘要一致且单份原文完整覆盖请求行段时，沿用已有正文、行号与回执。相同范围的搜索摘录不能替代原文。部分重叠或横跨多份原文时保留整段以便连续引证。获准复用的前关材料仍逐条核对权限和原文绑定。无新增内容沿用原有空转预算。

### Multica 独立事项分单

配对运行时的标准 G1 首次待审，只有两端一致、可逐字展示的独立事项，才在当前通知提供「确认分单」及本版校验码。限默认项目无附件的单条原文，按卡号额外绑定项目时仍走原卡，避免派生卡落入其他项目。只接收本人直接回复当条未变更的通知。普通「通过」沿用原卡。确认后仅所列原文分别进入新卡，其他文字不复制。

以本人身份在绑定的私有项目逐张建立未指派的 backlog 卡，按来源、版本与序号保留独占尝试记录和卡号。回执丢失时只按完整的暂存标识找回唯一卡，回读逐项核验。全组符合后逐张复核、转为 todo 并按配置指派，最后再读全组才终止原单。远端操作跨多次请求，可能部分成功。中断后保留原通知和私有 inbox，恢复轮询时复用已核验卡号。MULTICA_SPLIT_PENDING 表示已开始分单，不能再对原单普通放行。UNCERTAIN、CHANGED 或 CONFLICT 须核对原通知、原文、归属与暂存记录，禁止清除尝试记录后盲目重建。运行 scripts/check-paired shadow 复验。

分单后的交付回归由 tests/paired_split_delivery.py 覆盖。普通轮询和原生接单都使用同一模拟看板的原卡与两张新卡。每张新卡从 G1 开始，各自确认四关。跨卡回复、引用原卡通知及另一单原文不得进入签认或模型输入。最终交付附件回读时注入等长字节损坏，须拒绝本次核验。再次轮询只补回执，同卡同版保留一份通知，模型调用数不增加。校验每份远端附件与对应本地 ZIP 字节一致，解压检查后确认三卡结清且队列空闲。

Linux 原生接单的本地套接字仍位于本人私有 inbox。路径达到 108 字节时，监听与连接在完成常规目录、文件与卡号校验后，通过打开的目录描述符定位同一文件。保留原路径的锁、票据与清理。无法通过 /proc/self/fd 定位时停止，禁止改用共享临时目录。回归 native_long_socket 和长 HOME 的原生看板分单双交付。

### 快速通道中断恢复

隔离试跑可在 F2 独立计划通过后、工作稿冻结后分别保存断点。宿主单独保管预期摘要和原确认记录，断点包含原始答复及调用回执，只供宿主重验。新进程从当前任务重新投影 F1，按相同策略重放已核对的范围确认，再按 R1、W 的原顺序校验调用绑定、原文、独立身份和状态转换。只向下一阶段发送原有角色视图。已完成的调用不重发。源版本、确认、回执或答复不符即停止。停在升档、范围待定或终态时不生成可继续的中间断点。测试入口的确认只用于模拟，正式任务和签认不变。进程在响应落盘前中断时，本机制无法证明该次调用已完成。

隔离宿主调用 step_once 时，每个任务须持续使用同一个私有目录。按任务、已验证来源和当前步骤版本独占登记后才允许调用。已完成的同一步重投会核对原响应、回执与结束版本，只重放已验证结果。仅有调用意图时返回 FAST_STEP_UNCERTAIN，表示执行中或完成情况未知。保留记录，核实原调用后再处理，不能因超时删除重发。损坏或错配记录拒绝继续。记录只供宿主读取，不向模型披露。一次确认与两次确认的隔离试跑均覆盖并发、中断和结果丢失后的重取。未持久化的单次实验 run 不具备跨进程去重能力。

### 快速流程交接包

隔离宿主从当前任务重建 F1 并逐步复验全部事件和最终版本。仅通过独立验收及模拟交付确认的快速流程能导出 fast-shadow-v1。包内 change.md 保留范围、改动前后、设计与增量 PRD、直接验证、相邻回归、回退和清单。checks.md 保留 F1 规则和判据，按计划编号匹配 F2 的来源、步骤、预期和观察。manifest.json 绑定 F1 来源版本、最终版本、确认次数、证据编号和正文摘要。模型内容仅在文字区展示，禁止将完整调用记录、原始项目资料或确认口令打包。

每个版本使用独立私有目录。重投时对照当前宿主状态重新生成预期内容并逐字节回读，原包不符则停止，不覆盖。待确认、升档和来源失效均不得新建交付包。此格式只用于快速流程隔离试跑，不满足正式四关归档条件。运行 scripts/check-paired shadow 核对两入口、确认策略、观察乱序、损坏拒绝与重复导出。

### 快速流程升档复核

在同一部署的隔离副本中，快速流程出现明确升档事件时，宿主先按任务、角色、当前来源和确认策略重放历史。需要本人重定范围的事项继续等待。合格稿、未完成步骤和未核准范围均不能直接触发升档复核。演练只在内存副本中冻结快稿与原因，新版本从标准 G1 重开，原确认和快稿不能放行。保留逐关确认，后续判断为低风险也不能自动降回。

W、R1、R2 各自重新查阅本角色原 G1 核实过的 Wiki 和代码位置。沿用当前授权过滤和 2048 字节复用预算，延迟阅读不预载。拒绝跨角色原文、搜索片段、旧计划和快稿。重查只读冻结资料，缺失时停止。工作端可见升档原因类别。独立计划仍从原始需求出发。演练报告另列原因与按角色实际重开原文次数，不作为业务确认。只演练本次 G1，原任务、通知和生产路由不变。tests/paired_fallback.py 使用合成代码分别验证独立入口、模拟看板及资料缺失。

### 合并审阅的快速分流比较

一次或两次审阅的 paired-v1 独立任务在 G1 完成、G2 首次领取前，可以用原 G1 的三份调用回执试跑快速路线。校验 G2 父版本、代次、未签状态和任务领取记录。G2 一旦领取，连已创建的快速试跑也必须在下一次模型调用前失效。沿用原有标准分组，试跑不新增本人停点。出现权限否决时仅在隔离副本重新进行逐关审阅。参见 tests/paired_fallback.py。

### 快速试跑的范围待确认

R1 提交 scope_changed 停止原因，W 提交带 scope_changed 和 reason 的草稿，或 R2 按已冻结计划逐项检查后提出范围变化时，宿主只向当前负责人投影提出方、原因、版本和待确认状态。历史 W 未给原因时明确提示需补充边界。范围意见不能充当授权，不接受普通交付确认、交接包导出或直接重开标准关。进程恢复时逐步重验同一私有日志，无需重新请求模型。见 tests/paired_fallback.py 的 exercise_scope。

### 范围答复进入标准流程

宿主在一个写事务内核对当前修订、未签 G1、三份调用凭据和快速事件链，撤销旧任务，发布一次 NEEDS_INPUT。单次确认由未签 G1 进入，两次确认由已有真实范围回执的 FAST_RUN 进入。只允许负责人向当前通知补充范围，普通通过、改选和更正不能替代答复。收到答复后从 G1 重新起草并独立制订计划，逐关确认。旧稿和范围变化提议留在账本，独立验收只接收原始资料及本人答复。测试入口为 tests/paired_scope.py，覆盖独立项目和模拟 Multica。生产调度保持关闭，待包 1R-b、1B 和相关规则验收通过再启用。

范围变更历史按内容摘要冻结，停点代次包含其归档地址。本人补充后仍需校验历史代次。缺档时查询、答复和重开后的读取均报 CHANGED，恢复同一原件后才能继续。

### 快速交付的两种确认策略

隔离调度器通过 Shadow::stage_owner 按既定策略发布通知。仅需交付确认时直接进入 F2。两次确认时先在未签 G1 上发布范围通知，本人回复「确认范围」后才进入 F2。两种策略均由 R1 独立制订计划，W 起草，R2 依计划逐项验收。宿主用三份运行凭据和原始响应在本地重建结果，再发布交付通知。本人回复「确认交付」后生成快速交接包。每次回复均绑定任务、代次、修订、消息与操作者。快速签认独立存档，不产生标准关卡签名。

重开时校验调用凭据、事件、请求及交付摘要。看板原文变化时停止确认。tests/paired_owner.py 使用隔离数据库、合成身份和模拟服务复跑两个入口。正式项目沿用原策略，启用条件见分流计划。

### 快速路径否决后的标准复审

可信调度器提交升档时，在一个事务里复核当前任务修订、快速历史和运行凭据，写入独立归档并重新启动标准 G1。先前的范围确认不签署新的标准任务。复审按角色重新打开冻结证据，每个角色仅可复用自己的原文定位，工作端单独接收升档原因。缺失升档记录时停止。隔离验证入口为 tests/paired_fallback.py 中的 durable 用例。正式分流启用条件保持不变。

### Linux fast dispatch candidate
Build with fast-trial and set project.fast_review to final or both before intake.
Local and Multica freeze this preference on the task. Explicit all-gate review,
amendments and linked work retain standard routing. F2 receipts settle with
delivery review, a scope stop or escalation. Usage counts them separately as F2.
An interrupted client without a committed receipt remains unpriced.

### Linux 候选分支的旧单复审

本分支的运行端固定为 Codex CLI 和 Pi。pi-runtime 仅作构建参数兼容。旧端的命令、探测与协议调用已退出，历史标识只用于核对旧账。部署前另核验供应商、图像、四关及历史数据。正式系统仍使用原安装。

在隔离目录准备权限为 0600 的完整 SQLite 独立备份、原始 SHA-256、项目作用域和新的 GEX_AGENT_ROUTES 配置。
执行 `gex-rs migrate-review backup.sqlite --sha256 "$SOURCE_SHA" --scope "$SCOPE" --output migrated.sqlite`。
只接收默认历史运行配置。保留原备份和配套旧程序，输出文件须不存在。已归档版本保留原签认，支持待计划、待验收、待确认的 v2 活动单。
遇到未完成修订、缺凭证或不支持的状态会整批中止。新代次保留工作稿，由 Pi 重做验收计划。复制本身不调用模型或发送通知。

单独保管返回的 manifest 和 output 两个摘要。先核对输出文件哈希，再执行 `gex-rs inspect migrated.sqlite --manifest "$PIN"`。
仅在隔离部署中按原作用域配置环境变量 GEX_REVIEW_MANIFESTS，值为作用域到 manifest 摘要的 JSON 对象。
进程重新打开时同时核对配置、历史代次、原签章及复审映射。禁止从待验证库自身读取信任摘要。回退时使用原版本与对应原始备份。

兼容核对先检查历史文件哈希，再在临时目录适配模拟协议。39 个原始用例、54 个离线用例、5 个运行时合同及 41 个入口和引擎用例逐组计数，另加两个 Pi 专项。自动分流还需要项目显式选择确认策略。

G3 对照保留旧用例要求的三次无效点击证据和仲裁。仅调试构建的 preflight-control 用于第 13 节无自查对照，只有 test_dead_control_returns_to_worker 选择该文件。正式构建始终执行工作端自查，R2 复验保持独立。另用 paired_dead.py 给普通构建同一失效按钮，要求一次自修后阻断，R1、R2 均不消耗请求。对照结束后恢复默认构建。

### 旧验收任务重开与候选包核查

仅当当前待验收的 G3 原型因 PREVIEW_UNAVAILABLE 暂停时，迁移可清除此预览暂停并回到新 R1。新 R2 仍需重新取证。身份不符与证据失效不得按预览故障恢复。用 GEX_LEGACY_FIXTURE 指向离线 v0.0.9 程序、GEX_TEST_BINARY 指向候选程序，运行 bash scripts/check-paired migration，在临时目录生成归档、G2 待签认、G3 中断三类合成单。旧程序仅生成测试数据。

本地 Linux 候选包启用 fast-trial 编译特性。解包后用同一二进制执行 auto-package 的双入口回归。项目未显式选择快速通道时沿用标准流程。

### Pi 的输出长度与验收格式重交

宿主生成的 Pi 模型配置省略 `maxTokens`。配对通道在 Pi 发往本地 Responses 端点的每次请求中去除顶层 `max_output_tokens`、`max_tokens` 和 `max_completion_tokens`，包括客户端自动附带的默认值。工具参数、正文和上游返回流保持原意。实际容量由模型和服务商决定。请求授权、超时、费用核对和响应完整性检查继续生效。

v2 独立验收的非工具通道只对以下格式问题允许原角色重交一次。R1 或 R2（盲复述除外）完整终态消息无法解析为合法 JSON、R1 提交非空计划却漏填结论，或 G1 复验提交通过但分析引文未通过逐字校验时，宿主只指出格式问题。重交沿用原材料与角色可见范围，禁止追加调查。宿主不补写结论。两次调用都计量，重复错误阻断，核对见 tests/paired_format.py。

验收回复遗漏工作稿明确列出的 qualifications 时，沿用同一次纠错机会，由原 R2 独立重交。每条仍校验原句、类型、影响和验证方式，不能自动填充或直接放行。

- G3 独立计划可附 case 标识，仍按 covers 校验已批准的规则。多项风险按最高审阅级别处理，空数组和无效意见按逐关审阅处理。Pi 通过意见缺少追加核查的步骤、预期或实测时，由原验收端在现有的一次纠错机会内独立重交。宿主不代填观察。
