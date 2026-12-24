//! データのバックアップ（#103）。shared の `backup` が決まりごと（時刻・ファイル名・残す数）、ここが実際の書き出し。
//!
//! - 書き出しは `VACUUM INTO`（スキーマに依らず丸ごと写すので、開発でテーブルを足しても直さなくてよい）。
//!   一時ファイルに書き、`PRAGMA integrity_check` で確かめてから正式な名前にする
//! - 置き場所は `BACKUP_DIR`（既定は DB のあるフォルダの `backups/`）。自分だけが読める権限（0700・0600）にする
//! - 時刻と残す数は管理者が画面で決め（`app_settings`）、毎日その時刻（日本時間）に動かす。サーバーが止まっていた間の分は取り返さない

use std::path::{Path, PathBuf};

use axum::Json;
use axum::extract::State;
use paper_reader_shared::backup::{
    BackupFile, BackupSettings, BackupStatus, LastRun, files_to_prune, next_run,
    normalize_settings, parse_file_name, parse_hhmm,
};
use sqlx::SqlitePool;

use crate::AppState;
use crate::auth::CurrentUser;
use crate::error::{AppError, AppResult};

const SETTINGS_KEY: &str = "backup";

/// 保存してある設定（無ければ既定）。
pub async fn load_settings(pool: &SqlitePool) -> sqlx::Result<BackupSettings> {
    let stored: Option<String> = sqlx::query_scalar("SELECT value FROM app_settings WHERE key = ?")
        .bind(SETTINGS_KEY)
        .fetch_optional(pool)
        .await?;
    // 壊れていたり、今の決まりに合わなくなっていたら既定に戻す（バックアップが止まらないように）
    Ok(stored
        .and_then(|j| serde_json::from_str::<BackupSettings>(&j).ok())
        .and_then(|s| normalize_settings(&s).ok())
        .unwrap_or_default())
}

/// 設定を確かめて保存する。
pub async fn save_settings(pool: &SqlitePool, s: &BackupSettings) -> AppResult<BackupSettings> {
    let s = normalize_settings(s).map_err(AppError::BadRequest)?;
    let json = serde_json::to_string(&s).map_err(|e| AppError::Internal(e.into()))?;
    sqlx::query(
        "INSERT INTO app_settings (key, value, updated_at) VALUES (?, ?, ?)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
    )
    .bind(SETTINGS_KEY)
    .bind(json)
    .bind(now_secs())
    .execute(pool)
    .await?;
    Ok(s)
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// 書き出しは 1 度に 1 つ（毎日の実行と「今すぐ」が重なっても、相手の書きかけを片付けない）
static RUNNING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn tmp_name(name: &str) -> String {
    format!(".{name}.tmp")
}

/// 前に途中で止まった書きかけ（自分の付けた名前のものだけ）を消す。
fn remove_stale_tmp(dir: &Path) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)?.filter_map(Result::ok) {
        let name = entry.file_name();
        let ours = name
            .to_str()
            .and_then(|n| n.strip_prefix('.')?.strip_suffix(".tmp"))
            .is_some_and(|n| paper_reader_shared::backup::parse_file_name(n).is_some());
        if ours && let Err(e) = std::fs::remove_file(entry.path()) {
            tracing::warn!(error = %e, "failed to remove a half-written backup");
        }
    }
    Ok(())
}

/// バックアップを 1 つ書き出し、古いものを消す。作ったファイルを返す。
pub async fn run_backup(
    pool: &SqlitePool,
    dir: &Path,
    now: i64,
    keep: u32,
) -> AppResult<BackupFile> {
    let io = |what: &str, e: std::io::Error| {
        AppError::Internal(anyhow::anyhow!("バックアップ: {what}: {e}"))
    };
    let _running = RUNNING.lock().await;
    std::fs::create_dir_all(dir).map_err(|e| io("置き場所を作れません", e))?;
    restrict(dir, 0o700);
    remove_stale_tmp(dir).map_err(|e| io("一覧を読めません", e))?;
    // 同じ秒にもう 1 つあれば、秒を進めて別の名前にする（上書きしない）
    let mut at = now;
    let name = loop {
        let name = paper_reader_shared::backup::file_name(at);
        if !dir.join(&name).exists() {
            break name;
        }
        at += 1;
    };
    let tmp = dir.join(tmp_name(&name));
    if let Err(e) = write_copy(pool, &tmp).await {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    restrict(&tmp, 0o600);
    let path = dir.join(&name);
    std::fs::rename(&tmp, &path).map_err(|e| io("名前を付けられません", e))?;
    let size = std::fs::metadata(&path)
        .map_err(|e| io("大きさを読めません", e))?
        .len();
    // 古いものを消す（新しく作ったものを含めて、新しい順に keep 個を残す）
    let names: Vec<String> = list_files(dir)
        .map_err(|e| io("一覧を読めません", e))?
        .into_iter()
        .map(|f| f.name)
        .collect();
    for old in files_to_prune(&names, keep) {
        if let Err(e) = std::fs::remove_file(dir.join(&old)) {
            tracing::warn!(error = %e, file = %old, "failed to prune old backup");
        }
    }
    Ok(BackupFile {
        name,
        size,
        created_at: at,
    })
}

async fn write_copy(pool: &SqlitePool, tmp: &Path) -> AppResult<()> {
    sqlx::query("VACUUM INTO ?")
        .bind(tmp.to_string_lossy().to_string())
        .execute(pool)
        .await?;
    verify(tmp).await
}

/// 書き出したファイルを開いて、壊れていないか確かめる（`PRAGMA integrity_check`）。
async fn verify(path: &Path) -> AppResult<()> {
    use sqlx::Connection;
    let opts = sqlx::sqlite::SqliteConnectOptions::new()
        .filename(path)
        .read_only(true);
    let mut conn = sqlx::SqliteConnection::connect_with(&opts).await?;
    let result: String = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_one(&mut conn)
        .await?;
    if result != "ok" {
        return Err(AppError::Internal(anyhow::anyhow!(
            "バックアップの確認に失敗しました: {result}"
        )));
    }
    Ok(())
}

/// 自分だけが読める権限にする（macOS・Linux。できなくても続ける）。
fn restrict(path: &Path, mode: u32) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
    }
    #[cfg(not(unix))]
    let _ = (path, mode);
}

/// 置き場所にあるバックアップ（新しい順）。
pub fn list_files(dir: &Path) -> std::io::Result<Vec<BackupFile>> {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut out: Vec<BackupFile> = entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            let created_at = parse_file_name(&name)?;
            let meta = e.metadata().ok().filter(std::fs::Metadata::is_file)?;
            Some(BackupFile {
                name,
                size: meta.len(),
                created_at,
            })
        })
        .collect();
    out.sort_by(|a, b| {
        b.created_at
            .cmp(&a.created_at)
            .then_with(|| b.name.cmp(&a.name))
    });
    Ok(out)
}

/// 置き場所（`BACKUP_DIR` か、DB のあるフォルダの `backups/`）。
pub fn backup_dir(database_url: &str, override_dir: Option<&str>) -> PathBuf {
    if let Some(d) = override_dir.map(str::trim).filter(|d| !d.is_empty()) {
        return PathBuf::from(d);
    }
    let path = database_url
        .strip_prefix("sqlite://")
        .or_else(|| database_url.strip_prefix("sqlite:"))
        .unwrap_or(database_url);
    let path = path.split('?').next().unwrap_or(path);
    let parent = Path::new(path)
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    parent.join("backups")
}

// ───────────── 毎日の実行 ─────────────

/// 設定を見る間隔（時刻を変えたらすぐ次の予定に変わる）
const TICK: std::time::Duration = std::time::Duration::from_secs(30);

/// 毎日の時刻にバックアップを動かす。
pub fn spawn_scheduler(state: AppState) {
    tokio::spawn(async move {
        // 次の予定（設定の時刻が変わったら引き直す）
        let mut plan: Option<(String, i64)> = None;
        loop {
            tokio::time::sleep(TICK).await;
            let settings = match load_settings(&state.db).await {
                Ok(s) => s,
                Err(e) => {
                    tracing::warn!(error = %e, "backup: failed to load settings");
                    continue;
                }
            };
            let Some((h, m)) = parse_hhmm(&settings.time).filter(|_| settings.enabled) else {
                plan = None;
                continue;
            };
            let now = now_secs();
            let due = match &plan {
                Some((time, at)) if *time == settings.time => *at,
                _ => next_run(now, h, m),
            };
            if now < due {
                plan = Some((settings.time.clone(), due));
                continue;
            }
            record(&state, run(&state, now, settings.keep).await);
            plan = Some((settings.time.clone(), next_run(now_secs(), h, m)));
        }
    });
}

async fn run(state: &AppState, now: i64, keep: u32) -> Result<BackupFile, String> {
    run_backup(&state.db, &state.config.backup_dir, now, keep)
        .await
        .map_err(|e| e.to_string())
}

fn record(state: &AppState, result: Result<BackupFile, String>) {
    let last = match result {
        Ok(f) => {
            tracing::info!(file = %f.name, bytes = f.size, "backup done");
            LastRun {
                at: f.created_at,
                ok: true,
                message: f.name,
            }
        }
        Err(e) => {
            tracing::error!(error = %e, "backup failed");
            LastRun {
                at: now_secs(),
                ok: false,
                message: e,
            }
        }
    };
    if let Ok(mut g) = state.backup_last.lock() {
        *g = Some(last);
    }
}

// ───────────── API（管理者だけ） ─────────────

async fn status(state: &AppState) -> AppResult<BackupStatus> {
    let settings = load_settings(&state.db).await?;
    let next_run_at = parse_hhmm(&settings.time)
        .filter(|_| settings.enabled)
        .map(|(h, m)| next_run(now_secs(), h, m));
    Ok(BackupStatus {
        settings,
        dir: state.config.backup_dir.display().to_string(),
        files: list_files(&state.config.backup_dir).map_err(|e| AppError::Internal(e.into()))?,
        next_run_at,
        last: state.backup_last.lock().ok().and_then(|g| g.clone()),
    })
}

/// `GET /api/backup`
pub async fn get_backup(
    State(state): State<AppState>,
    user: CurrentUser,
) -> AppResult<Json<BackupStatus>> {
    user.require_admin()?;
    Ok(Json(status(&state).await?))
}

/// `PUT /api/backup` — 毎日の時刻・残す数・使うかを決める。
pub async fn put_backup(
    State(state): State<AppState>,
    user: CurrentUser,
    body: Result<Json<BackupSettings>, axum::extract::rejection::JsonRejection>,
) -> AppResult<Json<BackupStatus>> {
    user.require_admin()?;
    let Json(req) =
        body.map_err(|e| AppError::BadRequest(format!("リクエストを解釈できません: {e}")))?;
    save_settings(&state.db, &req).await?;
    tracing::info!(user = %user.name, "backup settings changed");
    Ok(Json(status(&state).await?))
}

/// `POST /api/backup/run` — 今すぐバックアップする。
pub async fn post_run(
    State(state): State<AppState>,
    user: CurrentUser,
) -> AppResult<Json<BackupStatus>> {
    user.require_admin()?;
    let keep = load_settings(&state.db).await?.keep;
    let result = run(&state, now_secs(), keep).await;
    record(&state, result.clone());
    result.map_err(|e| AppError::Internal(anyhow::anyhow!(e)))?;
    Ok(Json(status(&state).await?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use paper_reader_shared::backup::file_name;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("yomu-backup-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    /// ファイルの DB で試す（VACUUM INTO は :memory: では使えない）。
    async fn file_pool(dir: &Path) -> SqlitePool {
        std::fs::create_dir_all(dir).unwrap();
        let url = format!("sqlite://{}?mode=rwc", dir.join("app.db").display());
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(2)
            .connect(&url)
            .await
            .unwrap();
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();
        pool
    }

    #[tokio::test]
    async fn settings_default_save_and_reject_bad_values() {
        let d = tmp("settings");
        let pool = file_pool(&d).await;
        assert_eq!(
            load_settings(&pool).await.unwrap(),
            BackupSettings::default()
        );
        let saved = save_settings(
            &pool,
            &BackupSettings {
                enabled: false,
                time: "04:30".into(),
                keep: 3,
            },
        )
        .await
        .unwrap();
        assert_eq!(load_settings(&pool).await.unwrap(), saved);
        assert!(
            save_settings(
                &pool,
                &BackupSettings {
                    time: "99:99".into(),
                    ..Default::default()
                }
            )
            .await
            .is_err()
        );
        // 壊れた保存値は既定に戻す
        sqlx::query("UPDATE app_settings SET value = 'not json'")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            load_settings(&pool).await.unwrap(),
            BackupSettings::default()
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn backup_copies_every_table_and_passes_integrity_check() {
        let d = tmp("run");
        let pool = file_pool(&d).await;
        sqlx::query("INSERT INTO users (id, name, password_hash, is_admin, created_at) VALUES (1, 'alice', 'x', 0, 0)")
            .execute(&pool)
            .await
            .unwrap();
        let out = d.join("backups");
        let f = run_backup(&pool, &out, 1_797_303_600, 7).await.unwrap();
        assert_eq!(f.name, "app-20261215-120000.db");
        assert!(f.size > 0);
        // 一時ファイルは残らない
        let names: Vec<String> = std::fs::read_dir(&out)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into())
            .collect();
        assert_eq!(names, vec![f.name.clone()]);
        // 開いて中身を確かめる（後から足したテーブルも入っている）
        let copy = sqlx::sqlite::SqlitePoolOptions::new()
            .connect(&format!("sqlite://{}?mode=ro", out.join(&f.name).display()))
            .await
            .unwrap();
        let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
            .fetch_one(&copy)
            .await
            .unwrap();
        assert_eq!(n, 1);
        for table in ["groups", "library_trees", "paper_origins", "app_settings"] {
            let c: i64 =
                sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT COUNT(*) FROM {table}")))
                    .fetch_one(&copy)
                    .await
                    .unwrap();
            assert_eq!(c, 0, "{table}");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&out).unwrap().permissions().mode() & 0o777,
                0o700
            );
            assert_eq!(
                std::fs::metadata(out.join(&f.name))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn old_backups_are_pruned_but_other_files_are_kept() {
        let d = tmp("prune");
        let pool = file_pool(&d).await;
        let out = d.join("backups");
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(out.join("README.txt"), "keep me").unwrap();
        for day in 1..=4 {
            std::fs::write(out.join(format!("app-2026120{day}-030000.db")), "x").unwrap();
        }
        run_backup(&pool, &out, 1_797_303_600, 2).await.unwrap();
        let files = list_files(&out).unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].name, "app-20261215-120000.db", "新しい順");
        assert_eq!(files[1].name, "app-20261204-030000.db");
        assert!(out.join("README.txt").exists());
        assert!(
            files
                .iter()
                .all(|f| parse_file_name(&f.name) == Some(f.created_at))
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn a_second_backup_in_the_same_second_does_not_overwrite() {
        let d = tmp("same");
        let pool = file_pool(&d).await;
        let out = d.join("backups");
        let a = run_backup(&pool, &out, 1_797_303_600, 7).await.unwrap();
        let b = run_backup(&pool, &out, 1_797_303_600, 7).await.unwrap();
        assert_ne!(a.name, b.name);
        assert_eq!(list_files(&out).unwrap().len(), 2);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn backup_dir_follows_the_database_folder_unless_overridden() {
        assert_eq!(
            backup_dir("sqlite://data/app.db", None),
            PathBuf::from("data/backups")
        );
        assert_eq!(
            backup_dir("sqlite:///Users/x/app/data/app.db?mode=rwc", None),
            PathBuf::from("/Users/x/app/data/backups")
        );
        assert_eq!(
            backup_dir("sqlite://data/app.db", Some("/mnt/b")),
            PathBuf::from("/mnt/b")
        );
        assert_eq!(
            backup_dir("sqlite://data/app.db", Some("  ")),
            PathBuf::from("data/backups")
        );
        let _ = (
            file_name(0),
            parse_hhmm("00:00"),
            next_run(0, 0, 0),
            files_to_prune(&[], 1),
            normalize_settings(&BackupSettings::default()),
        );
    }

    #[tokio::test]
    async fn half_written_files_are_cleaned_up() {
        let d = tmp("stale");
        let pool = file_pool(&d).await;
        let out = d.join("out");
        std::fs::create_dir_all(&out).unwrap();
        let stale = format!(".{}.tmp", file_name(1_797_000_000));
        std::fs::write(out.join(&stale), "half").unwrap();
        // 自分が作ったのではない一時ファイルは触らない
        std::fs::write(out.join(".other.tmp"), "keep").unwrap();
        run_backup(&pool, &out, 1_797_303_600, 7).await.unwrap();
        assert!(!out.join(&stale).exists());
        assert!(out.join(".other.tmp").exists());
        // 書き出しに失敗しても、書きかけを残さない
        pool.close().await;
        assert!(run_backup(&pool, &out, 1_797_400_000, 7).await.is_err());
        let left = std::fs::read_dir(&out)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .count();
        assert_eq!(left, 1);
        let _ = std::fs::remove_dir_all(&d);
    }
}
