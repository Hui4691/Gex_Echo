//! Independent alpha launcher. No lookup or fallback to the Python installation.
mod local;
mod progress;
use clap::{Parser, Subcommand, ValueEnum};
use gex_knowledge::{Kind, MEMORY_LIMIT, memory};
use gex_platform::project::Project;
use std::{
    io::{self, Read},
    path::PathBuf,
    process::ExitCode,
};

#[derive(Parser)]
#[command(name = "gex-rs", version, about = "Gex Echo · 独立项目与离线任务检查")]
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
    /// 检查本地模型客户端能否找到，不发起请求
    Doctor,
    /// 只读检查独立的 SQLite 备份，请勿直接使用运行中的数据库
    Inspect { snapshot: PathBuf },
    /// 初始化独立项目
    Init {
        #[arg(long)]
        name: Option<String>,
        #[arg(long,default_value="v2",value_parser=["v1","v2"])]
        workflow: String,
        #[arg(long, default_value_t = 4)]
        reviews: u8,
        #[arg(long, default_value = "deliveries")]
        output: String,
    },
    /// 登记需求并冻结本单资料，不调用模型
    New(local::New),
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
        Command::Doctor => println!("{:#}", gex_runtime::probe()),
        Command::Inspect { snapshot } => println!("{}", gex_storage::inspect(&snapshot)?),
        Command::Init {
            name,
            workflow,
            reviews,
            output,
        } => {
            let path = Project::init(&root, name.as_deref(), &workflow, reviews, &output)?;
            println!("{}", path.display());
        }
        Command::New(request) => println!("{:#}", local::Local::open(&root)?.create(request)?),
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
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(code) => {
            eprintln!("{code}");
            ExitCode::FAILURE
        }
    }
}
