//! `synctex` 的回归测试（重试闸门等）。
//!
//! （模块拆分：自 synctex.rs 内联 `mod tests` 逐字外移，逻辑与断言不变；
//!   测试仍是 synctex 的子模块，私有函数（如 `with_retry`）照常可达。）
use super::*;
use std::sync::atomic::{AtomicU32, Ordering};

#[tokio::test]
async fn retry_stops_at_first_success() {
    let calls = AtomicU32::new(0);
    let out: Result<u32, SyncTexError> = with_retry(&[Duration::ZERO, Duration::ZERO], || async {
        calls.fetch_add(1, Ordering::SeqCst);
        Ok(7)
    })
    .await;
    assert_eq!(out.unwrap(), 7);
    assert_eq!(calls.load(Ordering::SeqCst), 1, "首次成功不应重试");
}

#[tokio::test]
async fn retry_recovers_from_transient_failure() {
    // 复刻 synctex(busy) 竞争：前两次失败、第三次成功
    let calls = AtomicU32::new(0);
    let out: Result<u32, SyncTexError> = with_retry(&[Duration::ZERO, Duration::ZERO, Duration::ZERO], || async {
        let n = calls.fetch_add(1, Ordering::SeqCst) + 1;
        if n < 3 {
            Err(SyncTexError::Io(format!("第 {n} 次：文件被占用")))
        } else {
            Ok(n)
        }
    })
    .await;
    assert_eq!(out.unwrap(), 3);
    assert_eq!(calls.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn retry_returns_last_error_after_exhausting() {
    let calls = AtomicU32::new(0);
    let out: Result<u32, SyncTexError> = with_retry(&[Duration::ZERO, Duration::ZERO], || async {
        let n = calls.fetch_add(1, Ordering::SeqCst) + 1;
        Err(SyncTexError::Io(format!("第 {n} 次：文件被占用")))
    })
    .await;
    let err = out.unwrap_err().to_string();
    assert!(err.contains("第 3 次"), "应返回最后一次错误：{err}");
    assert_eq!(calls.load(Ordering::SeqCst), 3, "1 次首试 + 2 次重试");
}

/// ㊱ 的核心：**确定性失败不重试**（否则一次失败查询白等 600 ms）。
#[tokio::test]
async fn deterministic_failure_is_not_retried() {
    let calls = AtomicU32::new(0);
    let out: Result<u32, SyncTexError> = with_retry(&[Duration::ZERO, Duration::ZERO], || async {
        calls.fetch_add(1, Ordering::SeqCst);
        Err(SyncTexError::Parse("第 42 行在同步数据里没有对应位置".into()))
    })
    .await;
    assert!(out.unwrap_err().to_string().contains("第 42 行"));
    assert_eq!(calls.load(Ordering::SeqCst), 1, "Parse 是确定性失败 ⇒ 只调一次");
}

/// 同步数据**读不到**（`Unavailable` = 从没编译过）是**确定性**失败 ⇒ 不重试。
#[tokio::test]
async fn unavailable_is_not_retried() {
    let calls = AtomicU32::new(0);
    let out: Result<u32, SyncTexError> = with_retry(&[Duration::ZERO, Duration::ZERO], || async {
        calls.fetch_add(1, Ordering::SeqCst);
        Err(SyncTexError::Unavailable("还没编译过".into()))
    })
    .await;
    assert!(out.unwrap_err().to_string().contains("还没编译过"));
    assert_eq!(calls.load(Ordering::SeqCst), 1, "文件不存在是确定性的（改名原子）⇒ 只调一次");
}

/// 同步数据**正被重写**（`Busy`）是编译期竞争的表现 ⇒ 仍要退避重试。
#[tokio::test]
async fn busy_is_retried_like_transient() {
    let calls = AtomicU32::new(0);
    let out: Result<u32, SyncTexError> = with_retry(&[Duration::ZERO, Duration::ZERO, Duration::ZERO], || async {
        let n = calls.fetch_add(1, Ordering::SeqCst) + 1;
        if n < 2 {
            Err(SyncTexError::Busy("文件正被重写".into()))
        } else {
            Ok(n)
        }
    })
    .await;
    assert_eq!(out.unwrap(), 2);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

/// 首试瞬时失败、重试时变成确定性失败 ⇒ 立刻把确定性的那条报出去（不要把退避耗完）。
#[tokio::test]
async fn retry_stops_when_failure_turns_deterministic() {
    let calls = AtomicU32::new(0);
    let out: Result<u32, SyncTexError> = with_retry(&[Duration::ZERO, Duration::ZERO, Duration::ZERO], || async {
        let n = calls.fetch_add(1, Ordering::SeqCst) + 1;
        if n == 1 {
            Err(SyncTexError::Busy("文件正被重写".into()))
        } else {
            Err(SyncTexError::Parse("没有这个源文件".into()))
        }
    })
    .await;
    assert!(out.unwrap_err().to_string().contains("没有这个源文件"));
    assert_eq!(calls.load(Ordering::SeqCst), 2, "第 2 次就是确定性失败 ⇒ 不再试第 3 次");
}
