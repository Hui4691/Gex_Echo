# Gex Echo · Rust

## 安装与试用

[v0.0.2](https://github.com/Hui4691/gex-echo-community/releases/tag/v0.0.2) 提供 Linux x86_64 的 tar.gz 和 `SHA256SUMS`。在下载目录执行下列命令。解压后的目录是完整安装，保留其中的模板、技能与许可文件。

```sh
sha256sum -c SHA256SUMS
tar -xzf gex-echo-community-v0.0.2-rust-linux-x86_64.tar.gz
export GEX_ROOT="$PWD/gex-echo-community-v0.0.2-rust-linux-x86_64"
export PATH="$GEX_ROOT/bin:$PATH"
gex-rs --version
gex-rs doctor
```

从源码构建的 ZIP 按目标平台命名。用同目录的 `SHA256SUMS` 校验，解压到独立目录，将其中的 `bin` 加入 PATH。运行 `gex-rs --version` 和 `gex-rs doctor` 检查安装。

在新的业务目录试用。以下步骤只初始化项目、登记需求和查看进度。

```sh
mkdir booking-demo && cd booking-demo
gex-rs init --name Booking
gex-rs new "会议室预约" --body "同一时段只能有一个有效预约。"
gex-rs status
```

- Rust 运行时无需 Python。正式执行 `gex-rs run` 前配置好 Codex CLI 和 Claude Code，所选资料会提交给模型服务。原型检查另需 Ego Browser 及其运行环境。按 `status` 返回的卡片编号和修订号，用 `gex-rs reply <card> <rev> '通过'` 或 `'退回：修改意见'` 处理已核对的版本。
- 个人偏好与项目事实初始为空。按需使用包内两项初始化技能，先预览再确认。项目 MCP 命令为 `gex-rs --project "$GEX_ROOT" mcp`。任务 MCP 使用 `gex-rs --project "$PWD" mcp task`。宿主配置须填写实际绝对路径。
- 看板使用单独安装并登录的客户端。在独立目录准备仅本人可读的配置，参考 `deploy/board.example.json`。仅在准备好授权收发通知后执行 `gex-rs board --config /path/to/board.json watch`。
- Python 命令 `gex` 与 Rust 命令 `gex-rs` 可并存。切换已有项目时先停写并备份整个项目，包括隐藏目录、审批台账和已交付文件。先用副本验证。回退时停止 Rust 进程，再用 Python 版读取最新记录。若需恢复旧备份，先核对新增的决定和交付。

## Install and try it

For the v0.0.2 Linux x86_64 release, download the Rust archive and checksum together. Run the first shell block in the download directory. Keep the extracted folder intact. Run the second block to create a sample project and inspect its first task. These steps require no Python or model account.

For a native ZIP, verify SHA256SUMS, extract it separately and add its bin folder to PATH. Check the installation with `gex-rs --version` and `gex-rs doctor`.

For real work, configure Codex CLI and Claude Code before running `gex-rs run`. Selected context is sent to the configured model providers. Interactive checks also need Ego Browser. Use `gex-rs --help` for commands and `gex-rs board --help` for optional board integration. Only enable a board watcher after authorizing the external client to read requests and post notices.

You can keep the Python launcher installed. Stop all writers before switching versions, back up the project including hidden state and deliveries, and test a copy first. When rolling back, keep recent decisions and deliveries. Check for new work before restoring an older backup.
