//! MCP 工具定义（工具表的**数据**部分；模块拆分：自 mcp.rs 逐字外移）。
//!
//! 各 `*_tools()` 按类别返回一组工具定义（name/description/inputSchema）；
//! mcp.rs 的 `tools()` 负责聚合，消息处理与工具执行仍留在 mcp.rs。
use super::Tool;
use serde_json::json;

/// 项目入口：`project_open`（多数工具需先调用它）。
pub(super) fn project_tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "project_open",
            description: "打开 TeX 项目（目录）并返回根文件、候选与生效设置。多数工具需要先调用它；不传 project 时用进程当前目录。",
            input_schema: json!({
                "type": "object",
                "properties": { "project": { "type": "string", "description": "项目目录（绝对路径；省略则用当前目录）" } },
                "additionalProperties": false
            }),
        },
    ]
}

/// 编译回路：`compile` 及其状态 / 错误查询。
pub(super) fn compile_tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "compile",
            description: "编译一次并等待结果（等价 GUI 的「编译」）。返回 {status, errors, pdf_path, elapsed_ms, kind}。status=success 才算通过；quick=true 是草稿档（预算内追收敛，追不上就停在草稿态、引用/索引可能落后一趟）。",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "project": { "type": "string", "description": "项目目录（省略则用当前目录；会先自动打开）" },
                    "quick": { "type": "boolean", "description": "true = 草稿档（默认 false = 跑到中间产物稳定）" }
                },
                "additionalProperties": false
            }),
        },
        Tool {
            name: "compile_get_status",
            description: "本会话最近一次编译的状态（status/elapsed_ms/kind）；未编译过时返回 none。",
            input_schema: json!({ "type": "object", "properties": {}, "additionalProperties": false }),
        },
        Tool {
            name: "compile_get_errors",
            description: "本会话最近一次编译的结构化错误列表 [{message,file,line,kind,diagnosis}]（含「原因 + 怎么改」诊断）。",
            input_schema: json!({ "type": "object", "properties": {}, "additionalProperties": false }),
        },
    ]
}

/// 文件与结构读写：`outline_get` / `project_tree` / `file_read` / `file_write`。
pub(super) fn file_tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "outline_get",
            description: "文档大纲（章/节/小节 → 文件:行号），用于理解文档结构。",
            input_schema: json!({
                "type": "object",
                "properties": { "project": { "type": "string" } },
                "additionalProperties": false
            }),
        },
        Tool {
            name: "project_tree",
            description: "项目文件列表。默认只列 .tex（排除 tmp/ 与隐藏项）；all=true 列全部文件。",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "project": { "type": "string" },
                    "all": { "type": "boolean", "description": "true = 包含非 .tex 文件" }
                },
                "additionalProperties": false
            }),
        },
        Tool {
            name: "file_read",
            description: "读项目内文件（UTF-8；非 UTF-8 会返回明确错误）。",
            input_schema: json!({
                "type": "object",
                "properties": { "path": { "type": "string", "description": "项目内绝对路径或相对路径" } },
                "required": ["path"],
                "additionalProperties": false
            }),
        },
        Tool {
            name: "file_write",
            description:
                "写项目内文件（覆盖；文件不存在则创建，父目录必须在项目内）。返回写入的绝对路径。",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "content": { "type": "string" }
                },
                "required": ["path", "content"],
                "additionalProperties": false
            }),
        },
    ]
}

/// SyncTeX 正反向定位。
pub(super) fn synctex_tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "synctex_forward",
            description: "源码位置 → PDF 页码/坐标（{page,x,y}）。需要先编译过。",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "file": { "type": "string" }, "line": { "type": "integer" }, "column": { "type": "integer" }
                },
                "required": ["file", "line"],
                "additionalProperties": false
            }),
        },
        Tool {
            name: "synctex_inverse",
            description: "PDF 页码/坐标 → 源码位置（{source, note}）。命中目录/参考文献等生成内容时会就近回落到最近源码，并在 note 里说明。",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "page": { "type": "integer" }, "x": { "type": "number" }, "y": { "type": "number" }
                },
                "required": ["page"],
                "additionalProperties": false
            }),
        },
    ]
}

/// 生效设置查询。
pub(super) fn settings_tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "settings_get",
            description: "生效设置（mode/debounce/timeout/tectonic/root_file/notices）——确认 AI 的假设与实际一致。",
            input_schema: json!({ "type": "object", "properties": {}, "additionalProperties": false }),
        },
    ]
}
