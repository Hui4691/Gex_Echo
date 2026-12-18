# Gex Echo · Rust

## 安装与试用

从 [v0.0.3](https://github.com/Hui4691/Gex_Echo/releases/tag/v0.0.3) 下载对应平台的 ZIP 和 `SHA256SUMS`。在下载目录校验后解压，保留整个安装目录。

| 平台 / Platform | 文件名结尾 / ZIP suffix |
| --- | --- |
| macOS · Apple silicon | `aarch64-apple-darwin.zip` |
| Windows x64 | `x86_64-pc-windows-msvc.zip` |
| Linux x64 | `x86_64-unknown-linux-gnu.zip` |
| Linux ARM64 | `aarch64-unknown-linux-gnu.zip` |

**macOS / Linux** 在终端执行。以下命令自动选择本机平台，只将安装目录加入当前终端。

```sh
case "$(uname -s)-$(uname -m)" in
  Darwin-arm64) target=aarch64-apple-darwin ;;
  Linux-x86_64) target=x86_64-unknown-linux-gnu ;;
  Linux-aarch64) target=aarch64-unknown-linux-gnu ;;
esac
pkg="gex-echo-community-v0.0.3-rust-$target"
if [ "$(uname -s)" = Darwin ]; then
  grep -F "  $pkg.zip" SHA256SUMS | shasum -a 256 -c -
else
  grep -F "  $pkg.zip" SHA256SUMS | sha256sum -c -
fi &&
unzip -q "$pkg.zip" &&
export GEX_ROOT="$PWD/$pkg" &&
export PATH="$GEX_ROOT/bin:$PATH"
```

**Windows x64** 在 PowerShell 执行。

```powershell
$pkg = 'gex-echo-community-v0.0.3-rust-x86_64-pc-windows-msvc'
$hash = (Get-FileHash -Algorithm SHA256 "$pkg.zip").Hash
if ((Get-Content SHA256SUMS) -notcontains "$hash  $pkg.zip") { throw 'Checksum mismatch' }
Expand-Archive -LiteralPath "$pkg.zip" -DestinationPath .
$env:GEX_ROOT = (Resolve-Path $pkg).Path
$env:Path = "$env:GEX_ROOT\bin;$env:Path"
```

校验、解压成功后，在同一终端检查版本和客户端配置。

```sh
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

- Rust 运行时无需 Python。正式执行 `gex-rs run` 前配置好 Codex CLI 和 Claude Code，所选资料会提交给模型服务。原型检查另需 Ego Browser 及其运行环境。按 `status` 返回的卡片编号和修订号，用 `gex-rs reply <card> <rev> '通过'` 或 `'退回：修改意见'` 处理已核对的版本。
- 个人偏好与项目事实初始为空。按需使用包内两项初始化技能，先预览再确认。项目 MCP 命令为 `gex-rs --project "$GEX_ROOT" mcp`，PowerShell 中使用 `$env:GEX_ROOT`。任务 MCP 使用 `gex-rs --project "$PWD" mcp task`。宿主配置须填写实际绝对路径。
- 看板使用单独安装并登录的客户端。在独立目录准备仅本人可读的配置，参考 `deploy/board.example.json`。仅在准备好授权收发通知后执行 `gex-rs board --config /path/to/board.json watch`。
- Python 命令 `gex` 与 Rust 命令 `gex-rs` 可并存。切换已有项目时先停写并备份整个项目，包括隐藏目录、审批台账和已交付文件。先用副本验证。回退时停止 Rust 进程，再用 Python 版读取最新记录。若需恢复旧备份，先核对新增的决定和交付。

## Install and try it

Download the [v0.0.3 ZIP](https://github.com/Hui4691/Gex_Echo/releases/tag/v0.0.3) for your platform from the table above and the shared `SHA256SUMS` file. Run the macOS/Linux or Windows block in your download directory to verify the ZIP, extract it and add its bin folder to PATH for this session. Keep the folder intact. Check the installation with `gex-rs --version` and `gex-rs doctor`. The booking demo above needs no Python or model account.

For real work, configure Codex CLI and Claude Code before running `gex-rs run`. Selected context is sent to the configured model providers. Interactive checks also need Ego Browser. Use `gex-rs --help` for commands and `gex-rs board --help` for optional board integration. Only enable a board watcher after authorizing the external client to read requests and post notices.

You can keep the Python launcher installed. Stop all writers before switching versions, back up the project including hidden state and deliveries, and test a copy first. When rolling back, keep recent decisions and deliveries. Check for new work before restoring an older backup.
