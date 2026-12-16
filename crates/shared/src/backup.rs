//! データのバックアップ（#103）。毎日決めた時刻（日本時間）に SQLite のファイルを 1 つのファイルとして書き出し、古いものから消す。
//!
//! - 書き出しは SQLite の `VACUUM INTO`（表の中身を数えず、スキーマに依らず丸ごと写す）。開発でテーブルを足しても直さなくてよい
//! - ファイル名は `app-YYYYMMDD-HHMMSS.db`（日本時間）。名前の順が時刻の順で、消すのはこの形の名前のものだけ
//! - 設定は管理者が画面で決める: 毎日の時刻・残す数・使うか

use serde::{Deserialize, Serialize};

use crate::dashboard::{DAY_OFFSET_SECS, day_label, day_of};

const DAY_SECS: i64 = 86_400;
/// 残す数の範囲
pub const MIN_KEEP: u32 = 1;
pub const MAX_KEEP: u32 = 60;
/// バックアップのファイル名の頭と終わり
pub const FILE_PREFIX: &str = "app-";
pub const FILE_SUFFIX: &str = ".db";

/// バックアップの設定。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BackupSettings {
    /// 毎日バックアップする
    pub enabled: bool,
    /// 毎日の時刻（日本時間の `HH:MM`）
    pub time: String,
    /// 残す数（これより古いものから消す）
    pub keep: u32,
}

impl Default for BackupSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            time: "03:00".into(),
            keep: 7,
        }
    }
}

/// ファイル 1 つ。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupFile {
    pub name: String,
    pub size: u64,
    /// 名前から読んだ時刻（UNIX 秒）
    pub created_at: i64,
}

/// `GET /api/backup` の応答。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupStatus {
    pub settings: BackupSettings,
    /// 置き場所（サーバーの上のパス）
    pub dir: String,
    /// 新しい順
    pub files: Vec<BackupFile>,
    /// 次の予定（UNIX 秒。使わないなら None）
    pub next_run_at: Option<i64>,
    /// 最後の実行の結果（このサーバーが動き始めてから）
    #[serde(default)]
    pub last: Option<LastRun>,
}

/// 最後の実行。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastRun {
    pub at: i64,
    pub ok: bool,
    /// 作ったファイル名か、失敗の理由
    pub message: String,
}

/// `HH:MM`（00:00〜23:59）を時・分にする。
pub fn parse_hhmm(s: &str) -> Option<(u32, u32)> {
    let (h, m) = s.trim().split_once(':')?;
    if h.len() != 2 || m.len() != 2 {
        return None;
    }
    let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60).then_some((h, m))
}

/// 設定を確かめて整える。
pub fn normalize_settings(s: &BackupSettings) -> Result<BackupSettings, String> {
    let (h, m) =
        parse_hhmm(&s.time).ok_or("時刻は 03:00 のように 00:00〜23:59 で入れてください")?;
    if !(MIN_KEEP..=MAX_KEEP).contains(&s.keep) {
        return Err(format!("残す数は {MIN_KEEP}〜{MAX_KEEP} にしてください"));
    }
    Ok(BackupSettings {
        enabled: s.enabled,
        time: format!("{h:02}:{m:02}"),
        keep: s.keep,
    })
}

/// `now`（UNIX 秒）より後の、次の日本時間の `hh:mm`（UNIX 秒）。ちょうどの時刻は次の日にする。
pub fn next_run(now: i64, hh: u32, mm: u32) -> i64 {
    let at_day =
        |day: i64| day * DAY_SECS - DAY_OFFSET_SECS + i64::from(hh) * 3600 + i64::from(mm) * 60;
    let today = at_day(day_of(now));
    if today > now { today } else { today + DAY_SECS }
}

/// バックアップのファイル名（日本時間）。
pub fn file_name(secs: i64) -> String {
    let day = day_of(secs);
    let in_day = (secs + DAY_OFFSET_SECS).rem_euclid(DAY_SECS);
    let date = day_label(day).replace('-', "");
    format!(
        "{FILE_PREFIX}{date}-{:02}{:02}{:02}{FILE_SUFFIX}",
        in_day / 3600,
        in_day % 3600 / 60,
        in_day % 60
    )
}

/// ファイル名の時刻（UNIX 秒）。この形でなければ None。
pub fn parse_file_name(name: &str) -> Option<i64> {
    let core = name.strip_prefix(FILE_PREFIX)?.strip_suffix(FILE_SUFFIX)?;
    let (date, time) = core.split_once('-')?;
    if date.len() != 8 || time.len() != 6 || !core.bytes().all(|b| b.is_ascii_digit() || b == b'-')
    {
        return None;
    }
    let n = |s: &str| s.parse::<i64>().ok();
    let (y, mo, d) = (n(&date[..4])?, n(&date[4..6])?, n(&date[6..])?);
    let (h, mi, s) = (n(&time[..2])?, n(&time[2..4])?, n(&time[4..])?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || s > 59 {
        return None;
    }
    // 日数（Howard Hinnant の days_from_civil）
    let y = if mo <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if mo > 2 { mo - 3 } else { mo + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let day = era * 146_097 + doe - 719_468;
    Some(day * DAY_SECS - DAY_OFFSET_SECS + h * 3600 + mi * 60 + s)
}

/// 消すファイル（バックアップの名前の形のものだけ。新しい順に `keep` 個を残し、それより古いもの）。
pub fn files_to_prune(names: &[String], keep: u32) -> Vec<String> {
    let mut ours: Vec<(i64, &String)> = names
        .iter()
        .filter_map(|n| parse_file_name(n).map(|t| (t, n)))
        .collect();
    ours.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(a.1)));
    ours.into_iter()
        .skip(keep as usize)
        .map(|(_, n)| n.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hhmm_is_strict() {
        assert_eq!(parse_hhmm("03:00"), Some((3, 0)));
        assert_eq!(parse_hhmm(" 23:59 "), Some((23, 59)));
        for bad in [
            "", "3:00", "24:00", "03:60", "0300", "03:0", "ab:cd", "03:00:00",
        ] {
            assert_eq!(parse_hhmm(bad), None, "{bad}");
        }
    }

    #[test]
    fn settings_are_checked_and_normalized() {
        let ok = normalize_settings(&BackupSettings {
            enabled: true,
            time: " 4:05".into(),
            keep: 7,
        });
        assert!(ok.is_err(), "桁がそろっていない時刻は断る");
        let ok = normalize_settings(&BackupSettings {
            time: "04:05".into(),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(ok.time, "04:05");
        for keep in [0, MAX_KEEP + 1] {
            assert!(
                normalize_settings(&BackupSettings {
                    keep,
                    ..Default::default()
                })
                .is_err()
            );
        }
        assert!(
            normalize_settings(&BackupSettings {
                time: "25:00".into(),
                ..Default::default()
            })
            .is_err()
        );
    }

    #[test]
    fn next_run_is_the_next_jst_occurrence() {
        // 2026-12-15 12:00 JST = 03:00 UTC
        let noon_jst = 1_797_303_600;
        assert_eq!(file_name(noon_jst), "app-20261215-120000.db");
        // 今日の 15:30 はまだ
        assert_eq!(
            file_name(next_run(noon_jst, 15, 30)),
            "app-20261215-153000.db"
        );
        // 今日の 03:00 はもう過ぎたので明日
        assert_eq!(
            file_name(next_run(noon_jst, 3, 0)),
            "app-20261216-030000.db"
        );
        // ちょうどの時刻は次の日
        let at = next_run(noon_jst, 3, 0);
        assert_eq!(file_name(next_run(at, 3, 0)), "app-20261217-030000.db");
        // 日本時間の日付をまたぐ（UTC では前の日）
        assert!(next_run(noon_jst, 0, 0) > noon_jst);
        assert_eq!(next_run(noon_jst, 0, 0) - noon_jst, 12 * 3600);
    }

    #[test]
    fn file_names_round_trip_and_sort_by_time() {
        for t in [0, 1_797_303_600, 1_800_000_123, 1_700_000_000] {
            assert_eq!(parse_file_name(&file_name(t)), Some(t), "{t}");
        }
        assert!(file_name(1_700_000_000) < file_name(1_800_000_000));
        for bad in [
            "",
            "app.db",
            "app-2026-12-15.db",
            "app-20261315-000000.db",
            "app-20261215-250000.db",
            "x-20261215-000000.db",
            "app-20261215-000000.db.bak",
            "app-2026121a-000000.db",
        ] {
            assert_eq!(parse_file_name(bad), None, "{bad}");
        }
    }

    #[test]
    fn only_old_backup_files_are_pruned() {
        let names: Vec<String> = [
            "app-20261210-030000.db",
            "app-20261212-030000.db",
            "app-20261211-030000.db",
            "app-20261213-030000.db",
            "notes.txt",
            "app.db",
            "app-20261201-030000.db.tmp",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(
            files_to_prune(&names, 2),
            vec!["app-20261211-030000.db", "app-20261210-030000.db"]
        );
        assert!(files_to_prune(&names, 4).is_empty());
        assert!(files_to_prune(&[], 1).is_empty());
    }
}
