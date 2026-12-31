//! `synctex` 的回归测试（主输入补丁 / 输出重写 / gzip 往返）。
//!
//! （模块拆分：自 synctex.rs 内联 `mod tests` 逐字外移，逻辑与断言不变；
//!   测试仍是 synctex 的子模块，私有函数（如 `gunzip`）照常可达。）
use super::*;

/// 一份"像真的"的同步数据：主输入是引擎写的 `texput`，另有一个 `\include` 进来的章节
/// （它的记录本来就对，补丁不许碰），外加空的 `Input:2..3:` 与 `Content:` 段。
const SAMPLE: &str = "SyncTeX Version:1\n\
    Input:1:texput\n\
    Input:2:\n\
    Input:3:\n\
    Output:pdf\n\
    Magnification:1000\n\
    Unit:1\n\
    X Offset:0\n\
    Y Offset:0\n\
    Content:\n\
    !139\n\
    {1\n\
    [1,100:4736286,4443115:26673152,3276800,0\n\
    ]\n\
    }1\n\
    Input:9:E:/proj/chapters/ch01.tex\n\
    {9\n\
    [9,5:1234567,7654321:12345678,0,0\n\
    ]\n\
    }9\n\
    Postamble:\n\
    Count:2\n\
    !140\n";

const REAL: &str = "E:\\proj\\main.tex";

fn gz(text: &str) -> Vec<u8> {
    gzip(text.as_bytes()).expect("压测试数据")
}

fn text_of(bytes: &[u8]) -> String {
    String::from_utf8(gunzip(bytes).expect("解回来")).expect("UTF-8")
}

/// 主输入记录换成真实路径；**其余字节逐字节不动**（章节记录、空 Input、Content 段、计数）。
#[test]
fn patches_only_the_primary_record() {
    let PatchOutcome::Patched(out) = patch_primary_input(&gz(SAMPLE), REAL) else {
        panic!("应当修补");
    };
    let text = text_of(&out);
    assert!(text.contains("Input:1:E:\\proj\\main.tex\n"), "{text}");
    assert!(!text.contains("texput"), "占位名必须消失：{text}");
    assert_eq!(text, SAMPLE.replace("Input:1:texput", "Input:1:E:\\proj\\main.tex"));
}

/// 幂等：已经对了就不再产出新字节（重跑不会反复重压同一份产物）。
#[test]
fn is_idempotent_once_patched() {
    let PatchOutcome::Patched(out) = patch_primary_input(&gz(SAMPLE), REAL) else {
        panic!("第一次应当修补");
    };
    assert_eq!(patch_primary_input(&out, REAL), PatchOutcome::AlreadyCorrect);
}

/// 未被压缩的 `.synctex` 文本：原样进出（不额外压一层）。
#[test]
fn handles_uncompressed_synctex() {
    let PatchOutcome::Patched(out) = patch_primary_input(SAMPLE.as_bytes(), REAL) else {
        panic!("应当修补");
    };
    assert!(!out.starts_with(GZIP_MAGIC), "未压缩进就得未压缩出");
    assert_eq!(
        String::from_utf8(out).expect("UTF-8"),
        SAMPLE.replace("Input:1:texput", "Input:1:E:\\proj\\main.tex")
    );
}

/// CRLF 与"末行无换行"都要保住（同步数据是引擎按平台写的）。
#[test]
fn keeps_line_endings() {
    let crlf = SAMPLE.replace('\n', "\r\n");
    let PatchOutcome::Patched(out) = patch_primary_input(crlf.as_bytes(), REAL) else {
        panic!("应当修补");
    };
    let text = String::from_utf8(out).expect("UTF-8");
    assert!(text.contains("Input:1:E:\\proj\\main.tex\r\n"), "{text}");

    let no_tail = "Input:1:texput";
    let PatchOutcome::Patched(out) = patch_primary_input(no_tail.as_bytes(), REAL) else {
        panic!("末行无换行也要修");
    };
    assert_eq!(String::from_utf8(out).expect("UTF-8"), "Input:1:E:\\proj\\main.tex");
}

/// 空的主输入记录（`Input:1:`）同样是"引擎没记对名字"，照修。
#[test]
fn patches_empty_primary_record() {
    let PatchOutcome::Patched(out) =
        patch_primary_input("Input:1:\nContent:\n".as_bytes(), REAL)
    else {
        panic!("应当修补");
    };
    assert_eq!(
        String::from_utf8(out).expect("UTF-8"),
        "Input:1:E:\\proj\\main.tex\nContent:\n"
    );
}

/// 没有 tag 1 的同步数据不动（不伪造记录）；`Input:10:` 不算 tag 1。
#[test]
fn does_not_invent_a_primary_record() {
    assert_eq!(
        patch_primary_input(b"Input:10:x\nInput:2:y\n", REAL),
        PatchOutcome::NotApplicable
    );
}

/// 坏 gzip / 空字节：给 `NotApplicable`，**不 panic**（产物可能只写了一半）。
#[test]
fn tolerates_corrupt_input() {
    assert_eq!(patch_primary_input(&[], REAL), PatchOutcome::NotApplicable);
    assert_eq!(
        patch_primary_input(&[0x1f, 0x8b, 0x00, 0x01, 0x02], REAL),
        PatchOutcome::NotApplicable
    );
}

/// 落点：捕获表与 `tmp/` 镜像**都要**拿到补丁后的字节（定位读的是磁盘那份）。
#[test]
fn patch_outputs_updates_capture_and_mirror() {
    let mirror = std::env::temp_dir().join("latteset-tectonic-synctex-patch-test");
    let _ = std::fs::remove_dir_all(&mirror);
    std::fs::create_dir_all(&mirror).expect("建镜像目录");
    let capture = crate::io::new_capture();
    let sync = gz(SAMPLE);
    {
        let mut c = capture.lock().expect("锁");
        c.files.insert("main.synctex.gz".to_owned(), sync.clone());
        c.written.insert("main.synctex.gz".to_owned(), sync.len());
    }

    assert!(patch_outputs(&capture, "main", &mirror, REAL));

    let in_memory = {
        let c = capture.lock().expect("锁");
        c.files.get("main.synctex.gz").cloned().expect("捕获表里还在")
    };
    let on_disk = std::fs::read(mirror.join("main.synctex.gz")).expect("镜像已落盘");
    assert_eq!(in_memory, on_disk, "两处必须是同一份字节");
    assert!(text_of(&on_disk).contains("Input:1:E:\\proj\\main.tex\n"));
    let written = {
        let c = capture.lock().expect("锁");
        c.written.get("main.synctex.gz").copied().expect("账目在")
    };
    assert_eq!(written, on_disk.len(), "账目与捕获长度对齐");
    // 没有产物时不许凭空造文件（`main.synctex` 不存在 ⇒ 一个字都不写）。
    assert!(!mirror.join("main.synctex").exists());
    let _ = std::fs::remove_dir_all(&mirror);
}
