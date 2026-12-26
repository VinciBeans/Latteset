# Tectonic 库形态：选定路径 B（自驱引擎 + 自持输出层）

**Tectonic 既有的「子进程形态」已落，但库形态（把 `tectonic` 当 crate 嵌进产品）能多拿到的能力，只有绕过高层 `ProcessingSession`、自己驱动三个引擎并自持 I/O 输出层才拿得到。** 本 ADR 记录：产品负责人批准采用**路径 B**，以及由此产生的对 ADR-0010 的结构性偏离（例外 X-5）。

> 依据文档：[Tectonic 库形态集成方案](../archive/tectonic-library-plan.md)（705 行 / sha256 `57C39565…`，已通过 t18 评审）§3.2/§3.4/§4.2/§4.4/§4.7/§8；实测分册 `test_file/research-tectonic-lib/` 下的 `engine-spike.md`（t5）、`io-determinism.md`（t3）、`runtime-compare.md`（t7）、`build-spike.md`（t4）。（上述实测分册为本地材料，未入库）

## 背景

**形态 B（子进程，已落）**：`Engine::Tectonic` 驱动官方 `tectonic.exe`，自带 bundle、不读用户 TeX Live，Quick 单趟出 PDF（快速路径实测 0.88–1.07 s 对 xelatex 两段 ≈1.96 s）。它的价值主张与库形态**解耦**：冷缓存 + 无条件 `-C` 导致全新机器拿不到 bundle 这件事，是形态 B 自身的缺陷，已另立任务修复，本 ADR 不涉及。

**形态 A（库内嵌）的信息增量**（roadmap §6.5）：① `IoProvider` 接管 IO；② 常驻 format / 省进程启动；③ `XdvEvents` 页事件与逐字形坐标；④ 三个 pass 自己编排、产物全程在内存；⑤ 结构化状态与错误。

**但高层路径拿不到其中两项**（t3 结论，`[本地源码]`）：

- `ProcessingSessionBuilder`（0.17）**没有**注入自定义 `IoProvider` 的入口——只有 `filesystem_root` / `output_dir` / `do_not_write_output_files` / `format_cache_path`（`test_file/tectonic-src/src/driver.rs:829-1112`；上游 checkout，本地按需检出、非 workspace 成员，行号随上游版本漂移）；
- 高层路径的能力上限 = 内存输入（**仅主文件**）+ 内存产物 + `StatusBackend`，**没有**编译中的逐页事件。

**实测判决**（t5 / t7）：

| 判据 | 结果 | 依据 |
|---|---|---|
| 内存 XDV → PDF（整份） | **成立** | 243,012 B XDV → 74,389 B PDF（26 页），与 CLI 页数/文本字符/全文文本 SHA256 前缀全等（t5 §2.2） |
| 内存 XDV **前缀** → PDF | **不成立** | 三种截断点一律 exit=1 且 0 字节产出（t5 §2.3） |
| 自定义 I/O 与 bundle/缓存隔离 | **成立** | 内存↔CLI 等价；`file://` 本地只读目录 bundle 可离线跑通（t5 §3） |
| 编译中逐页事件 | **官方 API 不成立；自建输出层成立** | 自建输出层 + `XdvParser::parse`：16 KB→4 页、243 KB→26 页（t5 §4.2） |
| 库形态对击键路径的延迟改善 | **无可证实改善** | PDF 后端腿：库形态 307 ms（常驻）/390 ms（新进程） vs CLI 同段 279 ms（t7） |
| 常驻复用收益 | **实测为正但幅度有限** | 同进程 3 次比 3 个新进程 −19%；同进程内复用 bundle 比每轮重开 −26%（约 −109 ms/次）；折算单次暖编 6–9%（t7） |
| 常驻 **format** 收益（核心卖点） | **未测到** | 需 `tectonic_engine_xetex` 全管线，本机缺 pkg-config/vcpkg（t7、t4 同因） |

⇒ 库形态的价值目前**由能力面（逐页事件 / I/O 接管 / 产物在内存）支撑，不是由已证实的延迟收益支撑**。这是一次取向选择，需要显式裁决与记录。

## 决策

**选定路径 B：自驱引擎 + 自持输出层。**

调用序列（方案 §3.4，九步）的要点：建 `CoreBridgeLauncher` + 自实现 `IoProvider` → `tectonic_bundles::detect_bundle` 取 bundle → **format 自管**（`input_open_format` / `write_format`）→ `TexEngine::process` 排版 → 中间产物留在我们 I/O 层 → `BibtexEngine::process`（需要时）→ `XdvipdfmxEngine::process` 转换 → 页事件把写句柄 tee 给 `XdvParser::parse(chunk)` → 收尾原子拷贝。

- **`ProcessingSession` 只作能力上限对照**，不作实现路径：它既不能注入 `IoProvider`，也没有逐页事件（见「背景」）。
- **规则落在新 crate `crates/latteset-tectonic/`**：workspace 成员；`src-tauri` 以 **optional 依赖 + feature `tectonic-lib`**（默认关）依赖它；**`latteset-infra` 不依赖它**；`CompileRunner` 的实现 `TectonicLibRunner` 与 `LatexmkRunner` 同级但不同 crate。
- **受根 `Cargo.toml` 的 `default-members` 约束**：当前根 `Cargo.toml` 只有 `members`、没有 `default-members` ⇒ workspace 成员会被根 `cargo build`（不带 `-p`）**默认构建**，optional 依赖 + feature **挡不住**（feature 只影响依赖解析）。因此必须同时把 `default-members` 列为 `src-tauri` / `crates/latteset-core` / `crates/latteset-infra` / `crates/latteset-server`，**把 `crates/latteset-tectonic` 排除在默认构建之外**。
- **批准事实**：**产品负责人于 2026-09-15 批准路径 B**（方案 §4.7 决策门据此闭合：批准人 = 产品负责人；触发条件 = 方案进入 t9 且采用路径 B；批准内容 = 明确接受「自研驱动（Tectonic 版）」这一取向偏离及其维护面）。
- **与 ADR-0005 的关系**：**不修改 ADR-0005**。ADR-0005 自己写明「性能瓶颈出现时以预算为标尺评估是否自研驱动」——本次正是**触发该保留条款**并获批准，属按其既有入口走，不是推翻它（方案 §4.4/§4.7）。
- **不批准时的退路**：退回**路径 A（`ProcessingSession`）**：放弃逐页事件与 `IoProvider` 级 I/O 接管，推荐档缩为「J3 整份 XDV→内存 PDF + bundle/缓存隔离」——这两项均已由 t5 实测成立，因此降级**不会**让该里程碑失去可交付成果。

## 对 ADR-0010 的结构性偏离与例外 X-5

ADR-0010 的纪律是「**infra 是文件系统与进程的唯一落点**；上层（src-tauri）不出现 `tokio::fs` / `std::fs` / `std::process`」。本决策在该纪律上开一个**范围明确的例外**：

- **偏离内容（X-5）**：新 crate `crates/latteset-tectonic/` 成为**外部依赖 / 原生链（C 链）的第二个落点**。
- **偏离范围的边界（必须保持）**：
  - 该例外**只覆盖这一个 crate 的外部依赖与 C 链**；
  - **`latteset-infra` 仍是默认依赖图中外部依赖、文件系统与进程的唯一落点**（`latteset-infra` **不依赖** `latteset-tectonic`）；
  - **上层（src-tauri）仍不出现 `std::fs` / `std::process`**：装配点仍是 `src-tauri/src/lib.rs:83-84` 那一行 trait 注入，且该层不出现 `Engine`；
  - 文件读写仍经 core 的 `FileSystem` trait——库形态的自实现 `IoProvider` 把它代理过去，而不是绕开它。
- **为什么不能放进 infra**：放进去会让**整仓默认构建**永远需要 vcpkg / 原生链（t4 §9 实测：即便关闭 feature，cargo 仍要解析整棵含可选依赖的依赖图）；配合 `default-members` 才能让默认构建保持零原生依赖。
- **同一份登记里的其余受控例外**（口径 (b)：受控例外并记 ADR）：
  - **X-1**：C 库（fontconfig / freetype2 / harfbuzz / graphite2 / ICU）自行读取字体与 config，**无法**经我们的 `FileSystem`；
  - **X-2**：`tectonic_bundles` 默认带 `geturl-reqwest` 网络栈（`ItarBundle` 走 HTTP Range）——须 `default-features = false`，或显式登记「bundle 获取是 crate 内部行为」；
  - **X-3**：C 代码的 abort/panic **无法被「树杀」**，取消只能做到「下一个 IoProvider 回调返回错误」⇒ 取消延迟须量化并写进 UI 语义（D1「失败可见」）；
  - ~~X-4（环境变量是进程级、无法分步施加）~~ **已证伪**：TeX 步与转换步都有非 env 的显式注入点，该「三选一」撤回，改为两条纪律——库内**禁止** `build_date_from_env`、**必须**显式 `build_date(SystemTime::now())`（默认值是 `UNIX_EPOCH`，忘写即把「`\today` 印 1970」变成默认行为）。
- **未做决策的小节（HL-4）**：PDF **加密**路径的 C 层 `getenv("SOURCE_DATE_EPOCH")` 无 API 可注入/屏蔽 ⇒ 可选「① 不支持加密 PDF 并报错/警告 ② 该路径回子进程 ③ 接受非确定性并登记」。**此项未定，不是结论。**

### X-5 补充登记：`latteset-tectonic` 生产路径里的 `std::fs`（2026-09-21 审计补）

**背景（审计发现文档与代码相反）**：上面那条边界写着「文件读写仍经 core 的 `FileSystem` trait」，但 `crates/latteset-tectonic/src/runner.rs` 的生产路径里有 **12 处**直接 `std::fs`。逐处核对之后的分类如下 —— **本登记把事实写进 ADR，而不是让文档继续说反话**：

| 位置（`runner.rs`） | 语义 | 为什么不能走 trait |
|---|---|---|
| `:216` `read_dir` / `:237` `read` | `seed_previous_intermediates`：预热上一轮的中间产物 | 该函数是**同步**的（且刻意"读盘在锁外做完再入库"），而 `FileSystem` 是 `async_trait` ⇒ 这里 await 不了 |
| `:444` `metadata` | 判断 `\bibdata` 引用的 `.bib` 是否变化 | 同上（同步签名） |
| `:717` `create_dir_all` | 建 format 缓存目录（**多层**） | trait 的 `create_dir` 是**单层**语义（㊺ 刻意如此：已存在要报 `AlreadyExists`） |
| `:801` `read_to_string` / `:822` `write` | bib 指纹缓存 | 同步路径 |
| `:904` `read_to_string` / `:983` `write` | `pages` 页哈希缓存 | 同步路径 |
| `:967` `write` + `:970` `remove_file` | 输出 PDF 的**原子替换**（写 `.tmp` → `rename`） | 同步 + 原子性：与子进程档 `infra/runner.rs` 同一口径 |
| `:1064` `create_dir_all` | 自建 `tmp/`（Tectonic 不会建 `-o` 目录） | 虽然在 async 函数里，但要的是**创建多层**语义 |

**边界因此重述为**（这才是代码的实际约束，也是后续改动的判据）：
1. X-5 覆盖的范围包括：**本 crate 的输出层**（写 PDF / 建 `tmp/` / 写缓存 / 预热中间产物）——它们与"文件系统实现"这件事无关，是"自驱引擎必须自己落盘"的必然结果；
2. **`IoProvider` 那条读写路径仍必须代理到 `FileSystem`**（引擎向我们要文件时不许直读盘）——这条没有被放宽；
3. 其它 crate 照旧：`src-tauri` 不出现 `std::fs`/`std::process`，`latteset-infra` 仍是默认依赖图里文件系统与进程的唯一落点；
4. **同步上下文是这条例外的根因**（`FileSystem` 只有 async 形态）。若将来出现第二个消费者需要"同步或建多层的文件操作"，正确做法是**给 trait 补方法**（如 `create_dir_all`）而不是继续扩散 `std::fs` —— 现在只有一个消费者，为它加 trait 方法不划算。


## 后果

**正向**：

- 拿到**编译中页事件**：自建输出层 + `XdvParser::parse`，粒度为 **≤16 KB 的字节块**（滞后 ≤ 一块，**尾页可能迟到最末**）——这是官方 CLI 与高层 `ProcessingSession` 都拿不到的能力（t5 §4.2；t3 §9.3bis）。
- 拿到 **I/O 级接管**与**产物在内存**：输入输出经我们的 `IoProvider`，中间产物落点由我们决定；J3（整份 XDV → 同进程内存 PDF）与 bundle/缓存离线隔离**已实测成立**（t5 §2.2/§3）。

**代价（如实记录，含未测项）**：

- **拖整条 C 链**：引引擎 crate ⇒ freetype2 / graphite2 / harfbuzz / ICU / fontconfig / libpng；其中 **graphite2 / ICU / freetype2 / fontconfig / libpng 永远走外部探测**（探测失败 = build script panic），harfbuzz 随 crates.io 发布版内含源码。**两种引入形态的 native 标记同为 21 个** ⇒ 不存在「更轻的引入方式」（t4 §3.1/§4）。
- **Windows 构建路线被限定**：只能走 `vcpkg + x64-windows-static-release + RUSTFLAGS=-Ctarget-feature=+crt-static`（官方口径），开发机/CI 需备 vcpkg（含 cmake / pkg-config / nasm）。
- **分发体积锚点**：官方 Windows/MSVC 0.17.0 **静态单文件 51,538,432 B（49.1 MB，无 DLL）**——这是「随包 exe」形态的数字；**库形态自身的体积增量 `[未测到]`**（"数十 MB"只是 `[推断]`）。
- **CI 代价**：稳态增量粗估 **+15–20 min/冷、+2–5 min/热**（`[推断]`，参照上游同构 job 19m05s，缓存命中）；**冷/热构建墙钟、峰值内存、体积增量三项均 `[未测到]`**（本机构建从未开始，补测入口见 `build-spike.md` §11）。
- **`default-members` 调整**：根 `Cargo.toml` 必须同步改，否则该 crate 被默认构建（本 ADR 已定为硬前置）。
- **自实现面上升**：format 生成、多趟收敛判定、产物落盘、SyncTeX 路径、bib 编排都由我们承担（即 `ProcessingSession` 内部 `driver.rs` 的那套逻辑）；与 ADR-0005「不重造引擎驱动」的取向冲突由本决策显式接受。
- **收益面仍未证实**：库形态对**击键路径**的延迟**无可证实改善**（PDF 后端腿 307 vs 279 ms）；常驻复用实测 −19%…−26%（PDF 腿口径，约 76–109 ms/次，折算单次暖编 6–9%）；**常驻 format 收益 `[未测到]`**（需 xetex 全管线）。⇒ 不得对外承诺「库形态更快」。
- **其余仍开放的风险**：缓存目录无进程间锁（同 pid 临时名冲突）；format 落点若写错会把 24 MB `.fmt` 扔进用户项目；取消语义退化（X-3）；上游 0.x API 变更须锁 `Cargo.lock`。

## 替代方案

- **路径 A（高层 `ProcessingSession`）——已评估、未选**。否决理由：① 它没有 `IoProvider` 注入入口，拿不到 I/O 级接管（且"注入 IoProvider 到 session"这一说法在 0.17 不成立）；② 它没有编译中的页事件；③ 其全管线（TeX 源码内存输入 → 内存输出）**未实测**。保留为**不批准时的退路**（见「决策」）。
- **维持形态 B（子进程）**——不采用，但**保留且不替换**：官方 MSVC 二进制只能当子进程用，且这是 TL-less 与分发的既成出路。库形态失败**不自动回退**（D1），回退是用户的显式选择。
- **把库形态代码直接放进 `crates/latteset-infra/`（方案 §3.2 候选③）**——否决：会让整仓默认构建永远需要 vcpkg / 原生链。
- **独立 workspace 成员但主 workspace 完全不依赖（候选②）**——否决：`src-tauri` 因此**没有任何装配通道**（本项目不引入运行时插件机制）。
- **不做库形态，只共享 bundle 与缓存（t3 §4.4 口径 c）**——零结构风险，但拿不到本 ADR「正向」一节的全部能力；不在本决策范围内，保留为纯分发优化选项。

- **状态**：已接受（2026-09-15；产品负责人批准路径 B，本文件为该批准的正式记录）；**2026-11 部分被 [ADR-0015](./0015-tectonic-only-embedded-engine.md) 取代**：「两形态可选」已删除——`tectonic-lib` feature、`default-members`、设置面形态选择均已移除；路径 B 与 X-5 例外继续有效。
- **影响**：新增 crate 与 `default-members` 改动；`src-tauri` 多一个默认关闭的 feature；CI 与构建环境要求上升（vcpkg）；既有子进程路径与 ADR-0005 的决策**均不改动**，库形态与子进程形态并存由设置面选择。
  > ⚠ 2026-11 更正：本条的「默认关闭的 feature」「两形态并存、设置面选择」已不成立——`latteset-tectonic` 现为 `src-tauri` / `latteset-server` 的**非可选**依赖，唯一形态为内嵌（ADR-0015 决策 2）。

## 补充：库形态是**正式的构建变体**，不是实验开关（2026-09-15）

> ⚠ 2026-11（ADR-0015）：本节所述「发布包两种形态都能选 / 设置面板可选 / `npm run lib:build` / CI `build-windows-tectonic-lib` 档」均已删除；内嵌形态为唯一形态。原文保留以示决策轨迹。

原「影响」一节只说了"多一个默认关闭的 feature"，容易被读成"藏在特性后面的实验通道"。实际定位：

- **开发默认构建不含它** —— 主产物保持零原生依赖、不需要 vcpkg。这条**不变**（否则整仓默认构建、含 Linux 上的 `check` 档，都会被迫装 C 链）。
- **发布构建含它** —— `npm run lib:build`（等价 `tauri build --features tectonic-lib`），CI 由按 tag/手动触发的 `build-windows-tectonic-lib` 档守着。**用户装到的包两种形态都能选**，设置面板里的「库内嵌」不是灰的。
- **构建前置有唯一落点** —— `scripts/with-tectonic-lib.ps1`：校验 vcpkg 与 triplet（缺项给可执行修复命令）→ 设环境变量 → 跑命令。此前这套环境散在文档与记忆里，缺一项的失败信息不指向环境（实测：`pkg-config` 缺失会以 `tectonic_bridge_png` 的构建错误出现）。
- **形态的默认值：已裁决 —— 保持「子进程」（2026-09-15，产品负责人）**。库形态**不跑外部进程** ⇒ biber / makeindex / glossaries 的文档在它下面会直接失败（检出即 `warn!`、`kind` 退回 `Quick`）。把默认切过去就等于让这类文档开箱即败；若要切，得先决定"检出外部工具时退回子进程"的语义 —— 而那与 D1「不静默回退」有张力。⇒ 现状：**编译进来的构建里两种形态都在，由用户在设置面选**（默认子进程）。

## 补充：库形态下「草稿」是判定结果，不是固定档（2026-09-15）

ADR-0005 与 ㉘ 把编辑触发定为 `Quick`（单趟、目录/引用落后一趟），再由前端停手 2 s 补一次 `Full` 收敛。**这条产品语义只对子进程档成立**：库形态的 runner 手里有重跑循环与中间产物指纹（`.aux`/`.toc`/`.bbl` 摘要），"这一趟落没落后"因此是**可判定**的。

- **决策**：编辑触发的请求在库形态下同样跑重跑循环（含 bib 趟）；**预算内**（3 趟 ∧ 第 1 趟 <1 s ∧ 累计 <2 s，末值与前端 `DELAY_MS` 同值）收敛就按**实际**结果报 `Full` ⇒ 前端 `draft=false`：不亮「引用待更新」，空闲收敛也不会再排一次。预算用尽、或文档要库形态跑不了的外部工具时，停在草稿态 —— **行为与 ㉘ 原样一致**。
- **依据（release 实测，§6.5）**：28 页带 bib 夹具已收敛 **1 趟 475–487 ms 报 `Full`**、真实改动 **2 趟 1115 ms 报 `Full`**；旧路径到正确结果 ≈475 + 2000 + 1115 ms。125 页 / 462 KB 夹具真实改动超闸门 ⇒ **1 趟 1847 ms 报 `Quick`**（退化档，与旧行为一致）。
- **影响**：子进程档与 `CompileKind` 的既有语义**不改**（`Quick` 仍然是"编辑触发"这个请求强度）；变的是库形态**如何上报实际做到的强度** —— 这正是 V-04「按实际做到的事报」的延伸。前端不需要改：`draft` 本来就取终态的 `outcome.kind`（`scheduler/actor.rs`），空闲收敛本来就只看 `draft`。
- **代价与已知边界**：阈值按**发布档**标定（`dev` profile 的 C 引擎按 `-O0` 编译，同一趟慢 ≈4.6×）⇒ `tauri dev` 下会更早退化成旧行为；阈值是否按机器自适应**未测**。
