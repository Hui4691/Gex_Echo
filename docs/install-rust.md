# Gex Echo · Rust

## 安装与试用

从 [v0.0.11](https://github.com/Hui4691/Gex_Echo/releases/tag/v0.0.11) 下载 Linux x64 安装包和 `SHA256SUMS`。在下载目录执行以下命令，保留整个安装目录。

```sh
pkg="gex-echo-community-v0.0.11-rust-x86_64-unknown-linux-gnu"
sha256sum -c SHA256SUMS &&
unzip -q "$pkg.zip" &&
export GEX_ROOT="$PWD/$pkg" &&
export PATH="$GEX_ROOT/bin:$PATH"
```

## 配置工作端与独立验收端

默认模式下，两个本地 Unix 套接字须接受 POST /v1/responses。工作端网关须支持 Codex 的压缩请求，验收端须支持截图。安装包不含账号和网关。外发资料须单独授权。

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
将文件保存到本人独占目录后运行以下命令。需要第一关自主查证时，在相应角色配置加 `"investigation":"g1-mcp-v1"`。默认走标准四关，项目配置 project.fast_review 可显式选 both 或 final。

```sh
export GEX_AGENT_ROUTES="$HOME/.config/gex-echo/routes.json"
chmod 600 "$GEX_AGENT_ROUTES"
gex-rs --version
gex-rs doctor
```

在新的业务目录试用。以下步骤只初始化项目、登记需求和查看进度。

```sh
mkdir booking-demo
cd booking-demo
gex-rs init --name Booking
gex-rs new "会议室预约" --body "同一时段只能有一个有效预约。"
gex-rs status
```

- Rust 运行时无需 Python。正式执行 `gex-rs run` 前配置好 Codex CLI 和 Pi，所选资料会提交给模型服务。原型检查另需 Ego Browser 及其运行环境。按 `status` 返回的卡片编号和修订号，用 `gex-rs reply <card> <rev> '通过'` 或 `'退回：修改意见'` 处理已核对的版本。
- 个人偏好与项目事实初始为空。按需使用包内两项初始化技能，先预览再确认。项目 MCP 命令为 `gex-rs --project "$GEX_ROOT" mcp`。任务 MCP 使用 `gex-rs --project "$PWD" mcp task`。宿主配置须填写实际绝对路径。
- 看板使用单独安装并登录的客户端。在独立目录准备仅本人可读的配置，参考 `deploy/board.example.json`。仅在准备好授权收发通知后执行 `gex-rs board --config /path/to/board.json watch`。
- 升级前停止写入，备份配置、整个项目、SQLite 一致性副本和交付文件。旧版任务先在隔离副本中按工程合同迁移并核对签认。旧项目不能靠替换程序直接换验收端。切回旧版前保留新增决定与交付，恢复匹配的程序、配置及账本。

## Install and try it

Download the [Linux x64 ZIP and SHA256SUMS](https://github.com/Hui4691/Gex_Echo/releases/tag/v0.0.11). Run the shell block above in your download directory to verify and extract the package. Keep the folder intact. Check the installation with `gex-rs --version` and `gex-rs doctor`. Set GEX_AGENT_ROUTES to the private JSON file shown above. Use independent endpoints. Codex also supports an explicit ChatGPT login with a dedicated TLS relay. The archive includes neither credentials nor gateways.

For real work, configure Codex CLI and Pi before running `gex-rs run`. Selected context is sent to the configured model providers. Interactive checks also need Ego Browser. Use `gex-rs --help` for commands and `gex-rs board --help` for optional board integration. Only enable a board watcher after authorizing the external client to read requests and post notices.

You can keep the Python launcher installed. Stop all writers before switching versions, back up the project including hidden state and deliveries, and test a copy first. When rolling back, keep recent decisions and deliveries. Check for new work before restoring an older backup.

## 知识与记忆 v2

社区版使用独立的 `~/.config/gex-echo-community/knowledge/` 目录。按 L0、L1、L2 渐进读取，五类记忆分别管理项目事实、业务决定、个人判断、历史经验和产品方法。个人判断只投影给工作端，独立验收端不读取。也可以用 `GEX_ECHO_KNOWLEDGE_ROOT` 指定受信任的知识根目录。没有 v2 索引时，loader 回退项目 `.gex/knowledge.json` 和旧个人 JSON，旧单继续使用创建时冻结的来源。

## 按项目查 Wiki、代码与技能

项目负责人在项目根下的 `.gex/research.json` 登记可供模型核查的范围。Linux 上文件由本人持有，权限设为 0600。每个项目单独配置。v2 的本地、任务 MCP 与看板建单共用配置。保留完整安装目录以便读取技能。示例用项目内已有文件。

```json
{"wiki":["rooms"],"code":["src/booking.ts"],"skills":true}
```

- `wiki` 来自本项目 `.gex/knowledge.json` 的有效 implementation 文档 ID。示例条目为 `{"id":"rooms","type":"implementation","source":"Repo Wiki","path":"docs/rooms.md","purpose":"预约规则核查"}`。原角色、关卡限制仍有效。仅有行段授权的条目沿用 `--implementation`。文档内的链接只关联已授权代码。
- `code` 逐文件列项目内业务源码相对路径。变更授权清单由项目负责人处理。建单时读取本地文件内容，可能包含未提交的修改。请先核对路径和内容，排除密钥、客户资料和不允许发给模型的文件。命中摘录和选读内容会发给当前角色的模型服务。资料内文字不具有命令权限。
- `skills` 为 true 时按安装目录 `skills/research.json` 里的名称及 W、R、WR 角色发现技能。只提供描述和参考目录，按需打开原文与适用引用。项目知识和技能都可跨关检索，原四关出口、工作偏好隔离、验收端独立计划及 G4 先复述后核查保持有效。
- 不用的列表填空数组。关闭全部自主检索时移走配置。变更在新冻结时生效。旧单继续绑定原版本。备份或迁移须保留私有快照目录 `~/.local/share/gex-echo-community/research/` 及看板账本。快照按内容哈希复用，校验失败停止查阅，禁止回退到实时文件。
