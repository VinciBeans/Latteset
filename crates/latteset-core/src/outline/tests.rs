//! outline 测试（模块拆分：自 outline.rs 逐字外移；仍是 `outline::tests` 子模块，`use super::*` 不变）。

    use super::*;
    use crate::testutil::{block_on, FakeFS};

    // ------------------------------------------------ strip_tex_comment（对拍 texParse.spec.ts 全部用例）

    #[test]
    fn strip_comment_basic() {
        assert_eq!(strip_tex_comment(r"\begin{eq} % 注释"), r"\begin{eq} ");
        assert_eq!(strip_tex_comment(r"\section{A}%x"), r"\section{A}");
        assert_eq!(strip_tex_comment(r" % \begin{Y}"), " ");
        assert_eq!(strip_tex_comment(r"\%\section{X}"), r"\%\section{X}");
        // C5：a\\%b（% 前 2 个反斜杠=偶数 → 注释）→ 截断到 a\\
        assert_eq!(strip_tex_comment("a\\\\%b"), "a\\\\");
    }

    #[test]
    fn strip_verb_spans() {
        // \verb|%| 是字面量，其 % 不应被当注释；\section{X} 在其后保留
        assert_eq!(strip_tex_comment(r"\verb|%|\section{X}"), r"\section{X}");
        // \verb|...| 内 `\begin{Y}` 是字面量，把跨度剥掉
        assert_eq!(
            strip_tex_comment(r"\begin{X} \verb|\begin{Y}| \end{X}"),
            r"\begin{X}  \end{X}"
        );
        // 非贪婪到首个闭合定界符
        assert_eq!(strip_tex_comment(r"\verb|a|b"), "b");
        // 相邻两个 \verb 各自剥离
        assert_eq!(strip_tex_comment(r"\verb|a|\verb|b|"), "");
        // 未闭合（且无后续合法 \verb）→ 原样保留
        assert_eq!(strip_tex_comment(r"\verb|a"), r"\verb|a");
        // 先 `\verb*` 贪婪尝试：\verb*|x| 整段剥离
        assert_eq!(strip_tex_comment(r"\verb*|x|"), "");
        // 回退语义：`*` 当定界符（\verb*a* = * 字面量内容 a）
        assert_eq!(strip_tex_comment(r"\verb*a*"), "");
        // `*` 后接字母 → 两种尝试都失败 → 原样
        assert_eq!(strip_tex_comment(r"\verb*ab"), r"\verb*ab");
        // `\\verb|x|` 命中的是第二个反斜杠（JS 逐位置匹配），剩一个 `\`
        assert_eq!(strip_tex_comment(r"\\verb|x|"), r"\");
        // 未闭合的内层 \verb 被外层跨度吞掉（与 JS replace 一致）
        assert_eq!(strip_tex_comment(r"x\verb|a \verb|b|"), "xb|");
    }

    // ------------------------------------------------ normalize_path（对拍 project.spec.ts 用例）

    #[test]
    fn normalize_path_cases() {
        assert_eq!(
            normalize_path("E:/Works/tex-presso/test_file/projects/multifile/./main.tex"),
            "E:/Works/tex-presso/test_file/projects/multifile/main.tex"
        );
        assert_eq!(
            normalize_path("E:/Works/tex-presso/test_file/projects/multifile/main.tex"),
            "E:/Works/tex-presso/test_file/projects/multifile/main.tex"
        );
        assert_eq!(
            normalize_path("/home/u/proj/a/../chapters/./b.tex"),
            "/home/u/proj/chapters/b.tex"
        );
        assert_eq!(normalize_path("./main.tex"), "main.tex");
        assert_eq!(normalize_path("/home/u/proj/main.tex"), "/home/u/proj/main.tex");
        // 相对路径的开头 `..` 保留；越界 `..` 在绝对路径下丢弃
        assert_eq!(normalize_path("a/../.."), "..");
        assert_eq!(normalize_path("/a/../.."), "/");
        assert_eq!(normalize_path("E:/proj/../x.tex"), "E:/x.tex");
        // 盘符段不因 `..` 弹出（等效 JS：prev 盘符不 pop、置空丢弃）
        assert_eq!(normalize_path("E:/proj/C:/x.tex"), "E:/proj/C:/x.tex");
        // 反斜杠不转换（旧实现语义）
        assert_eq!(normalize_path(r"E:\proj\main.tex"), r"E:\proj\main.tex");
    }

    // ------------------------------------------------ resolve_include

    #[test]
    fn resolve_include_priority_and_ext() {
        // 根相对优先；当前文件目录候选与此重合 → 去重
        assert_eq!(
            resolve_include("chapters/intro", "E:/proj/main.tex", "E:/proj"),
            vec!["E:/proj/chapters/intro.tex"]
        );
        // 子目录回退（根相对失败的写法）→ 两条候选
        assert_eq!(
            resolve_include("b/../a", "E:/proj/sub/c.tex", "E:/proj"),
            vec!["E:/proj/a.tex", "E:/proj/sub/a.tex"]
        );
        // 无扩展名补 .tex；已有扩展（含大写）不补；文件目录候选不重合
        assert_eq!(
            resolve_include("chapters/intro", "m.tex", "E:/p"),
            vec!["E:/p/chapters/intro.tex", "m.tex/chapters/intro.tex"]
        );
        assert_eq!(
            resolve_include("a.TEX", "m.tex", "E:/p"),
            vec!["E:/p/a.TEX", "m.tex/a.TEX"]
        );
        // 反斜杠参数与 `./` 前缀归一
        assert_eq!(
            resolve_include(r".\chapters\a", "m.tex", "E:/p"),
            vec!["E:/p/chapters/a.tex", "m.tex/chapters/a.tex"]
        );
        // 未扩展名的目录名带点：仅最后一段判定
        assert_eq!(
            resolve_include("dir.name/x", "m.tex", "E:/p"),
            vec!["E:/p/dir.name/x.tex", "m.tex/dir.name/x.tex"]
        );
        // 空参数 → 补 .tex 的退化处理（与旧实现一致）
        assert_eq!(resolve_include("", "m.tex", "E:/p"), vec!["E:/p/.tex", "m.tex/.tex"]);
    }

    // ------------------------------------------------ build_tree

    #[test]
    fn build_tree_nesting_and_pop() {
        let flat = vec![
            item("ch1", 1, 1, "第一章"),
            item("ch1", 2, 9, "第一节"),
            item("ch1", 3, 20, "一小节"),
            item("ch1", 2, 30, "第二节"),
            item("ch2", 0, 1, "部"),
            item("ch2", 1, 5, "章下"),
        ];
        let tree = build_tree(&flat);
        assert_eq!(tree.len(), 2);
        let root = &tree[1]; // 部
        assert_eq!(root.level, 0);
        assert_eq!(root.title, "部");
        assert_eq!(root.children.len(), 1);
        assert_eq!(root.children[0].title, "章下");
        // 第一节 → 一小节 → 第二节（same level pop）
        let ch = &tree[0];
        assert_eq!(ch.children.len(), 2);
        assert_eq!(ch.children[0].children[0].title, "一小节");
        // 空标题跳过 + fileBase
        let mut flat2 = flat.clone();
        flat2.push(item("ch1", 2, 99, ""));
        let tree2 = build_tree(&flat2);
        assert_eq!(tree2.len(), 2);
        assert_eq!(tree2[0].file_base, "ch1");
    }

    fn item(file: &str, level: u32, line: u32, title: &str) -> OutlineItem {
        OutlineItem {
            level,
            title: title.to_string(),
            file: file.to_string(),
            line,
        }
    }

    // ------------------------------------------------ load（FakeFS 全链路）

    /// 与 `test_file/projects/multifile/` 同构的固定样张（自包含，不依赖外部文件）：
    /// main.tex 组织 3 章 + part + 2 章，含 \verb 字面量、注释、verbatim 环境等边界。
    const MAIN: &str = r"\documentclass{ctexbook}
\begin{document}
% 注释 % \section{隐藏}
\include{chapters/intro}
\include{chapters/math}
\include{chapters/tables}
\part{总结与附录}
\include{sections/conclusion}
\appendix
\include{sections/appendix}
\end{document}
";
    const INTRO: &str = r"\chapter{引言}
\label{ch:intro}
\section{项目概述}
正文 % \section{行内注释伪项}
\section{结构说明}
";
    const MATH: &str = r"\chapter{数学}
\section{公式}
代码 \verb|\begin{document}| 与 \verb|%|。
\begin{verbatim}
\section{verbatim 内伪项}
\end{verbatim}
\section{matrix 与求和}
";

    fn multifile_fixture() -> FakeFS {
        let mut fs = FakeFS::new();
        fs.put_file("proj/main.tex", MAIN);
        fs.put_file("proj/chapters/intro.tex", INTRO);
        fs.put_file("proj/chapters/math.tex", MATH);
        fs.put_file("proj/chapters/tables.tex", "\\chapter{表格}\n\\section{编译引擎对比}\n\\section{列表与文本}\n");
        fs.put_file("proj/sections/conclusion.tex", "\\chapter{结论}\n\\section{展望}\n");
        fs.put_file("proj/sections/appendix.tex", "\\chapter{附录}\n\\section{宏包清单}\n\\section{引擎选择}\n");
        fs
    }

    fn ctx<'a>(root: &'a Path, root_file: Option<&'a Path>, buffers: &'a HashMap<String, String>) -> OutlineContext<'a> {
        OutlineContext {
            root,
            root_file,
            buffers,
            fallback_files: None,
        }
    }

    #[test]
    fn load_multifile_full_tree() {
        let fs = multifile_fixture();
        let no_buffers = HashMap::new();
        let tree = block_on(load(
            &ctx(Path::new("proj"), Some(Path::new("proj/main.tex")), &no_buffers),
            &fs,
        ));
        // 章×3 + 部 在根层：引言/数学/表格/部
        let titles: Vec<&str> = tree.iter().map(|n| n.title.as_str()).collect();
        assert_eq!(titles, vec!["引言", "数学", "表格", "总结与附录"]);
        // 部 → 结论 → 展望；附录 → 2 节
        let part = &tree[3];
        assert_eq!(part.children.len(), 2);
        assert_eq!(part.children[0].title, "结论");
        assert_eq!(part.children[0].children[0].title, "展望");
        assert_eq!(part.children[1].title, "附录");
        assert_eq!(part.children[1].children.len(), 2);
        // 数学：\verb 字面量与 verbatim 环境不产生伪项
        assert_eq!(tree[1].children[0].title, "公式");
        assert_eq!(tree[1].children[1].title, "matrix 与求和");
        // 行号 1-based；file 为归一化路径
        assert_eq!(tree[0].line, 1);
        assert_eq!(tree[0].file, "proj/chapters/intro.tex");
        // 注释里的 \section 不产生伪项（intro 只有 2 节）
        assert_eq!(tree[0].children.len(), 2);
        // 部在 main.tex 第 7 行
        assert_eq!(part.line, 7);
    }

    #[test]
    fn load_buffer_first_and_disk_fallback() {
        let mut fs = multifile_fixture();
        fs.put_file("proj/chapters/intro.tex", "\\chapter{磁盘旧标题}\n");
        let mut buffers = HashMap::new();
        buffers.insert("proj/chapters/intro.tex".to_string(), "\\chapter{缓冲新标题}\n".to_string());
        let tree = block_on(load(
            &ctx(Path::new("proj"), Some(Path::new("proj/main.tex")), &buffers),
            &fs,
        ));
        assert_eq!(tree[0].title, "缓冲新标题");
    }

    #[test]
    fn load_handles_cycle_and_missing_target() {
        let mut fs = FakeFS::new();
        fs.put_file("proj/a.tex", "\\section{A}\n\\input{b}\n");
        fs.put_file("proj/b.tex", "\\section{B}\n\\input{a}\n\\input{ghost}\n");
        let no_buffers = HashMap::new();
        let tree = block_on(load(
            &ctx(Path::new("proj"), Some(Path::new("proj/a.tex")), &no_buffers),
            &fs,
        ));
        let titles: Vec<&str> = tree.iter().map(|n| n.title.as_str()).collect();
        assert_eq!(titles, vec!["A", "B"]); // 防环不重复；缺失目标静默跳过
    }

    #[test]
    fn load_out_of_root_include_is_skipped() {
        let mut fs = FakeFS::new();
        fs.put_file("proj/main.tex", "\\input{../outside}\n\\section{OK}\n");
        fs.put_file("outside.tex", "\\section{外部}\n"); // 若读集不守边界会被包含
        let no_buffers = HashMap::new();
        let tree = block_on(load(
            &ctx(Path::new("proj"), Some(Path::new("proj/main.tex")), &no_buffers),
            &fs,
        ));
        assert_eq!(tree.len(), 1);
        assert_eq!(tree[0].title, "OK");
    }

    #[test]
    fn load_fallback_files_no_root_file() {
        let mut fs = FakeFS::new();
        fs.put_file("proj/b.tex", "\\subsection{B1}\n");
        fs.put_file("proj/a.tex", "\\section{A1}\n\\input{b}\n");
        let files = vec![PathBuf::from("proj/a.tex"), PathBuf::from("proj/b.tex")]; // 前端已排序
        let no_buffers = HashMap::new();
        let ctx_ = OutlineContext {
            root: Path::new("proj"),
            root_file: None,
            buffers: &no_buffers,
            fallback_files: Some(&files),
        };
        let tree = block_on(load(&ctx_, &fs));
        // a.tex 先解析：A1 下递归 b（visited 后 fallback 不再二次解析）
        assert_eq!(tree.len(), 1);
        assert_eq!(tree[0].title, "A1");
        assert_eq!(tree[0].children[0].title, "B1");
    }

    #[test]
    fn load_auto_scan_when_no_fallback() {
        // CLI/MCP 复用路径：fallback_files=None → collect_tex_files（tmp/ 与隐藏项排除）
        let mut fs = FakeFS::new();
        fs.put_file("proj/z.tex", "\\section{Z}\n");
        fs.put_file("proj/a.tex", "\\section{A}\n");
        fs.put_file("proj/tmp/x.tex", "\\section{tmp 不应出现}\n");
        let no_buffers = HashMap::new();
        let ctx_ = OutlineContext {
            root: Path::new("proj"),
            root_file: None,
            buffers: &no_buffers,
            fallback_files: None,
        };
        let tree = block_on(load(&ctx_, &fs));
        let titles: Vec<&str> = tree.iter().map(|n| n.title.as_str()).collect();
        assert_eq!(titles, vec!["A", "Z"]); // 收集排序（a < z）
    }

    // ------------------------------------------------ load_cached（增量，⑦a）

    /// 增量输入的简写（一次性语义：open_paths=None → 不淘汰缓冲）。
    fn input<'a>(
        root: &'a Path,
        root_file: Option<&'a Path>,
        changed: &'a HashMap<String, String>,
        open: Option<&'a [String]>,
    ) -> OutlineInput<'a> {
        OutlineInput {
            root,
            root_file,
            changed_buffers: changed,
            open_paths: open,
            fallback_files: None,
        }
    }

    fn titles_of(tree: &[OutlineNode]) -> Vec<String> {
        tree.iter().map(|n| n.title.clone()).collect()
    }

    /// 增量与全量**结果逐项相同**（磁盘路径 + 缓冲路径各一轮），且未变化文件不重扫。
    #[test]
    fn cached_matches_full_load_and_reuses_unchanged_files() {
        let mut fs = multifile_fixture();
        let root = Path::new("proj");
        let root_file = Some(Path::new("proj/main.tex"));
        let no_buffers = HashMap::new();
        let mut cache = OutlineCache::new();

        // 第一次：全部重扫（6 个文件）
        let first = block_on(load_cached(&input(root, root_file, &no_buffers, None), &mut cache, &fs));
        assert_eq!(first, block_on(load(&ctx(root, root_file, &no_buffers), &fs)));
        assert_eq!(cache.last_stats(), (6, 0));
        assert_eq!(cache.cached_files(), 6);

        // 第二次（磁盘内容未变）：0 次重扫、6 次复用，结果相同
        let second = block_on(load_cached(&input(root, root_file, &no_buffers, None), &mut cache, &fs));
        assert_eq!(second, first);
        assert_eq!(cache.last_stats(), (0, 6));

        // 改一个磁盘文件：只重扫那一个（其余复用），结果 = 全量
        fs.put_file("proj/chapters/math.tex", "\\chapter{数学改}\n\\section{新节}\n");
        let third = block_on(load_cached(&input(root, root_file, &no_buffers, None), &mut cache, &fs));
        assert_eq!(third, block_on(load(&ctx(root, root_file, &no_buffers), &fs)));
        assert_eq!(cache.last_stats(), (1, 5));
        assert_eq!(titles_of(&third), vec!["引言", "数学改", "表格", "总结与附录"]);

        // 缓冲优先：未落盘的编辑也反映（缓冲变化 → 该文件重扫）
        let mut changed = HashMap::new();
        changed.insert(
            "proj/chapters/math.tex".to_string(),
            "\\chapter{缓冲标题}\n\\section{缓冲节}\n".to_string(),
        );
        let open = vec!["proj/chapters/math.tex".to_string()];
        let fourth = block_on(load_cached(
            &input(root, root_file, &changed, Some(&open)),
            &mut cache,
            &fs,
        ));
        assert_eq!(cache.last_stats(), (1, 5));
        assert_eq!(titles_of(&fourth), vec!["引言", "缓冲标题", "表格", "总结与附录"]);
    }

    /// 只上报**变更过的**缓冲 + open_paths 淘汰：未变更的打开文件仍用缓存里的缓冲内容
    /// （不得回落到磁盘——那样会丢掉未落盘的编辑）。
    #[test]
    fn cached_delta_buffers_stay_ahead_of_disk() {
        let fs = multifile_fixture(); // 磁盘上是"数学"
        let root = Path::new("proj");
        let root_file = Some(Path::new("proj/main.tex"));
        let mut cache = OutlineCache::new();

        // 第一次：只报 intro（dirty，磁盘上还没有的新标题）
        let mut first_changed = HashMap::new();
        first_changed.insert("proj/chapters/intro.tex".to_string(), "\\chapter{未落盘新标题}\n".to_string());
        let open = vec![
            "proj/chapters/intro.tex".to_string(),
            "proj/chapters/math.tex".to_string(),
        ];
        let tree = block_on(load_cached(
            &input(root, root_file, &first_changed, Some(&open)),
            &mut cache,
            &fs,
        ));
        assert_eq!(titles_of(&tree), vec!["未落盘新标题", "数学", "表格", "总结与附录"]);

        // 第二次：什么都没变（changed 空，open 不变）→ 仍用缓存缓冲，**不回落到磁盘**
        let empty = HashMap::new();
        let tree2 = block_on(load_cached(&input(root, root_file, &empty, Some(&open)), &mut cache, &fs));
        assert_eq!(tree2, tree);
        assert_eq!(cache.last_stats(), (0, 6));
    }

    /// 关闭标签 → 该缓冲淘汰，回到读盘；项目根变化 → 缓存整体作废。
    #[test]
    fn cached_evicts_on_tab_close_and_root_change() {
        let fs = multifile_fixture();
        let root = Path::new("proj");
        let root_file = Some(Path::new("proj/main.tex"));
        let mut cache = OutlineCache::new();

        let mut changed = HashMap::new();
        changed.insert("proj/chapters/intro.tex".to_string(), "\\chapter{未落盘新标题}\n".to_string());
        let open_both = vec![
            "proj/chapters/intro.tex".to_string(),
            "proj/chapters/math.tex".to_string(),
        ];
        let tree = block_on(load_cached(
            &input(root, root_file, &changed, Some(&open_both)),
            &mut cache,
            &fs,
        ));
        assert_eq!(titles_of(&tree)[0], "未落盘新标题");

        // 关掉 intro 标签（open 里只剩 math），且不再上报它的缓冲 → 回落到磁盘内容
        let open_math = vec!["proj/chapters/math.tex".to_string()];
        let empty = HashMap::new();
        let tree2 = block_on(load_cached(
            &input(root, root_file, &empty, Some(&open_math)),
            &mut cache,
            &fs,
        ));
        assert_eq!(titles_of(&tree2)[0], "引言"); // 磁盘上的旧标题
        // 关掉的文件同时从扫描缓存淘汰（下一轮不再复用）
        assert_eq!(cache.cached_files(), 6);

        // 项目根变化 → 整体作废
        let other = Path::new("other");
        let tree3 = block_on(load_cached(&input(other, root_file, &empty, None), &mut cache, &fs));
        assert!(tree3.is_empty()); // other/ 下没有该文件（读集校验也拒绝）
        assert_eq!(cache.cached_files(), 0);
        assert_eq!(cache.last_stats(), (0, 0));
    }

    /// 入口路径归一：`root_file` 用反斜杠拼写、include 候选用正斜杠拼写时，同一文件只解析一次
    /// （否则 visited 去重失效 → 大纲出现重复项，缓存也会存两份）。
    #[test]
    fn entry_path_normalized_so_same_file_is_visited_once() {
        let mut fs = FakeFS::new();
        fs.put_file("proj/main.tex", "\\section{Root}\n\\input{main}\n");
        let root = Path::new(r"proj");
        let root_file = Some(Path::new(r"proj\main.tex")); // 反斜杠拼写（Windows 后端路径形态）
        let no_buffers = HashMap::new();
        let mut cache = OutlineCache::new();
        let tree = block_on(load_cached(&input(root, root_file, &no_buffers, None), &mut cache, &fs));
        assert_eq!(titles_of(&tree), vec!["Root"]); // 只出现一次
        assert_eq!(tree[0].file, "proj/main.tex"); // 归一化输出（DTO 契约）
        assert_eq!(cache.cached_files(), 1);
    }

    /// 删除/取消引用的文件不再留在缓存里（缓存不随时间膨胀）。
    #[test]
    fn cached_drops_files_that_leave_the_graph() {
        let mut fs = FakeFS::new();
        fs.put_file("proj/main.tex", "\\section{Root}\n\\input{a}\n");
        fs.put_file("proj/a.tex", "\\section{A}\n");
        let root = Path::new("proj");
        let root_file = Some(Path::new("proj/main.tex"));
        let no_buffers = HashMap::new();
        let mut cache = OutlineCache::new();
        let tree = block_on(load_cached(&input(root, root_file, &no_buffers, None), &mut cache, &fs));
        assert_eq!(titles_of(&tree), vec!["Root", "A"]);
        assert_eq!(cache.cached_files(), 2);

        // 去掉 \input{a} → 下一轮只剩 main.tex 在缓存
        fs.put_file("proj/main.tex", "\\section{Root}\n");
        let tree2 = block_on(load_cached(&input(root, root_file, &no_buffers, None), &mut cache, &fs));
        assert_eq!(titles_of(&tree2), vec!["Root"]);
        assert_eq!(cache.cached_files(), 1);
    }
