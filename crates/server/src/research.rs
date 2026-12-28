//! 調査の記録（`/api/agent/research`）と、取り込みを元に戻す操作。

use paper_reader_shared::agent::{Research, ResearchPaper, ResearchStart, UndoResult};
use paper_reader_shared::ai_import::ImportItemResult;
use sqlx::SqlitePool;

use crate::error::AppResult;

pub async fn start(_: &SqlitePool, _: i64, _: &ResearchStart) -> AppResult<i64> {
    todo!()
}
pub async fn add_paper(_: &SqlitePool, _: i64, _: i64, _: &ResearchPaper) -> AppResult<ImportItemResult> {
    todo!()
}
pub async fn undo(_: &SqlitePool, _: i64, _: i64) -> AppResult<UndoResult> {
    todo!()
}
pub async fn get(_: &SqlitePool, _: i64, _: i64) -> AppResult<Research> {
    todo!()
}

#[cfg(test)]
mod tests {
    use super::*;
    use paper_reader_shared::agent::{Decision, SkippedPaper};
    use paper_reader_shared::ai_import::ImportPaper;

    async fn pool() -> SqlitePool {
        crate::test_db::with_users(&[(1, "a", false), (2, "b", false)]).await
    }

    fn begin() -> ResearchStart {
        ResearchStart {
            ai: "Claude".into(),
            purpose: "固体電解質".into(),
            summary: "まとめ".into(),
            skipped: vec![SkippedPaper {
                id: "2301.00009".into(),
                title: "Old".into(),
                reason: "古い".into(),
                by_user: true,
            }],
        }
    }

    fn paper(id: &str) -> ResearchPaper {
        ResearchPaper {
            paper: ImportPaper {
                id: id.into(),
                title: format!("T {id}"),
                tags: vec!["電池".into()],
                note: "要点".into(),
                ..Default::default()
            },
            reason: "新しい".into(),
        }
    }

    async fn library(pool: &SqlitePool) -> Vec<String> {
        crate::my_library::list_items(pool, 1)
            .await
            .unwrap()
            .into_iter()
            .map(|i| i.paper_id)
            .collect()
    }

    async fn count(pool: &SqlitePool, table: &str) -> i64 {
        sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT COUNT(*) FROM {table}")))
            .fetch_one(pool)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn records_adopted_and_skipped_papers() {
        let pool = pool().await;
        let id = start(&pool, 1, &begin()).await.unwrap();
        let r = add_paper(&pool, 1, id, &paper("2301.00001v2")).await.unwrap();
        assert!(r.ok, "{}", r.message);
        let bad = add_paper(&pool, 1, id, &paper("../etc")).await.unwrap();
        assert!(!bad.ok);
        let got = get(&pool, 1, id).await.unwrap();
        let d: Vec<_> = got.items.iter().map(|i| (i.decision, i.key.as_str())).collect();
        assert_eq!(d, [(Decision::Adopted, "2301.00001"), (Decision::SkippedByUser, "2301.00009")]);
        assert_eq!(got.items[0].reason, "新しい");
        // ほかの人の調査は、読むことも足すこともできない
        assert!(get(&pool, 2, id).await.is_err());
        assert!(add_paper(&pool, 2, id, &paper("2301.00002")).await.is_err());
        assert!(undo(&pool, 2, id).await.is_err());
    }

    #[tokio::test]
    async fn undo_removes_only_what_the_import_added() {
        let pool = pool().await;
        // 前からあった論文（タグとメモつき）
        crate::my_library::put_item(&pool, 1, "2301.00002", "mine", &[], 100).await.unwrap();
        crate::my_library::set_tags(&pool, 1, "2301.00002", &["前から".into()], 100).await.unwrap();
        crate::notes::upsert(&pool, 1, "2301.00002", "自分のメモ", false, 1).await.unwrap();
        let id = start(&pool, 1, &begin()).await.unwrap();
        for p in ["2301.00001", "2301.00002"] {
            assert!(add_paper(&pool, 1, id, &paper(p)).await.unwrap().ok);
        }
        let r = undo(&pool, 1, id).await.unwrap();
        assert_eq!((r.removed, r.kept), (1, 1));
        assert_eq!(library(&pool).await, ["2301.00002"]);
        assert_eq!(count(&pool, "paper_tags").await, 1);
        assert_eq!(count(&pool, "paper_notes").await, 1);
        assert_eq!(count(&pool, "paper_origins").await, 0);
        // 記録は残る。2 回は戻せない
        assert!(get(&pool, 1, id).await.unwrap().undone_at > 0);
        assert!(undo(&pool, 1, id).await.is_err());
        assert!(add_paper(&pool, 1, id, &paper("2301.00003")).await.is_err());
    }

    #[tokio::test]
    async fn undo_keeps_what_the_user_changed_afterwards() {
        let pool = pool().await;
        let id = start(&pool, 1, &begin()).await.unwrap();
        add_paper(&pool, 1, id, &paper("2301.00001")).await.unwrap();
        crate::notes::upsert(&pool, 1, "2301.00001", "書き直したメモ", false, 9).await.unwrap();
        let r = undo(&pool, 1, id).await.unwrap();
        assert_eq!((r.removed, r.kept), (0, 1));
        assert_eq!(library(&pool).await, ["2301.00001"]);
        assert_eq!(count(&pool, "paper_notes").await, 1);
    }
}
