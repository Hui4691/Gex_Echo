//! Independent Rust launcher. No lookup or fallback to the Python installation.
mod board;
mod build_identity;
mod evaluate;
mod evolution;
mod local;
mod mcp;
mod progress;
mod route_hint;
#[cfg(target_os = "linux")]
mod snapshot;
use clap::{Parser, Subcommand, ValueEnum};
use gex_knowledge::{Kind, MEMORY_LIMIT, memory};
use gex_platform::project::Project;
use serde_json::json;
use std::{
    io::{self, Read},
    path::PathBuf,
    process::ExitCode,
};

#[derive(Parser)]
#[command(name = "gex-rs", version = build_identity::VERSION, about = "Gex Echo · 独立项目与离线任务检查")]
struct Cli {
    #[arg(long, help = "本地项目根目录")]
    project: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}
#[derive(Clone, Copy, ValueEnum)]
enum MemoryKind {
    Personal,
    Project,
}
#[derive(Subcommand)]
enum Command {
    /// 查看和处理已绑定的 Multica 或 Alma 看板
    Board(board::Options),
    /// 启动本机 MCP 标准输入输出服务
    Mcp {
        #[command(subcommand)]
        mode: Option<mcp::Mode>,
    },
    /// 封存、运行和核对隔离评测
    Evaluate {
        #[command(subcommand)]
        action: evaluate::Action,
    },
    /// 结案反馈、独立复验和本人确认启用
    Evolution {
        #[arg(long)]
        config: Option<PathBuf>,
        #[command(subcommand)]
        action: evolution::Action,
    },
    /// 检查本地模型客户端能否找到，不发起请求
    Doctor,
    /// 使用独立获取的 SHA-256 校验归档，不解压
    Verify {
        #[arg(long)]
        archive: PathBuf,
        #[arg(long)]
        sha256: String,
        #[arg(long)]
        render: bool,
    },
    /// 只读检查独立的 SQLite 备份，请勿直接使用运行中的数据库
    Inspect {
        snapshot: PathBuf,
        #[arg(long)]
        manifest: Option<String>,
    },
    /// 只从离线备份创建独立 Pi 复审副本，输出新库和外部核对摘要
    MigrateReview {
        snapshot: PathBuf,
        #[arg(long)]
        sha256: String,
        #[arg(long)]
        scope: String,
        #[arg(long)]
        output: PathBuf,
    },
    /// 初始化独立项目
    Init {
        #[arg(long)]
        name: Option<String>,
        #[arg(long,default_value="v2",value_parser=["v1","v2"])]
        workflow: String,
        #[arg(long, default_value_t = 4)]
        reviews: u8,
        /// v2 所有需求逐关签认，不参与快速流程（须配合 4 次审阅）
        #[arg(long)]
        require_all_gates: bool,
        #[arg(long, default_value = "deliveries")]
        output: String,
    },
    /// 登记需求并冻结本单资料，不调用模型
    New(local::New),
    #[cfg(target_os = "linux")]
    /// 预览无关事项分列。本人核对未分配原文后用 --confirm 和 binding 终止原单并建单
    Separate {
        card: String,
        rev: i64,
        #[arg(long)]
        confirm: Option<String>,
    },
    #[cfg(target_os = "linux")]
    /// 独立项目父单和子需求（Pi 候选运行时）
    Family {
        card: String,
        #[command(subcommand)]
        action: local::family::Action,
    },
    /// 推进到下一次需要本人操作的位置
    Run,
    /// 回复已展示的卡片与版本
    Reply {
        card: String,
        rev: i64,
        text: String,
    },
    /// 按内容重审，最后一项为修订原因
    Amend {
        card: String,
        rev: i64,
        #[arg(value_parser=["goal","scope","permission","rule","path","copy"])]
        kind: String,
        #[arg(num_args=2..,required=true)]
        items: Vec<String>,
    },
    /// 撤销本次修订
    Restore {
        card: String,
        rev: i64,
        reason: String,
    },
    /// 撤销跨单复用
    Revoke {
        card: String,
        rev: i64,
        memory_version: i64,
        reason: String,
    },
    /// 为旧决定确定业务含义
    Classify {
        card: String,
        rev: i64,
        memory_version: i64,
        object: String,
        meaning: String,
    },
    /// 查看当前或最近一单
    Status,
    /// 读取标准输入中的 JSON 数组，默认只预览
    Memory {
        kind: MemoryKind,
        #[arg(long, help = "本人确认后的预览摘要")]
        confirm: Option<String>,
    },
}

fn run(cli: Cli) -> Result<(), String> {
    let root = std::path::absolute(cli.project.unwrap_or_else(|| PathBuf::from(".")))
        .map_err(|_| "BAD_PROJECT_ROOT")?;
    match cli.command {
        Command::Board(options) => board::run(options)?,
        Command::Mcp { mode } => mcp::serve(&root, mode.unwrap_or(mcp::Mode::Project))?,
        Command::Evaluate { action } => println!("{:#}", evaluate::run(action)?),
        Command::Evolution { config, action } => {
            println!("{:#}", evolution::run(&root, config, action)?)
        }
        Command::Verify {
            archive,
            sha256,
            render,
        } => {
            let path = std::path::absolute(archive).map_err(|_| "UNSAFE_PATH")?;
            let data = gex_platform::read_regular(&path, 40 * 1024 * 1024, false)?;
            println!("{:#}", gex_delivery::verify(&data, &sha256, render)?);
        }
        Command::Doctor => println!("{:#}", gex_runtime::doctor()?),
        Command::MigrateReview {
            snapshot,
            sha256,
            scope,
            output,
        } => {
            let snapshot = std::path::absolute(snapshot).map_err(|_| "UNSAFE_PATH")?;
            let output = std::path::absolute(output).map_err(|_| "UNSAFE_PATH")?;
            gex_storage::inspect(&snapshot)?;
            let input = gex_platform::read_regular(&snapshot, 512 * 1024 * 1024, true)?;
            let profile = json!({"scope":scope,"actors":["local"],"skills":gex_knowledge::catalog::policy_versions("v1")?});
            let (bytes, receipt) = gex_storage::workflow::Workflow::migrate_backup(
                &input,
                &sha256,
                profile,
                gex_runtime::active_routes()?,
                gex_platform::local::now()?,
            )
            .map_err(|e| e.code())?;
            gex_platform::create_once(&output, &bytes)?;
            println!("{receipt}");
        }
        Command::Inspect { snapshot, manifest } => {
            let report = match manifest {
                Some(pin) => gex_storage::workflow::Workflow::inspect_migrated(&snapshot, &pin)
                    .map_err(|e| e.code())?,
                None => gex_storage::inspect(&snapshot)?,
            };
            println!("{report}");
        }
        Command::Init {
            name,
            workflow,
            reviews,
            require_all_gates,
            output,
        } => {
            let path = Project::init_with_policy(
                &root,
                name.as_deref(),
                &workflow,
                reviews,
                require_all_gates,
                &output,
            )?;
            println!("{}", path.display());
        }
        Command::New(request) => println!("{:#}", local::Local::open(&root)?.create(request)?),
        #[cfg(target_os = "linux")]
        Command::Separate { card, rev, confirm } => println!(
            "{:#}",
            local::Local::open(&root)?.separate(&card, rev, confirm.as_deref())?
        ),
        #[cfg(target_os = "linux")]
        Command::Family { card, action } => {
            println!("{:#}", local::Local::open(&root)?.family(&card, action)?)
        }
        Command::Run => println!("{:#}", local::Local::open(&root)?.run()?),
        Command::Reply { card, rev, text } => {
            println!("{:#}", local::Local::open(&root)?.reply(&card, rev, &text)?)
        }
        Command::Amend {
            card,
            rev,
            kind,
            mut items,
        } => {
            let reason = items.pop().ok_or("REASON_REQUIRED")?;
            println!(
                "{:#}",
                local::Local::open(&root)?.change(
                    &card,
                    rev,
                    "reopen_content",
                    json!({"kind":kind,"items":items,"reason":reason})
                )?
            );
        }
        Command::Restore { card, rev, reason } => println!(
            "{:#}",
            local::Local::open(&root)?.change(
                &card,
                rev,
                "reject_change",
                json!({"reason":reason})
            )?
        ),
        Command::Revoke {
            card,
            rev,
            memory_version,
            reason,
        } => println!(
            "{:#}",
            local::Local::open(&root)?.change(
                &card,
                rev,
                "revoke_memory",
                json!({"memory_version":memory_version,"reason":reason})
            )?
        ),
        Command::Classify {
            card,
            rev,
            memory_version,
            object,
            meaning,
        } => println!(
            "{:#}",
            local::Local::open(&root)?.change(
                &card,
                rev,
                "classify_memory",
                json!({"memory_version":memory_version,"object":object,"meaning":meaning})
            )?
        ),
        Command::Status => println!("{:#}", local::Local::open(&root)?.status()?),
        Command::Memory { kind, confirm } => {
            let mut raw = Vec::new();
            io::stdin()
                .lock()
                .take(MEMORY_LIMIT as u64 + 1)
                .read_to_end(&mut raw)
                .map_err(|_| "MEMORY_INPUT_OR_PATH_ERROR")?;
            let kind = match kind {
                MemoryKind::Personal => Kind::Personal,
                MemoryKind::Project => Kind::Project,
            };
            let result = memory(&root, kind, &raw, confirm.as_deref())?;
            if result["created"] == true {
                println!(
                    "已写入并核对 {}",
                    result["path"].as_str().ok_or("UNSAFE_PATH")?
                );
            } else {
                println!("{result:#}");
            }
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    #[cfg(target_os = "linux")]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("snapshot")) {
        return if std::env::current_exe().ok().as_deref() == Some(std::path::Path::new("/trial"))
            && snapshot::serve().is_ok()
        {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
    #[cfg(target_os = "linux")]
    if let Some(exit) = gex_runtime::pi::gateway_entry() {
        return exit;
    }
    let result = if std::env::var_os("MULTICA_TOKEN").is_some()
        && std::path::Path::new(".multica/daemon_task_context.json").is_file()
    {
        board::from_daemon()
    } else {
        run(Cli::parse())
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(code) => {
            eprintln!("{code}");
            ExitCode::FAILURE
        }
    }
}
