# scripts/ —— 工具脚本索引

> **这里不按主题分子目录**：约 50 处文档逐字引用 `node scripts/<name>.mjs`（`docs/dev/modules.md` §12.3、
> `docs/design.md` 的基准节、各份 research 报告），搬迁只会造成大面积链接失效而换不到实际收益
> （2026-09 审计结论）。**新增脚本请同时在本表登记一行。**

## 构建与前置（package.json 直接调用）

| 脚本 | 用途 | 调用处 |
|---|---|---|
| `copy-pdf-worker.mjs` | 把 pdfjs 的 worker/cmaps 拷进 `public/pdfjs/`（`?worker&inline` 在 Tauri 下有 MIME/生命周期坑） | `npm run dev/build`（自动） |
| `with-tectonic-lib.ps1` | **内嵌 Tectonic（唯一形态）的唯一构建入口**：校验 vcpkg 环境（`RUSTFLAGS` / triplet / 六端口）+ `-Mode check\|tauri\|test\|cli`（`-Mode tauri` 透传 `npx tauri dev/build`；dot-source 时只设环境） | `npm run lib:check` / `lib:test` / `lib:cli`、`npm run tauri dev/build`、CI 的 `build-windows` 默认档（**已无 tag 专用库形态档**） |

## 基准与门禁（超预算/不确定即退出码 1）

| 脚本 | 用途 |
|---|---|
| `gen-bench-projects.mjs` | 生成基准夹具（夹具不入库，脚本入库）：六档 → `test_file/projects/bench/*`；**另生成 `gen-bench-bundle.mjs` 依赖的 3 个辅助夹具**（`test_file/projects/beamer工程`、`test_file/acc/fixtures/{biber,bibtex}工程`）。干净 checkout / CI 上代表集缓存未命中时，bundle 生成器会自动先跑它 |
| **`gen-bench-bundle.mjs`** | **代表集 bundle 生成器**（阶段③ T14b/T16）：按固定夹具名单（六档 + beamer + biblatex/bibtex + 中文 Fandol 四款 + lmodern 全字号）用 release CLI 从上游 `default_bundle_v33.tar` 按需取文件，落成 `test_file/tectonic-bundle`（DirBundle + `SHA256SUM`，digest/文件数/字节可复现；`--phase=gen|install|validate|all`、`--seed-cache` 复用缓存）。覆盖/体积见 `test_file/phase3/BUNDLE.md` |
| **`make-bundle.mjs`** | **产品精简宏包集打包器**（阶段③ T16）：把代表集打成**确定性 `.zip`**（固定时间戳/排序/deflate，单文件随安装包；上游 `ZipBundle` 直接可读）→ `src-tauri/resources/tectonic-bundle.zip`；输出 digest/文件数/字节/`zipSha256`，`--verify` 自校验、`--max-zip-mb` 体积门禁。发布入口 `with-tectonic-lib.ps1 -Mode tauri build` 会自动先跑它 |
| **`make-notices.mjs`** | **许可资源离线一致性复核**（G-L3 门禁）：`src-tauri/resources/licenses/` 按清单逐条 sha256 比对（NOTICE + 许可文本 + GPL 字体源码）；`--check` 只读校验（不一致退出码 1，CI `build-windows` 档独立步骤），`--collect` 换 bundle/依赖后重采集 |
| **`bench-embedded.mjs`** | **现行性能基线入口**（内嵌 Tectonic release CLI，阶段③起）：六档 × `cold-format` / `cold-project` / `noop` / `noop2` / `edit`（注释级编辑，A 闸门命中）/ `edit2`（真实改动，Quick）/ 跨项目 format 命中 / 进程地板；每档 3 次取中位并保留 min/max 与全部原始值、离群标注；解析 CLI JSON + stderr `库形态分阶段耗时`（含 `prep_ms`/`post_ms`/`preview_ms` 打点）；一条命令产出 JSON + 可摘进 docs 的 Markdown；超预算 / 两轮复现中位差 >10%（`--compare=`）/ 档编译失败 ⇒ 退出码 1。**口径与产物说明见 [testing.md](../docs/dev/testing.md) 与 `test_file/phase3/BASELINE.md`（工作区证据，不入库）** |
| `bench.mjs` | ⚠ **历史入口**（latexmk/xelatex 时代）：冷编译 / 空跑 / 编辑触发 / 端到端。产品已不走 latexmk 路径，数字只能当历史基线复现，判现行实现请用 `bench-embedded.mjs` |
| `bench-single-pass.mjs` | 编辑期"单趟 xelatex" vs 完整 latexmk 的 A/B（roadmap ㉘ 的收益评估） |
| `check-determinism.mjs` | 构建确定性：同一份源码连跑两次，PDF 是否**逐字节**相同（`--without-epoch` 可复现非确定性） |
| `validate-pdf.mjs` | PDF 页数 / 文本层断言（内嵌引擎真编复核用） |

## 编辑器与预览（真机探针）

| 脚本 | 用途 |
|---|---|
| `gen-large-project.mjs` | 生成"多文件大项目"编辑器侧夹具（三档） |
| `editor-report.mjs` | **WS 直驱真机的 8 探针**（每击键 / 折叠 / 大纲往返 / 内存…），超门槛退出码 1 |
| `gen-stream-fixture.mjs` | 生成"流式输出"验证用的长文档夹具（400 KB / 162 页，`--error` 造错误流） |

## SyncTeX 与 DVI/XDV 研究

| 脚本 | 用途 |
|---|---|
| `synctex-report.mjs` | 双向定位精度基线（三组样本 × 正反向 × 往返"跳到位"） |
| `synctex-selfcheck.mjs` | 进程内自解析 vs `synctex` CLI 逐点对拍 |
| `xdv-report.mjs` | XDV 页索引 / 页级差分 / 截断可读性（`--diff=` / `--truncate-at=` / `--watch=`） |
| `xdv-inc.mjs` | 追加式（增量）页索引：`--selftest` 与全量逐字段对拍、`--cost=` 成本对比 |
| `xdv-partial.mjs` | 半成品 XDV 合成器（流式出图的前置件，roadmap ㉞） |
| `tectonic-lib-xdvscan.mjs` | XDV 扫描复核（内嵌形态的 `tmp/<stem>.xdv` 恒存在） |
| `bench-tectonic-lib.mjs` | **历史入口**：原用于「库形态 vs 子进程」A/B 性能对照——子进程路径已在阶段②删除，对照对象不存在；不要用它判定当前实现 |

## 依赖与其它

| 脚本 | 用途 | 备注 |
|---|---|---|
| `fls-report.mjs` | `.fls` / `.fdb_latexmk` 依赖差集（G1 研究） | 研究工具，**未接线**到产品 |
| `render-diagrams.mjs` | 架构图渲染（Mermaid → `docs/diagrams/`） | ⚠ **本机跑不通**（缺 mermaid + 无头浏览器，ADR-0011 记） |
| `export-logo.mjs` | Logo PNG 导出 | ⚠ 依赖 `@resvg/resvg-js`（**不在 package.json 里**，需手动装） |
| `gen-log-error-corpus.ps1` | 生成 `crates/latteset-core/src/log_parser/real_error_corpus.rs`（真实错误语料） | 测试生成器，改语料时跑 |
| `tl-compile-matrix.ps1` | TeX Live 模板编译矩阵（语料调研用） | 一次性调研，结论已进 `docs/archive/research/` |
