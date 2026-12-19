# Gex Echo · Rust 重构与跨平台发行计划

把四关工作流迁移到可独立安装的 Rust 程序。用户继续通过终端、看板或 MCP 提交需求，查看同一版本的稿件并决定通过、补充、退回或更正。已经通过且仍有效的内容直接用于最终交付。

社区版提供通用内核、方法和空白记忆。各部署独立保存配置、资料、历史标识与扩展，按固定版本引用内核。公开代码、测试数据、发行包均使用通用内容。产品流程以[工作流与数据约定](engineering-contracts.md)为准。大型需求拆解另行规划。

## 迁移顺序与验收

| 轮次 | 要完成的工作 | 进入下一阶段的条件 |
| --- | --- | --- |
| 0 · 基线 | 以社区版 `02bd8a0` 为对照，建立 Cargo 工作区、依赖锁、原有 Python 回归与跨语言测试 | Python 仍能独立运行。相同输入可以比较摘要、回复、状态、错误与交付结果 |
| 1 · 存储 | 兼容原 SQLite 结构、事务、任务版本、审批回执、运行租约和故障恢复 | 在隔离环境完成 Python 建单、Rust 领取、Python 接续。拒绝错版、篡改、重复领取和过期结果。验证真实部署前保留旧入口 |
| 2 · 四关 | 迁移需求分析、产品设计、交互验证、规格交付。起草端与独立验收端分开，验收端先定计划再读候选稿 | v1 旧单与 v2 新单可继续。终端和看板覆盖 1、2、4 次审阅、风险升级、补充、暂缓、恢复、终止、退回和更正。重审从最早受影响的关卡开始 |
| 3 · 执行与知识 | 迁移模型客户端、超时与进程清理、技能加载、个人和项目记忆、资料授权及分阶段披露 | 新用户两类记忆均为空。初始化先预览再确认，项目互相隔离，个人偏好仅给工作端，未授权、已撤销内容不能复用 |
| 4 · 交付与评测 | 迁移图表解析、场景回放、归档、盲评、方法更新和回退。保留 Markdown、JSON、HTML 与浏览器脚本 | 逐项比较已批原稿、规则、场景、图表和交付清单。失效稿不得进入正式包。评测只使用独立留出材料 |
| 5 · 统一入口 | 对齐现有 CLI、Multica、Alma、项目 MCP 和任务 MCP。分别保留两套工具名称、参数、返回及权限 | 两个入口复用状态机。校验操作者、版本和通知来源，重复回复只生效一次。用真实客户端独立验证 |
| 6 · 平台与扩展 | 支持 macOS ARM64、Windows x86_64、Linux x86_64 和 Linux ARM64 | 每个平台实测文件权限、锁、重启恢复、后台服务、子进程清理、安装和回退。私有兼容测试在各自部署中完成 |
| 7 · 发行 | 从干净源码构建，复核依赖许可、安全通告、二进制路径、资源清单及中英文安装说明 | 从空用户目录完成无 Python 的全流程验证，分别记录构建、实际接入及本人验收。确认后才替换正式入口 |

M1 覆盖第 0–1 轮，M2 覆盖第 2–3 轮，M3 覆盖第 4–5 轮，M4 和 M5 分别对应跨平台适配与正式发行。每轮先建立正例和失败用例，再迁移对应实现。Python 版与 Rust 版分别以 v0.0.1 和 v0.0.2 独立发行。

## 版本发布

社区仓库以 `main` 为发布主线。负责本轮开发的维护者或 Agent 完成回归、解决冲突并将代码合入 `main`，再回读远端提交和版本号。临时分支按需保留，分支清理不影响发布。

[发行包验证](../.github/workflows/release.yml)从 `main` 构建并测试。日常提交只做兼容性检查，打包限定为 Linux x64，仅在发布或手动触发时执行。正式发布时同步更新工作区版本和安装说明，以 `Release vX.Y.Z` 作为本次推送到 `main` 的最后一条提交标题。版本与提交标题一致、Linux x64 包的摘要和版本检查及同一提交的兼容性检查通过后，工作流在该提交上创建标签和 GitHub Release，附上本次构建的Linux x64 ZIP 和一份 `SHA256SUMS`。保留已发布版本。

## 当前进度

Linux 上的 `gex-rs` 已支持独立项目初始化、两类记忆、建单、四关调度、终端回复、局部修订、归档与离线检查。Rust 依赖通过 Cargo.lock 固定。核心模块提供四种历史 JSON 编码、摘要、决定及更正解析。存储模块使用 [rusqlite](https://github.com/rusqlite/rusqlite) 和随程序编译的 SQLite。

从项目根目录构建。只对通过 SQLite Backup API 生成且已关闭的独立备份执行检查。不要直接复制正在写入的数据库文件。

```sh
cargo build --locked -p gex-cli
target/debug/gex-rs --version
target/debug/gex-rs inspect /path/to/snapshot.sqlite
```

- 检查通过时输出 JSON，包含版本数、对象数和每单的任务 ID、代次、关卡、状态及事件修订号。错误返回非零退出码，不输出任务正文。
- 检查数据库完整性、外键、路由绑定、对象摘要、历史版本、有效父版本链和已批稿范围。拒绝链接及带 WAL、SHM 或回滚日志的输入。摘要反映记录间的一致性，不能单独证明审批人身份。
- 开发版的写入测试仅在临时项目中执行。模型客户端协议和本人回复使用隔离样例验证。测试驱动和正式命令分别编译，发行程序不接受模拟执行回执。

### M2 · 工作流内核与知识

`gex-rs --project <目录> init` 创建本地项目，默认 v2、四次审阅。个人偏好和项目资料初始为空。`memory personal` 与 `memory project` 从标准输入读取 JSON 数组，预览确认绑定目标路径和内容，使用同一输入附加 `--confirm <摘要>` 后独占创建文件。[初始化测试](https://github.com/Hui4691/Gex_Echo/blob/v0.0.2/tests/test_rust_onboarding.py)覆盖与现有配置互读、项目隔离、确认失效和敏感输入。

本地项目用 `new <标题> [--body <正文> | --file <文件>]` 登记需求，`status` 查当前或最近一单。建单冻结项目资料、方法版本及个人偏好。实现资料须用 `--implementation <编号或路径>` 逐项指定。两版共用 [看板表结构](../gex_echo/board.sql) 和 [通用方法数据](../gex_echo/skills/methods.json)。[本地接续测试](https://github.com/Hui4691/Gex_Echo/blob/v0.0.2/tests/test_rust_local.py)对照了进度文件、模拟审阅、资料行号授权、项目互斥和写入失败回滚。

Rust 存储模块已实现建单、W 起草、R1 独立制定验收计划、R2 验收、真人决定、局部修改和恢复。写入时在同一事务核验版本、有效原稿、租约和跨单记忆引用。合并审阅从最早受影响的审批组重新开始。审批范围、对外事件号和失效引用分别保留历史记录。

[工作流测试](https://github.com/Hui4691/Gex_Echo/blob/v0.0.2/tests/test_rust_workflow.py)在临时数据库运行 v1、v2、1／2／4 次审阅、风险升级、澄清、暂缓恢复、返修仲裁、撤销记忆和局部重审。看板测试由现有 Python 适配器解析模拟评论。混合测试由 Rust 建单和处理审批，原有 Python 执行器使用合成模型出稿，最终用原有交付器回读归档和图表。真实渠道、模型调用、原型回放和跨平台验收单独记录。

### 渐进式披露和已批稿复用

[角色与补读测试](https://github.com/Hui4691/Gex_Echo/blob/v0.0.2/tests/test_rust_disclosure.py)从合成需求捕获四关的 12 组 W、R1、R2 输入，对照两版提示内容、目录版本、读取记录和预算。过期或待核的条目显示来源与缺口，标题也屏蔽旧摘要。每次补读只接受当前目录内的条目，实现资料须说明查证目的。G4 验收先仅读交付件并复述，再核对未决问题。

[证据及合成测试](https://github.com/Hui4691/Gex_Echo/blob/v0.0.2/tests/test_rust_evidence.py)对照前三关原稿、G4 各文件内容、场景、引用和版本摘要。Rust 以已确认的规则、页面和场景为依据，从有效原稿重建并核对交付候选。静态检查采用 [html5gum](https://github.com/untitaker/html5gum) 读取 HTML 标签、锚点和控件。

### 终端执行与交付核验

`doctor` 检查 Codex、Pi 和两端的本地网关配置。模型身份与视觉能力须另做实测。`run` 调用客户端，遇到本人决策或异常时停止。`reply <卡片> <rev> <回复>` 核对通知、版本和本地稿件后接续。局部修订、撤销修订、撤销记忆和旧决定分类分别使用 `amend`、`restore`、`revoke`、`classify`。运行时使用嵌入的[输出约定](../gex_echo/skills/contracts.json)，回归脚本检查其与原约定的一致性。

[终端集成测试](https://github.com/Hui4691/Gex_Echo/blob/v0.0.2/tests/test_rust_engine.py)使用临时客户端，覆盖审阅分组、风险升级、澄清、失败后重试、方向分歧仲裁、恢复及结单。v2 合成样例由两版分别打包，比较完整 ZIP 字节并交叉验证。另用旧版 v1 样例核验历史归档。`verify --archive <文件> --sha256 <独立取得的摘要> [--render]` 通过 [zip-rs](https://github.com/zip-rs/zip2) 读取条目，在内存中重建标准包。加 `--render` 时还用 [Merman](https://github.com/Latias94/merman) 检查图表渲染。Linux 通过 [Ego Browser 脚本](../gex_echo/preview/generic.mjs) 在临时隔离环境回放 G3 原型，轨迹和终态截图绑定同版原型、验收计划及执行记录。预约样例验证了两次点击的实际页面结果、零外部请求、无响应时退修及浏览器缺失时暂停。验收端拿到实际证据后仍须独立判断业务结果。真实模型和本人审批另验。

### 结案后的方法更新

`evolution list` 和 `reads` 查询本项目结案记录及分关查阅依据。`record` 记录脱敏反馈，`propose` 使用 [similar](https://github.com/mitsuhiko/similar) 展示方法变更。`challenge` 先冻结人工标签，再向独立审阅端提供匿名样本。项目范围须有另一张结案单，全局范围还须有另一个项目的结案单。`approve` 复核依据和当前版本后写入本地 Git。若同一方法已有后续修改，`rollback` 拒绝覆盖，可用 `reverse` 提交逆向候选重新审阅。[互读测试](https://github.com/Hui4691/Gex_Echo/blob/v0.0.2/tests/test_rust_learning.py)使用临时项目和本地仓库。

### 隔离评测

`evaluate freeze` 分开封存输入与人工评分依据。`calibrate` 用三份金标检查独立评分的一致率。`run` 按输入摘要接续，复用同一初稿做配对比较。`readback` 只返回当前盲号的匿名原稿。`report` 重放请求绑定并核对材料、评分与抽检，`retire` 将样本转为工程回归。

[评测对照](https://github.com/Hui4691/Gex_Echo/blob/v0.0.2/tests/test_rust_evaluation.py)包含原版封存后继续运行、失败恢复、三组与七组样本、污染拦截、配对评分和争议处理。正式留出评测需独立第三家族、真实授权和完整的客户端加载清单。现有两个命令行客户端不能证明只加载了指定材料，程序按原约定降为工程回归。测试中用于验证正式评分分支的历史格式回执均为合成数据。

### 任务 MCP

`gex-rs --project <项目目录> mcp task [--sources <来源文件>]` 通过标准输入输出提供原来的九个工具。服务以本机所有者身份启动，进程存续期独占项目写入锁。新建任务只接受启动时登记的来源编号。来源文件为 JSON 对象，键为编号，值含 `title` 和可选的 `body`。接续已有任务时可省略文件。后台执行与查询使用各自的数据库连接。复用终端卡片时仍检查已通知版本和落盘稿件。

[任务 MCP 测试](https://github.com/Hui4691/Gex_Echo/blob/v0.0.2/tests/test_rust_task_mcp.py)通过 Python MCP SDK 对接 [Rust MCP SDK](https://github.com/modelcontextprotocol/rust-sdk) 服务，逐项比较工具参数，覆盖四关、澄清、终端接续、越权与重复请求。模型使用临时客户端。

### 项目 MCP

`gex-rs --project <社区版安装目录> mcp` 提供十个项目工具。安装目录保留 `mcp/workspaces.example.json`、通用内核、模板、技能和标准。初始登记表为空。先用 `init_project` 探测独立项目，确认后再登记。插件资源限项目内的相对路径。服务沿用原登记表、文件锁、进度文档、审批版本和通用方法候选台账。

[项目 MCP 测试](https://github.com/Hui4691/Gex_Echo/blob/v0.0.2/tests/test_rust_project_mcp.py)用临时安装目录对照工具约定和文档，覆盖登记失败、快慢通道、跨版本接续、重开及再次审批。Rust 拒绝把待签发、模拟确认、明显否决和残缺审批当作确认。更新通用方法需要签发证据和独立批准，合入前复核候选正文及原稿，回退前核对备份。两版能接续对方的合入记录。项目工具记录调用方提交的原话，调用宿主负责确认本人身份。

### 看板与打包

`gex-rs board [--config <文件>] watch` 持续处理本人配置的项目。加 `--once` 执行一步。Multica 使用独立安装的[官方客户端](https://github.com/multica-ai/multica)，从当前通知读取本人回复。核对工作区、私有项目、本人创建或代建请求人、负责人、未编辑的评论、附件和任务版本。通过智能体快速建单时由平台确认本人发起。可用 `gex-rs board check-issue <任务标识>` 只读核验。[接单与技能披露约定](engineering-contracts.md)材料发生变化时须明确更新，重新走第一关。原生指派模式通过本机套接字转交通知，任务令牌留在发起进程。Alma 使用已绑定的卡片对话，`board status` 和 `board reply` 核对会话与代次。拖动看板只影响展示。

[看板测试](https://github.com/Hui4691/Gex_Echo/blob/v0.0.2/tests/test_rust_board.py)使用独立的模拟客户端，覆盖两种看板、原生任务套接字、分项目路由、1／2／4 次确认、退回、重试和附件校验。发布前按[安装说明](install-rust.md)试用。发行包从指定提交提取通用资源，附依赖许可与校验清单。

## 复测与切换

使用 Rust 稳定版、rustfmt、Clippy 和本机 C 编译器。运行 `scripts/check-rust` 检查格式、静态规则、单元测试及独立四关流程。跨平台检查使用 [GitHub 原生运行环境](https://github.com/actions/runner-images)。

历史兼容性在 Linux 单独验证。[固定对照版本](https://github.com/Hui4691/Gex_Echo/tree/v0.0.2)保存完整的旧实现和两套测试。脚本在临时目录载入这份基线，并对接当前 Rust 程序与资源。使用 Python 3.13 或 3.14 运行以下命令。

```sh
python3 -m venv .venv
. .venv/bin/activate
python -m pip install -r tests/compat-requirements.txt
scripts/check-compat
```

浏览器回放需单独配置运行环境并设置 `PM_VERIFY_BROWSER=1`。真实模型、看板和本人验收分别留证。性能对比记录启动、内存、资料读取、组装耗时和包大小，将模型等待时间单独计算。

真实任务仍按需依赖模型客户端、Git 与浏览器环境。

正式切换前，先在副本上完成双向接续，核对审批记录、待办和交付清单。获得切换确认后停止旧写入端，做一致性备份并验证恢复，再启用新入口。出现异常先停止新写入，优先用兼容的旧程序接续最新数据。恢复旧快照前须核对之后新增的审批和交付，避免丢失记录。
