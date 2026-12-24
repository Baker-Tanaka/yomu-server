//! 時刻。

use std::time::{SystemTime, UNIX_EPOCH};

/// 今の時刻（UNIX 秒）。
pub fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
