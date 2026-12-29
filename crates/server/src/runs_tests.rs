use paper_reader_shared::agent_run::{RunPhase, stage};
use paper_reader_shared::sheaf::{SheafPaper, SheafPut, SheafUpdate};
use paper_reader_shared::sheaf_body::{DraftPaper, QuoteCheck, SheafCell, SheafColumn, SheafDraft};

use super::*;
use crate::groups::tests::{pool, user};

async fn sheaf(pool: &SqlitePool, uid: i64) -> i64 {
    let put = SheafPut {
        name: "電池".into(),
        note: String::new(),
    };
    let id = crate::sheaves::create(pool, uid, &put).await.unwrap();
    let req = SheafUpdate {
        add_papers: vec![SheafPaper {
            key: "2401.00001".into(),
            title: "A".into(),
            ..Default::default()
        }],
        ai: Some(true),
        ..Default::default()
    };
    crate::sheaves::update(pool, &user(uid, false), id, &req)
        .await
        .unwrap();
    id
}

#[tokio::test]
async fn what_an_outside_ai_does_becomes_one_run_until_it_finishes() {
    let pool = pool().await;
    let id = sheaf(&pool, 1).await;
    let a = current(&pool, 1, id, "Claude", 1_000).await.unwrap();
    note(
        &pool,
        a,
        1_500,
        RunEvent::Reading {
            key: "2401.00001".into(),
        },
    )
    .await
    .unwrap();
    // 続きの操作は同じ記録に入る。ほかの AI は別の記録
    assert_eq!(current(&pool, 1, id, "Claude", 2_000).await.unwrap(), a);
    assert_ne!(current(&pool, 1, id, "Copilot", 2_000).await.unwrap(), a);
    note(&pool, a, 3_000, RunEvent::Ready).await.unwrap();
    // 直しを頼まれて続けたときは、新しい記録になる
    assert_ne!(current(&pool, 1, id, "Claude", 4_000).await.unwrap(), a);
    let runs = list(&pool, 1, id).await.unwrap();
    let first = runs.iter().find(|r| r.id == a).unwrap();
    assert_eq!(first.entries[0].at, 500);
    assert!(first.ended());
}

#[tokio::test]
async fn the_last_time_of_each_ai_is_known_only_to_its_owner() {
    let pool = pool().await;
    let id = sheaf(&pool, 1).await;
    begin(&pool, 1, id, "Claude", 1_000).await.unwrap();
    begin(&pool, 1, id, "Claude", 9_000).await.unwrap();
    let got = seen(&pool, 1).await.unwrap();
    assert_eq!((got.len(), got[0].ai.as_str(), got[0].at), (1, "Claude", 9));
    assert!(seen(&pool, 2).await.unwrap().is_empty());
}

#[tokio::test]
async fn a_run_left_alone_for_long_is_not_continued() {
    let pool = pool().await;
    let id = sheaf(&pool, 1).await;
    let a = current(&pool, 1, id, "Claude", 0).await.unwrap();
    let later = CONTINUE_MS + 1;
    assert_ne!(current(&pool, 1, id, "Claude", later).await.unwrap(), a);
}

#[tokio::test]
async fn runs_belong_to_one_person_and_old_ones_go_away() {
    let pool = pool().await;
    let id = sheaf(&pool, 1).await;
    for i in 0..(KEEP_RUNS + 3) {
        begin(&pool, 1, id, "AI", i * 10).await.unwrap();
    }
    assert_eq!(list(&pool, 1, id).await.unwrap().len(), KEEP_RUNS as usize);
    assert!(list(&pool, 2, id).await.unwrap().is_empty());
    crate::sheaves::delete(&pool, 1, id).await.unwrap();
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM agent_runs")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 0);
}

#[tokio::test]
async fn a_restart_closes_the_runs_of_this_server() {
    let pool = pool().await;
    let id = sheaf(&pool, 1).await;
    let mine = begin(&pool, 1, id, LOCAL_AI, 0).await.unwrap();
    let outside = begin(&pool, 1, id, "Claude", 0).await.unwrap();
    close_orphans(&pool, 5_000).await.unwrap();
    let runs = list(&pool, 1, id).await.unwrap();
    let ended = |x: i64| runs.iter().find(|r| r.id == x).unwrap().ended();
    assert!(ended(mine) && !ended(outside));
}

#[test]
fn a_draft_is_shown_as_what_was_really_kept() {
    let cell = |paper: &str, value: &str, check| SheafCell {
        paper: paper.into(),
        column: "値".into(),
        value: value.into(),
        check,
        ..Default::default()
    };
    let sent = SheafDraft {
        columns: vec![SheafColumn {
            name: "値".into(),
            hint: String::new(),
        }],
        papers: vec![DraftPaper {
            paper: paper_reader_shared::ai_import::ImportPaper {
                id: "arXiv:2401.00002v1".into(),
                title: "B".into(),
                ..Default::default()
            },
            reason: "r".into(),
        }],
        cells: vec![
            cell("2401.00001", "9.4", QuoteCheck::Matched),
            cell("9999.99999", "1", QuoteCheck::NoQuote),
        ],
        conclusion: Some("結論".into()),
        ..Default::default()
    };
    // サーバーに残ったのは 1 マスだけで、引用は合わなかった
    let kept = SheafDraft {
        cells: vec![cell("2401.00001", "9.4", QuoteCheck::Missing)],
        papers: sent.papers.clone(),
        ..Default::default()
    };
    let entries: Vec<_> = draft_events(&sent, &kept, true)
        .into_iter()
        .map(|event| paper_reader_shared::agent_run::RunEntry { at: 0, event })
        .collect();
    let s = stage(&entries, 0);
    assert_eq!(s.cells.len(), 1);
    assert!(!s.cells[0].sure);
    assert_eq!(s.papers.len(), 2);
    assert_eq!(s.phase, RunPhase::Review);
    assert_eq!(s.conclusion, "結論");
}

#[tokio::test]
async fn two_requests_at_once_start_only_one_run() {
    let pool = pool().await;
    let id = sheaf(&pool, 1).await;
    let first = begin_inside(&pool, 1, id, LOCAL_AI, 1_000).await.unwrap();
    assert!(first.is_some());
    assert!(
        begin_inside(&pool, 1, id, COPILOT_AI, 1_001)
            .await
            .unwrap()
            .is_none()
    );
    note(&pool, first.unwrap(), 2_000, RunEvent::Ready)
        .await
        .unwrap();
    assert!(
        begin_inside(&pool, 1, id, COPILOT_AI, 3_000)
            .await
            .unwrap()
            .is_some()
    );
}
