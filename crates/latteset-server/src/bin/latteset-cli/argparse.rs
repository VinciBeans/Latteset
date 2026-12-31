//! CLI 参数解析（Cmd/Args + 手写解析器；模块拆分：自 latteset-cli.rs bin 根逐字外移）。
//!
//! 为什么不用 clap / 手写解析的划算账：见 bin 根模块头注释（本 crate 零新增依赖）。
use std::path::PathBuf;

#[derive(Debug, PartialEq)]
pub enum Cmd {
    Help,
    Open,
    Compile { quick: bool },
    Status,
    Errors,
    Outline,
    Tree { all: bool },
    Read { path: String },
    Write { path: String, content: String },
    Forward { file: String, line: u32, column: u32 },
    Inverse { page: u32, x: f32, y: f32 },
    /// 公式预览（roadmap ㊸ 切片 2）：math <公式> 或 math -（从 stdin 读，躲开 PowerShell 的 $ 展开）。
    Math { formula: String },
    Settings,
}

#[derive(Debug, PartialEq)]
pub struct Args {
    pub project: Option<PathBuf>,
    pub config_dir: Option<PathBuf>,
    pub cmd: Cmd,
}

pub fn parse(raw: &[String]) -> Result<Args, String> {
    let mut rest: Vec<String> = Vec::new();
    let mut project = None;
    let mut config_dir = None;
    let mut i = 0;
    while i < raw.len() {
        match raw[i].as_str() {
            "--project" => {
                project = Some(PathBuf::from(take_value(raw, &mut i, "--project")?));
            }
            "--config-dir" => {
                config_dir = Some(PathBuf::from(take_value(raw, &mut i, "--config-dir")?));
            }
            "--help" | "-h" => return Ok(Args { project, config_dir, cmd: Cmd::Help }),
            other => rest.push(other.to_string()),
        }
        i += 1;
    }

    let Some(name) = rest.first().cloned() else {
        return Ok(Args { project, config_dir, cmd: Cmd::Help });
    };
    let cmd = parse_command(&name, &rest[1..])?;
    Ok(Args { project, config_dir, cmd })
}

/// 解析子命令及其参数：命令内的小旗标（`--quick`/`--all`/`--column`/`--x`/`--y`）位置无关，
/// 值型参数单独取；位置参数由 `positional` 收集。
pub fn parse_command(name: &str, tail: &[String]) -> Result<Cmd, String> {
    // 命令内的小旗标（位置无关，值型参数单独取）
    let has = |flag: &str| tail.iter().any(|a| a == flag);
    let value_of = |flag: &str| -> Option<String> {
        tail.iter().position(|a| a == flag).and_then(|p| tail.get(p + 1)).cloned()
    };
    let positional: Vec<String> = {
        let mut out = Vec::new();
        let mut skip = false;
        for (idx, a) in tail.iter().enumerate() {
            if skip {
                skip = false;
                continue;
            }
            if a.starts_with("--") {
                // 值型旗标吃掉下一个 token
                if matches!(a.as_str(), "--column" | "--x" | "--y") && tail.get(idx + 1).is_some() {
                    skip = true;
                }
                continue;
            }
            out.push(a.clone());
        }
        out
    };
    let number = |flag: &str, dflt: f32| -> Result<f32, String> {
        match value_of(flag) {
            Some(v) => v.parse::<f32>().map_err(|_| format!("{flag} 需要一个数字，得到 {v}")),
            None => Ok(dflt),
        }
    };

    let cmd = match name {
        "help" => Cmd::Help,
        "open" => Cmd::Open,
        "compile" => Cmd::Compile { quick: has("--quick") },
        "status" => Cmd::Status,
        "errors" => Cmd::Errors,
        "outline" => Cmd::Outline,
        "tree" => Cmd::Tree { all: has("--all") },
        "read" => Cmd::Read {
            path: positional.first().cloned().ok_or("read 需要 <路径>")?,
        },
        "write" => {
            let path = positional.first().cloned().ok_or("write 需要 <路径>")?;
            let content = positional.get(1).cloned().ok_or("write 需要 <内容>（用 - 从 stdin 读）")?;
            Cmd::Write { path, content }
        }
        "forward" => {
            let file = positional.first().cloned().ok_or("forward 需要 <文件>")?;
            let line: u32 = positional
                .get(1)
                .ok_or("forward 需要 <行号>")?
                .parse()
                .map_err(|_| "forward 的 <行号> 必须是整数".to_string())?;
            Cmd::Forward {
                file,
                line,
                column: number("--column", 1.0)? as u32,
            }
        }
        "math" => {
            let formula = positional.first().cloned().ok_or("math 需要 <公式>（用 - 从 stdin 读）")?;
            Cmd::Math { formula }
        }
        "inverse" => {
            let page: u32 = positional
                .first()
                .ok_or("inverse 需要 <页号>")?
                .parse()
                .map_err(|_| "inverse 的 <页号> 必须是整数".to_string())?;
            Cmd::Inverse {
                page,
                x: number("--x", 0.0)?,
                y: number("--y", 0.0)?,
            }
        }
        "settings" => Cmd::Settings,
        other => return Err(format!("未知命令：{other}")),
    };
    Ok(cmd)
}

fn take_value(raw: &[String], i: &mut usize, flag: &str) -> Result<String, String> {
    *i += 1;
    raw.get(*i).cloned().ok_or_else(|| format!("{flag} 需要一个值"))
}
