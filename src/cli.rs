//! Public command line of the archived cli.py. Parsing must precede config IO.
use clap::{Parser, Subcommand, error::ErrorKind};
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    bin_name = "cli.py",
    disable_help_subcommand = true,
    args_override_self = true,
    version = crate::web::runtime_profile_version()
)]
/// 光鸭网盘 (Guangyapan) 飞牛系统 fnOS 命令行客户端
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Subcommand)]
pub enum Command {
    /// 启动 Web UI 服务
    Server {
        /// 监听端口 (默认 8998)
        #[arg(short, long)]
        port: Option<u16>,
        /// 配置文件路径 (默认 config.json)
        #[arg(short, long)]
        config: Option<PathBuf>,
    },
    /// 查看网盘文件列表
    List {
        /// 父文件夹 ID (留空为根目录)
        #[arg(value_name = "parent_id")]
        parent_id: Option<String>,
    },
    /// 预览 1–10 个 UTF-8 文件（输出包含原文的 JSON，请勿写入日志）
    #[command(alias = "return_text")]
    ReturnText {
        #[arg(required = true, value_name = "remote_id")]
        ids: Vec<String>,
    },
    /// 下载网盘文件到本地
    Download {
        /// 文件 ID
        #[arg(value_name = "file_id")]
        file_id: String,
        /// 本地保存路径或目录
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// 云添加磁力链接任务
    Magnet {
        /// 磁力链接或 HTTP 下载链接
        #[arg(value_name = "url")]
        url: String,
        /// 保存到网盘文件夹 ID
        #[arg(short, long, default_value = "")]
        dir: String,
        /// 重命名任务名称
        #[arg(short, long)]
        name: Option<String>,
    },
    /// 云添加 BT 种子文件任务
    Torrent {
        /// 本地 .torrent 文件路径
        #[arg(value_name = "torrent_path")]
        torrent_path: PathBuf,
        /// 保存到网盘文件夹 ID
        #[arg(short, long, default_value = "")]
        dir: String,
    },
    /// 分享：从标准输入读取 JSON，避免链接和提取码进入命令行历史
    Share {
        #[arg(value_parser = ["create", "search", "roots", "save", "status"])]
        action: String,
    },
    /// 查看云离线下载任务列表与进度
    Tasks,
    /// 上传本地文件到光鸭网盘 (支持极速秒传)
    Upload {
        /// 要上传的本地文件路径
        #[arg(value_name = "file_path")]
        file_path: PathBuf,
        /// 网盘目标文件夹 ID
        #[arg(short, long, default_value = "")]
        dir: String,
        /// 网盘中显示的文件名
        #[arg(short, long)]
        name: Option<String>,
    },
    /// 重命名：按顺序给出一组或多组 文件ID 新名称
    Rename {
        #[arg(required = true, num_args = 2.., value_name = "ID NAME")]
        pairs: Vec<String>,
    },
    /// 复制文件或目录，返回任务 ID，用 copy-status 查询结果
    Copy {
        #[arg(required = true, value_name = "ID")]
        ids: Vec<String>,
        /// 目标目录 ID，根目录传空字符串
        #[arg(short, long)]
        dir: String,
    },
    /// 查询云端复制任务（只查一次，不会重新提交）
    CopyStatus { task_id: String },
    /// 查看文件或目录详情
    Detail {
        #[arg(required = true, value_name = "ID")]
        ids: Vec<String>,
    },
    /// 在光鸭网盘中新建文件夹
    Mkdir {
        /// 新文件夹名称
        #[arg(value_name = "name")]
        name: String,
        /// 父文件夹 ID (留空表示根目录)
        #[arg(short, long, default_value = "")]
        dir: String,
    },
    /// 内部应用更新后台进程（不对外公开）
    #[command(hide = true)]
    UpdateWorker {
        /// prepare | confirm | resume
        #[arg(long)]
        action: String,
        /// 目标版本
        #[arg(long)]
        version: Option<String>,
        /// 用户确认的包校验指纹
        #[arg(long)]
        fingerprint: Option<String>,
        /// 内部状态目录（默认为 /var/tmp/guangyapan-rust-update）
        #[arg(long)]
        state_dir: Option<PathBuf>,
    },
}

// Keep cloud and filesystem work out of the parser, including its exit paths.
mod dispatch;
pub use dispatch::run;

#[cfg(test)]
impl Command {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Server { .. } => "server",
            Self::List { .. } => "list",
            Self::ReturnText { .. } => "return-text",
            Self::Download { .. } => "download",
            Self::Magnet { .. } => "magnet",
            Self::Torrent { .. } => "torrent",
            Self::Tasks => "tasks",
            Self::Share { .. } => "share",
            Self::Upload { .. } => "upload",
            Self::Rename { .. } => "rename",
            Self::Copy { .. } => "copy",
            Self::CopyStatus { .. } => "copy-status",
            Self::Detail { .. } => "detail",
            Self::Mkdir { .. } => "mkdir",
            Self::UpdateWorker { .. } => "update-worker",
        }
    }
}

pub fn parse() -> Command {
    let cli = Cli::try_parse().unwrap_or_else(|err| {
        // Even invalid share invocations may contain a pasted capability URL.
        if std::env::args_os().nth(1).is_some_and(|arg| arg == "share")
            && !matches!(
                err.kind(),
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
            )
        {
            eprintln!(
                "usage: share <create|search|roots|save|status>（参数仅通过标准输入 JSON 提交）"
            );
            std::process::exit(2);
        }
        // Preserve argparse's public diagnostic vocabulary and stream selection.
        let text = err.to_string().replace("Usage: ", "usage: ");
        let (original, legacy) = match err.kind() {
            ErrorKind::DisplayHelp | ErrorKind::DisplayVersion => {
                print!("{text}");
                std::process::exit(0);
            }
            ErrorKind::MissingRequiredArgument => (
                "the following required arguments were not provided",
                "the following arguments are required",
            ),
            ErrorKind::InvalidSubcommand => ("unrecognized subcommand", "invalid choice:"),
            ErrorKind::UnknownArgument => ("unexpected argument", "unrecognized arguments:"),
            ErrorKind::ValueValidation => ("invalid value", "invalid int value"),
            _ => ("error:", "error:"),
        };
        eprint!("{}", text.replacen(original, legacy, 1));
        std::process::exit(2);
    });
    cli.command.unwrap_or(Command::Server {
        port: None,
        config: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn schema_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn d47_version_flag_reports_runtime_profile_version() {
        let err = match Cli::try_parse_from(["cli.py", "--version"]) {
            Err(err) => err,
            Ok(_) => panic!("--version must exit through clap DisplayVersion"),
        };
        assert_eq!(err.kind(), ErrorKind::DisplayVersion);
        let rendered = err.to_string();
        assert!(rendered.contains(crate::web::runtime_profile_version()));
    }

    #[test]
    fn accepts_legacy_option_forms() {
        for args in [
            vec!["list", "parent"],
            vec!["tasks"],
            vec!["mkdir", "folder", "-d", "parent"],
            vec!["download", "id", "--output=dir"],
            vec!["torrent", "--dir", "parent", "file.torrent"],
            vec!["upload", "file", "-n", "new", "-d", "parent"],
            vec!["magnet", "url", "--name", "new", "--dir", "parent"],
            vec!["server", "-p9001", "--config=custom.json"],
        ] {
            let cli =
                Cli::try_parse_from(std::iter::once("cli.py").chain(args.iter().copied())).unwrap();
            assert_eq!(cli.command.unwrap().name(), args[0]);
        }
    }
}
