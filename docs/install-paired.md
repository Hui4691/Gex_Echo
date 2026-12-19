# Gex Echo · Linux 双客户端验证包

本包用于本地隔离验证。解压到新目录，使用包内的 `bin/gex-rs`。保留现有安装、任务库和看板配置。

1. 在压缩包目录执行 `sha256sum -c SHA256SUMS`。核对交付来源、manifest.json 的提交及版本。执行 `bin/gex-rs --version`，版本应与清单一致并带有 `+pi.community`。
2. 需要 Linux、可用的 bubblewrap、Codex CLI 0.177.4、Pi 1.4.0、Node 和 ego-browser。两个客户端分别连接独立的本机网关。此包不含账号、网关、模型或旧单迁移凭据。
3. 在清单对应提交的 docs/engineering-contracts.md 查阅「Linux 双客户端候选构建」，按约定配置 GEX_AGENT_ROUTES。在空白测试目录使用程序的 `doctor` 命令检查权限、文件、套接字和客户端版本。
4. doctor 通过后仍须核实上游身份、图片、计量和授权。仅在独立测试目录使用合成数据。退出试验时停止测试进程，撤销本次设置的环境变量并切回原安装。勿将试验任务库覆盖到现有项目。

本地 Linux 候选包支持按项目试用快速通道。项目配置的 `project.fast_review` 可设为 `both`（两步分别确认）或 `final`（最终确认）。省略时保留标准流程。风险升档与必须逐关确认的限制仍然有效。
