//! 管理者のダッシュボード（#83）: 利用者ごとのアクセス数と、データベースの使用量。
//!
//! - アクセス数は、ログインしている利用者の API の要求を日ごとに数える（サーバーがまとめて DB に書く）。
//!   「開いた回数」はアプリを開いたとき（`/api/auth/me`）の数
//! - 日の区切りは日本時間（UTC+9）の 0 時
//! - API: `GET /api/dashboard`（管理者だけ）

use serde::{Deserialize, Serialize};

/// 日の区切りのずれ（日本時間）
pub const DAY_OFFSET_SECS: i64 = 9 * 3600;
const DAY_SECS: i64 = 86_400;
/// アクセス数を残す日数（これより古い日の数は消す）
pub const ACCESS_KEEP_DAYS: i64 = 400;

/// 利用者 1 人のアクセス数。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct UserAccess {
    pub user_id: i64,
    pub name: String,
    pub admin: bool,
    /// API の要求の数（今日・直近 7 日・直近 30 日・数え始めてから）
    pub today: u64,
    pub last_7_days: u64,
    pub last_30_days: u64,
    pub total: u64,
    /// アプリを開いた回数（直近 30 日）
    pub opens_30_days: u64,
    /// 最後にアクセスした日（[`day_of`] の日番号。無ければ None）
    pub last_day: Option<i64>,
}

/// テーブル 1 つの使用量。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TableUsage {
    pub name: String,
    pub rows: i64,
    /// 索引を含むバイト数（SQLite が数えられないときは None）
    pub bytes: Option<i64>,
}

/// データベースの使用量。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct StorageUsage {
    /// DB のファイル（ページ数 × ページの大きさ）
    pub db_bytes: i64,
    /// そのうち空いているページ
    pub free_bytes: i64,
    /// WAL のファイル（無ければ 0）
    pub wal_bytes: i64,
    /// 大きい順
    pub tables: Vec<TableUsage>,
}

/// `GET /api/dashboard` の応答。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct DashboardResponse {
    /// 今日の日番号
    pub today: i64,
    /// アクセスを数え始めた日（まだ無ければ None）
    pub since_day: Option<i64>,
    /// 直近 30 日の要求の多い順
    pub users: Vec<UserAccess>,
    pub storage: StorageUsage,
}

/// 1 日分のアクセスの記録（利用者・日番号・要求の数・開いた回数）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccessDay {
    pub user_id: i64,
    pub day: i64,
    pub requests: u64,
    pub opens: u64,
}

/// UNIX 秒から日番号（日本時間の 1970-01-01 を 0 とする日数）。
pub fn day_of(unix_secs: i64) -> i64 {
    (unix_secs + DAY_OFFSET_SECS).div_euclid(DAY_SECS)
}

/// 日番号を「YYYY-MM-DD」にする。
pub fn day_label(day: i64) -> String {
    // 日数から年月日（Howard Hinnant の civil_from_days）
    let z = day + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// 利用者の一覧に、日ごとの記録を足し合わせて数を入れ、直近 30 日の多い順（同じなら名前順）に並べる。
pub fn summarize(users: Vec<UserAccess>, days: &[AccessDay], today: i64) -> Vec<UserAccess> {
    let mut out: Vec<UserAccess> = users
        .into_iter()
        .map(|u| {
            let mine = days.iter().filter(|d| d.user_id == u.user_id);
            let within = |n: i64| {
                mine.clone()
                    .filter(move |d| today - d.day < n)
                    .map(|d| d.requests)
                    .sum::<u64>()
            };
            UserAccess {
                today: within(1),
                last_7_days: within(7),
                last_30_days: within(30),
                total: mine.clone().map(|d| d.requests).sum(),
                opens_30_days: mine
                    .clone()
                    .filter(|d| today - d.day < 30)
                    .map(|d| d.opens)
                    .sum(),
                last_day: mine.map(|d| d.day).max(),
                ..u
            }
        })
        .collect();
    out.sort_by(|a, b| {
        b.last_30_days
            .cmp(&a.last_30_days)
            .then_with(|| a.name.cmp(&b.name))
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(id: i64, name: &str) -> UserAccess {
        UserAccess {
            user_id: id,
            name: name.into(),
            ..Default::default()
        }
    }

    fn rec(user_id: i64, day: i64, requests: u64, opens: u64) -> AccessDay {
        AccessDay {
            user_id,
            day,
            requests,
            opens,
        }
    }

    #[test]
    fn day_of_splits_days_at_midnight_in_japan() {
        // 2026-12-14 14:59:59 UTC = 23:59:59 JST、15:00:00 UTC = 翌日 0 時
        let before = 1_797_260_399;
        assert_eq!(day_label(day_of(before)), "2026-12-14");
        assert_eq!(day_label(day_of(before + 1)), "2026-12-15");
        assert_eq!(day_of(before + 1) - day_of(before), 1);
    }

    #[test]
    fn day_label_formats_dates() {
        assert_eq!(day_label(0), "1970-01-01");
        assert_eq!(day_label(59), "1970-03-01");
        // うるう年の 2 月 29 日
        assert_eq!(day_label(day_of(1_709_164_800)), "2024-02-29");
    }

    #[test]
    fn summarize_sums_windows_and_sorts_by_recent_use() {
        let today = 1000;
        let users = vec![user(1, "alice"), user(2, "bob"), user(3, "carol")];
        let days = [
            rec(1, today, 5, 1),
            rec(1, today - 6, 10, 2),
            rec(1, today - 29, 100, 3),
            rec(1, today - 30, 1000, 4),
            rec(2, today - 1, 500, 0),
        ];
        let out = summarize(users, &days, today);
        let names: Vec<&str> = out.iter().map(|u| u.name.as_str()).collect();
        assert_eq!(names, vec!["bob", "alice", "carol"]);
        let alice = &out[1];
        assert_eq!(alice.today, 5);
        assert_eq!(alice.last_7_days, 15);
        assert_eq!(alice.last_30_days, 115);
        assert_eq!(alice.total, 1115);
        assert_eq!(alice.opens_30_days, 6);
        assert_eq!(alice.last_day, Some(today));
        let carol = &out[2];
        assert_eq!(carol.total, 0);
        assert_eq!(carol.last_day, None);
    }

    #[test]
    fn summarize_ignores_records_of_unknown_users() {
        let out = summarize(vec![user(1, "alice")], &[rec(9, 10, 3, 0)], 10);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].total, 0);
    }

    #[test]
    fn summarize_breaks_ties_by_name() {
        let out = summarize(vec![user(2, "bob"), user(1, "alice")], &[], 10);
        assert_eq!(out[0].name, "alice");
    }
}
