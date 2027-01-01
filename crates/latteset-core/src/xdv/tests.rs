//! XDV 字节流解析与页表单元测试（模块拆分：自 xdv.rs 逐字外移，仍为 xdv 子模块故 `use super::*` 不变）。

    use super::*;

    /// 最小 XDV：`pre` + `n` 页（每页 `bop`+44B 计数器/prev+1B 页体+`eop`）+ `post`+`post_post`。
    /// 与 `latteset-tectonic` 的测试夹具同构（那边也有一份 `tiny_xdv`）。
    fn tiny_xdv(pages: usize) -> Vec<u8> {
        let mut v = pre_bytes();
        for i in 0..pages {
            v.push(BOP);
            v.extend_from_slice(&[0u8; 44]);
            v.push(i as u8);
            v.push(EOP);
        }
        v.push(POST);
        v.extend_from_slice(&[0u8; 28]);
        v.push(POST_POST);
        v.extend_from_slice(&[0u8; 4]);
        v.push(XDV_ID);
        v.extend_from_slice(&[0xdf; 4]);
        v
    }

    /// `pre`：opcode + version(1) + num/den/mag(各 4) + k(1) + comment。
    fn pre_bytes() -> Vec<u8> {
        let mut v = vec![247u8, 7];
        v.extend_from_slice(&[0, 0, 0, 1]); // num
        v.extend_from_slice(&[0, 0, 0, 1]); // den
        v.extend_from_slice(&[0, 0, 3, 232]); // mag = 1000
        v.push(0); // k = 0（无注释）
        v
    }

    /// 一条 `fnt_def1`（opcode 243）：fontnum(1) + checksum/scale/design(各 4) + area/name 长度 + 两串。
    fn fnt_def1(fontnum: u8) -> Vec<u8> {
        let mut v = vec![243u8, fontnum];
        v.extend_from_slice(&[0u8; 12]);
        v.push(0); // area 长度
        v.push(1); // name 长度
        v.push(b'x');
        v
    }

    /// 页走查：前 N 页完整、末页截断 ⇒ 只数完整页（与 `page_hashes` 同一条规则）。
    #[test]
    fn complete_pages_counts_only_finished_pages() {
        let full = tiny_xdv(3);
        let spans = complete_pages(&full);
        assert_eq!(spans.len(), 3);
        // 砍掉**第 3 页的 eop**（不是文件尾的填充）⇒ 只剩 2 页完整
        let truncated = &full[..spans[2].end - 1];
        let kept = complete_pages(truncated);
        assert_eq!(kept.len(), 2, "eop 缺失的页不算完整页");
        assert!(kept[1].bop >= kept[0].end, "页边界单调");
    }

    /// `page_hashes` 与 `complete_pages` 必须认同同一批页（重构后不许漂移）。
    #[test]
    fn page_hashes_and_complete_pages_agree() {
        let full = tiny_xdv(4);
        assert_eq!(page_hashes(&full).len(), complete_pages(&full).len());
        let truncated = &full[..full.len() - 2];
        assert_eq!(page_hashes(truncated).len(), complete_pages(truncated).len());
    }

    /// 合成：产出以 `pre` 开头、以 `post_post` 收尾，页数正确，`last_bop` 指向最后一页。
    #[test]
    fn synthesized_prefix_is_a_well_formed_xdv() {
        let prefix = tiny_xdv(2);
        let out = synthesize_postamble(&prefix).expect("两页完整 ⇒ 应能合成");
        assert_eq!(out.pages, 2);
        assert_eq!(out.bytes[0], 247, "仍以 pre 开头");
        assert_eq!(out.bytes.len() % 4, 0, "尾部补齐到 4 字节对齐");

        // 找到我们写的 post：在最后一页 eop 之后
        let spans = complete_pages(&out.bytes);
        assert_eq!(spans.len(), 2, "合成件自身必须仍解析出 2 页");
        let post_at = spans.last().unwrap().end;
        assert_eq!(out.bytes[post_at], POST);
        let last_bop = i32::from_be_bytes(out.bytes[post_at + 1..post_at + 5].try_into().unwrap());
        assert_eq!(last_bop as usize, spans.last().unwrap().bop, "last_bop 指向最后一页");
        let t = i16::from_be_bytes(out.bytes[post_at + 27..post_at + 29].try_into().unwrap());
        assert_eq!(t, 2, "t = 页数");
        // num/den/mag 从 pre 抄
        assert_eq!(&out.bytes[post_at + 5..post_at + 9], &[0, 0, 0, 1]);
        assert_eq!(&out.bytes[post_at + 13..post_at + 17], &[0, 0, 3, 232]);

        // post_post：指针必须指回 post
        let pp_at = out.bytes.len() - 1 - trailing_df(&out.bytes);
        let pp = out.bytes.iter().rposition(|b| *b == POST_POST).expect("应有 post_post");
        assert_eq!(pp, pp_at - 5, "post_post 在补齐之前");
        let back = i32::from_be_bytes(out.bytes[pp + 1..pp + 5].try_into().unwrap());
        assert_eq!(back as usize, post_at, "回指指针必须指向 post");
        assert_eq!(out.bytes[pp + 5], XDV_ID, "id 是 1 字节");
    }

    /// 尾部 0xDF 的个数（用于反推 post_post 的位置）。
    fn trailing_df(bytes: &[u8]) -> usize {
        bytes.iter().rev().take_while(|b| **b == 0xdf).count()
    }

    /// 字体定义要**原样搬到 post 头之后**（两类都收）：漏掉就会被 xdvipdfmx 判
    /// "选了未定义的字体"。
    #[test]
    fn font_definitions_are_carried_after_the_post_header() {
        let mut prefix = pre_bytes();
        prefix.push(BOP);
        prefix.extend_from_slice(&[0u8; 44]);
        // 字体定义**在页内**（真实布局：XeTeX 首次用到该字体时才写，那时已经在页里了）
        prefix.extend_from_slice(&fnt_def1(3));
        prefix.push(9); // 一点页体
        prefix.push(EOP);

        let spans_in = complete_pages(&prefix);
        assert_eq!(spans_in.len(), 1, "夹具本身应解析出 1 页（否则测的不是合成）");
        let out = synthesize_postamble(&prefix).expect("有一页完整页");
        let spans = complete_pages(&out.bytes);
        let post_at = spans.last().unwrap().end;
        assert_eq!(out.bytes[post_at], POST);
        // post 头之后紧跟的就是那条字体定义（同一串字节）
        let def = fnt_def1(3);
        assert_eq!(&out.bytes[post_at + POST_LEN..post_at + POST_LEN + def.len()], &def[..]);

        // ⚠ **回指指针必须指 post 头本身**，不是"post + 字体字节"。
        // 这条断言是回归守卫：夹具里**必须有字体定义**（font_bytes > 0），否则两条写法等价、
        // 测试抓不到——实测就是这么漏过去的（真机上 xdvipdfmx 报
        // `Something is wrong. Are you sure this is a DVI file?`）。
        assert!(def.len() > 0, "夹具必须带字体定义，否则这条断言没有区分力");
        let pp = out.bytes.iter().rposition(|b| *b == POST_POST).expect("应有 post_post");
        let back = i32::from_be_bytes(out.bytes[pp + 1..pp + 5].try_into().unwrap());
        assert_eq!(back as usize, post_at, "回指指针要指到 post 头（踩过的坑）");
        assert_eq!(out.bytes[back as usize], POST, "指针必须落在一个 post 指令上");
    }

    /// 没有 `pre`、或一页完整页都没有 ⇒ `None`（调用方据此保持"无法判定"，不造空 PDF）。
    #[test]
    fn synthesis_refuses_prefixes_without_pre_or_without_pages() {
        assert!(synthesize_postamble(&[]).is_none());
        assert!(synthesize_postamble(&[BOP]).is_none());
        // 有 pre 但没有完整页
        assert!(synthesize_postamble(&pre_bytes()).is_none());
        // 有 pre + 半页
        let mut half = pre_bytes();
        half.push(BOP);
        half.extend_from_slice(&[0u8; 44]);
        assert!(synthesize_postamble(&half).is_none());
    }

    /// 已经带 postamble 的完整文件再合成一次：仍能解析出同样的页数（幂等到"页"这一层）。
    #[test]
    fn synthesis_on_a_complete_file_keeps_page_count() {
        let full = tiny_xdv(3);
        let out = synthesize_postamble(&full).expect("完整文件也应能合成");
        assert_eq!(out.pages, 3);
        assert_eq!(page_hashes(&out.bytes).len(), 3);
    }

    /// 页哈希缓存往返：`format_pages_cache` → `parse_pages_cache` 必须无损。
    #[test]
    fn pages_cache_round_trips() {
        let hashes = vec![0u64, 1, 0xdead_beef, u64::MAX];
        let text = format_pages_cache(&hashes).expect("非空表要给文本");
        assert!(text.starts_with(PAGES_CACHE_VERSION), "首行必须是口径标记：{text}");
        assert_eq!(parse_pages_cache(&text), Some(hashes));
    }

    /// 空表**不写**缓存：否则下一轮会把"无法判定"当成"零页"。
    #[test]
    fn empty_hashes_are_not_cached() {
        assert_eq!(format_pages_cache(&[]), None);
    }

    /// 口径不符 / 损坏 / 空 ⇒ `None` = 无法判定（保守：不做任何"跳过"优化）。
    #[test]
    fn legacy_or_broken_cache_is_rejected() {
        // 2026-09 之前的 raw 缓存：首行直接是 16 进制哈希
        assert_eq!(parse_pages_cache("00000000deadbeef\n"), None);
        // 标记对但内容空 ⇒ 依然是"无法判定"
        assert_eq!(parse_pages_cache("v1\n"), None);
        // 标记对但有一行不是十六进制 ⇒ 整份作废（不猜）
        assert_eq!(parse_pages_cache("v1\n00ff\nzz\n"), None);
        // 完全空
        assert_eq!(parse_pages_cache(""), None);
    }

    /// 路径里的引擎段是**固定字面量** `tectonic`：库内嵌形态的 A 闸门基线依赖这个文件名，
    /// 改名等于让所有已有基线失效（首轮全量重绘 + 一次多余转换）。
    #[test]
    fn pages_cache_path_pins_tectonic_literal() {
        let tmp = std::path::Path::new("/tmp/x");
        let p = pages_cache_path(tmp, "main");
        assert_eq!(p, std::path::PathBuf::from("/tmp/x/main.tectonic.pages"));
        assert_eq!(p.file_name().unwrap().to_string_lossy(), "main.tectonic.pages");
        // 中文 stem 原样保留（Windows 中文工程名）
        let zh = pages_cache_path(tmp, "中文主文件");
        assert_eq!(zh.file_name().unwrap().to_string_lossy(), "中文主文件.tectonic.pages");
    }

    /// 最小合法 XDV：pre + n 页（每页 = bop + [body] + eop）+ post。
    fn minimal_xdv(bodies: &[&[u8]]) -> Vec<u8> {
        let mut v = vec![247u8, 7];
        v.extend_from_slice(&[0u8; 12]); // num / den / mag
        v.push(0); // comment 长度 0
        for body in bodies {
            v.push(BOP);
            v.extend_from_slice(&[0u8; 44]);
            v.extend_from_slice(body);
            v.push(EOP);
        }
        v.push(POST);
        v.extend_from_slice(&[0u8; 28]);
        v
    }

    #[test]
    fn counts_pages_and_hashes_bodies() {
        let xdv = minimal_xdv(&[&[138], &[138, 1, 2], &[138]]);
        let h = page_hashes(&xdv);
        assert_eq!(h.len(), 3, "应解出 3 页");
        assert_ne!(h[0], h[1], "页体不同 → 哈希不同");
        assert_eq!(h[0], h[2], "页体相同 → 哈希相同（第 1/3 页都是 nop）");
    }

    #[test]
    fn identical_builds_give_identical_hashes() {
        let a = minimal_xdv(&[&[138], &[1, 2, 3]]);
        let b = minimal_xdv(&[&[138], &[1, 2, 3]]);
        assert_eq!(page_hashes(&a), page_hashes(&b));
    }

    #[test]
    fn truncated_mid_instruction_drops_that_page() {
        // 第 2 页含 set_rule（opcode 132 + 8 字节载荷 = height/width）
        let mut xdv = minimal_xdv(&[&[138], &[132, 1, 2, 3, 4, 5, 6, 7, 8]]);
        let full = page_hashes(&xdv);
        assert_eq!(full.len(), 2, "两页都应完整解出");
        // 截到第 2 页 set_rule 的载荷中间（只留 3 字节 < 8）
        let page2_body = 1 + 14 + (1 + 44 + 1 + 1) + 1 + 44; // pre + 第 1 页 + 第 2 页 bop
        xdv.truncate(page2_body + 1 + 3);
        let cut = page_hashes(&xdv);
        assert_eq!(cut.len(), 1, "半个页不能算完整页（回归 2026-09 的静默错误）");
        assert_eq!(cut[0], full[0], "已完整页的哈希不受截断影响（前缀性质）");
    }

    #[test]
    fn truncation_exactly_at_page_end_keeps_page() {
        // 只留第 1 页（bop…eop），其余全切掉
        let xdv = minimal_xdv(&[&[138], &[138]]);
        let first_page_len = 1 + 14 + (1 + 44 + 1 + 1); // pre + 第 1 页
        let h = page_hashes(&xdv[..first_page_len]);
        assert_eq!(h.len(), 1);
        assert_eq!(h[0], page_hashes(&xdv)[0]);
    }

    #[test]
    fn truncation_at_buffer_end_without_eop_is_not_a_page() {
        // 页体完整扫到缓冲区末尾、但没有 EOP → 不算一页（第二个静默错误）
        let xdv = minimal_xdv(&[&[138]]);
        let no_eop = &xdv[..1 + 14 + 1 + 44 + 1]; // pre + bop + 一条 nop
        assert!(page_hashes(no_eop).is_empty());
    }

    #[test]
    fn unknown_opcode_drops_page_and_stops() {
        let mut xdv = minimal_xdv(&[&[138], &[138]]);
        // 在第 1 页体里塞一个未定义 opcode（0xF0 = 240，XDV 未定义）
        let inject_at = 1 + 14 + 1 + 44;
        xdv.insert(inject_at, 240);
        let h = page_hashes(&xdv);
        assert!(h.is_empty(), "未知 opcode 所在页及之后都丢弃");
    }

    #[test]
    fn tolerates_missing_preamble() {
        let mut v = Vec::new();
        v.push(BOP);
        v.extend_from_slice(&[0u8; 44]);
        v.push(138);
        v.push(EOP);
        assert_eq!(page_hashes(&v).len(), 1);
    }

    #[test]
    fn garbage_input_yields_no_pages() {
        assert!(page_hashes(&[]).is_empty());
        assert!(page_hashes(b"not an xdv file at all").is_empty());
        assert!(page_hashes(&[247]).is_empty(), "只有 pre 的开头");
    }

    #[test]
    fn changed_pages_semantics() {
        let a = vec![1u64, 2, 3];
        // 首次（无基线）→ 全部
        assert_eq!(changed_pages(None, &a), vec![1, 2, 3]);
        // 逐页相同 → 空（B 功能点的判据）
        assert_eq!(changed_pages(Some(&a), &a), Vec::<u32>::new());
        // 第 2 页变了
        assert_eq!(changed_pages(Some(&a), &[1, 9, 3]), vec![2]);
        // 页数变了 → 全部
        assert_eq!(changed_pages(Some(&a), &[1, 2]), vec![1, 2]);
        // 无法判定（cur 为空）→ 保守全刷（以 cur 长度计，为 0 页时返回空）
        assert_eq!(changed_pages(Some(&a), &[]), Vec::<u32>::new());
    }

    /// 带**真实 `prev` 链**的 XDV（`minimal_xdv` 的加强版）：`prev_i` = 第 i−1 页 `bop` 的偏移，
    /// 页 1 = −1（与 XeTeX 实际产物一致）。返回 (bytes, 每页 `bop` 偏移)。
    fn chain_xdv(bodies: &[&[u8]]) -> (Vec<u8>, Vec<usize>) {
        let mut v = vec![247u8, 7];
        v.extend_from_slice(&[0u8; 12]); // num / den / mag
        v.push(0); // comment 长度 0
        let mut offsets = Vec::new();
        let mut prev: i32 = -1;
        for body in bodies {
            let bop = v.len();
            offsets.push(bop);
            v.push(BOP);
            v.extend_from_slice(&[0u8; 40]); // 10×i32 计数器（c0 = \count0）
            v.extend_from_slice(&prev.to_be_bytes());
            v.extend_from_slice(body);
            v.push(EOP);
            prev = bop as i32;
        }
        v.push(POST);
        v.extend_from_slice(&[0u8; 28]);
        (v, offsets)
    }

    /// 页内 EOP 的下标（页体长度已知时）。
    fn eop_index(bop: usize, body_len: usize) -> usize {
        bop + 45 + body_len
    }

    /// **旧口径**（2026-09 之前）：哈希整页，含 45 B `bop` 头（`prev` 在内）。
    /// 只用于对拍"修掉了什么"——产品路径已不用它（见 [`hash_page`] 的口径注释）。
    fn old_scope_hash(bytes: &[u8], bop: usize, eop: usize) -> u64 {
        let mut h = DefaultHasher::new();
        bytes[bop..=eop].hash(&mut h);
        h.finish()
    }

    /// 已知债 #26 的核心修复：`prev` 改动**不再**被当成"页内容变了"。
    #[test]
    fn prev_only_change_is_not_a_page_change() {
        let bodies: &[&[u8]] = &[&[1, 2], &[3, 4, 5], &[6]];
        let (a, off_a) = chain_xdv(bodies);
        let (mut b, off_b) = chain_xdv(bodies);
        // 只改第 2 页 `prev` 的最高字节（页内偏移 41）——页体一字未动
        b[off_b[1] + 41] = 0x7f;
        assert_ne!(a, b, "两份 XDV 的字节确实不同");
        assert_eq!(
            page_hashes(&a),
            page_hashes(&b),
            "V1：逐页相同 ⇒ B 可跳过重载"
        );
        assert_eq!(
            changed_pages(Some(&page_hashes(&a)), &page_hashes(&b)),
            Vec::<u32>::new()
        );
        // 旧口径（含 prev）会把第 2 页判成"变了"——#26 的病根（回归锚点：改回去即复发）
        assert_ne!(
            old_scope_hash(&a, off_a[1], eop_index(off_a[1], bodies[1].len())),
            old_scope_hash(&b, off_b[1], eop_index(off_b[1], bodies[1].len())),
            "旧口径确实会判第 2 页变了"
        );
    }

    /// 前面某页变长 ⇒ 后续页的 `prev` 整体平移：V1 只报**那一页**，旧口径会把第 3 页起全部打脏
    /// （实测 25/26 页，见 `docs/archive/research/page-hash-prev-quant.md` §1）。
    #[test]
    fn page_growth_only_marks_the_grown_page() {
        let b1: &[u8] = &[1, 2, 3];
        let b1_long: &[u8] = &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13]; // 长 10 B
        let b2: &[u8] = &[138, 7, 7];
        let b3: &[u8] = &[4, 4, 4];
        let b4: &[u8] = &[5, 5];
        let (a, off_a) = chain_xdv(&[b1, b2, b3, b4]);
        let (b, off_b) = chain_xdv(&[b1_long, b2, b3, b4]);
        let (ha, hb) = (page_hashes(&a), page_hashes(&b));
        assert_eq!((ha.len(), hb.len()), (4, 4));
        assert_eq!(
            changed_pages(Some(&ha), &hb),
            vec![1],
            "V1：只报内容真的变了的第 1 页"
        );
        assert_eq!(
            ha[1], hb[1],
            "第 2 页的 prev 指向第 1 页起点（未移动）⇒ 逐字节相同"
        );
        assert_eq!(ha[2], hb[2], "V1：第 3 页的 prev 位移被忽略");
        assert_eq!(ha[3], hb[3], "V1：第 4 页的 prev 位移被忽略");
        // 旧口径的现场：第 3、4 页的 prev 指向移动了的页 ⇒ 被判"变了"
        assert_ne!(
            old_scope_hash(&a, off_a[2], eop_index(off_a[2], b3.len())),
            old_scope_hash(&b, off_b[2], eop_index(off_b[2], b3.len())),
            "旧口径确实会把第 3 页打脏"
        );
        assert_ne!(
            old_scope_hash(&a, off_a[3], eop_index(off_a[3], b4.len())),
            old_scope_hash(&b, off_b[3], eop_index(off_b[3], b4.len())),
            "旧口径确实会把第 4 页打脏"
        );
    }
