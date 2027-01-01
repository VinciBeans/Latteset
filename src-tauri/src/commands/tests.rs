//! commands 单元测试（模块拆分：自 commands.rs 外移 `mod tests`，行为等价）。
//!
//! 与 `scan/tests.rs` 等先例一致：子模块顶层 `use super::*` 即可访问 commands 的私有项。
    use super::*;

    fn project(root: &str, root_file: Option<&str>) -> ProjectState {
        ProjectState {
            root: PathBuf::from(root),
            root_file: root_file.map(PathBuf::from),
        }
    }

    /// 便捷包装：`(root, root_file)` → PDF 路径。逻辑本体在 core（与 headless CLI/MCP 共用）。
    fn pdf_path_for_root(p: &ProjectState) -> PathBuf {
        latteset_core::synctex::pdf_path_for_root(&p.root, p.root_file.as_deref())
    }

    #[test]
    fn pdf_path_uses_root_stem_at_project_root() {
        assert_eq!(
            pdf_path_for_root(&project(r"C:\proj", Some(r"C:\proj\main.tex"))),
            PathBuf::from(r"C:\proj\main.pdf")
        );
    }

    #[test]
    fn pdf_path_falls_back_to_main_when_no_root() {
        assert_eq!(
            pdf_path_for_root(&project(r"C:\proj", None)),
            PathBuf::from(r"C:\proj\main.pdf")
        );
    }

    #[test]
    fn pdf_path_flattens_nested_root_to_project_root() {
        // 产物约定：PDF 打到项目根（design.md）。嵌套根文件（css/thesis.tex）也平铺到项目根。
        assert_eq!(
            pdf_path_for_root(&project(r"C:\proj", Some(r"C:\proj\css\thesis.tex"))),
            PathBuf::from(r"C:\proj\thesis.pdf")
        );
    }

    #[test]
    fn pdf_path_keeps_chinese_stem() {
        // 中文根文件 → 产物名沿用中文 stem（与 runner 的 pdf_dst 计算必须一致，否则预览找不到文件）
        assert_eq!(
            pdf_path_for_root(&project(
                r"E:\项目\中文测试工程",
                Some(r"E:\项目\中文测试工程\中文主文件.tex")
            )),
            PathBuf::from(r"E:\项目\中文测试工程\中文主文件.pdf")
        );
        // 中文子目录下的根文件同样平铺到项目根
        assert_eq!(
            pdf_path_for_root(&project(
                r"E:\项目\中文测试工程",
                Some(r"E:\项目\中文测试工程\章节\第一章.tex")
            )),
            PathBuf::from(r"E:\项目\中文测试工程\第一章.pdf")
        );
    }

    /// 许可材料入口只接受两个固定 kind，且**不接受前端给路径**（未知 kind 显式 Invalid）。
    #[test]
    fn license_target_maps_known_kinds_only() {
        let root = Path::new(r"C:\app\licenses");
        assert_eq!(
            license_target(root, "notices").unwrap().0,
            root.join("THIRD-PARTY-NOTICES.md")
        );
        assert_eq!(
            license_target(root, "sources").unwrap().0,
            root.join("sources")
        );
        for kind in ["", "notices.md", r"C:\app\licenses\sources", "../sources"] {
            let err = license_target(root, kind).unwrap_err();
            assert!(
                matches!(err, CmdError::Invalid(_)),
                "未知 kind 必须是 Invalid（拒绝任意路径），实际：{err:?}"
            );
        }
    }
