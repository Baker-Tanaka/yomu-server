use super::*;
use crate::groups::tests::{pool, user};
use paper_reader_shared::agent::Decision;
use paper_reader_shared::ai_import::ImportPaper;
use paper_reader_shared::governance::Secrecy;
use paper_reader_shared::sheaf::{SheafPaper, SheafPut, SheafUpdate};
use paper_reader_shared::sheaf_body::{
    DraftPaper, LineageNode, QuoteCheck, SheafCell, SheafColumn, SheafLineage,
};
use paper_reader_shared::sheaf_graph::{GraphNode, SheafGraph};

async fn sheaf(pool: &SqlitePool, ai: bool) -> i64 {
    let id = crate::sheaves::create(
        pool,
        1,
        &SheafPut {
            name: "電解質".into(),
            note: String::new(),
        },
    )
    .await
    .unwrap();
    let req = SheafUpdate {
        ai: Some(ai),
        add_papers: vec![SheafPaper {
            key: "2301.00001".into(),
            title: "Old".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    crate::sheaves::update(pool, &user(1, false), id, &req)
        .await
        .unwrap();
    id
}

fn paper(id: &str) -> DraftPaper {
    DraftPaper {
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

fn cell(paper: &str, value: &str, quote: &str) -> SheafCell {
    SheafCell {
        paper: paper.into(),
        column: "伝導度".into(),
        value: value.into(),
        quote: quote.into(),
        // AI が勝手に「確認済み」にしても、効かない
        confirmed: true,
        check: QuoteCheck::Matched,
        ..Default::default()
    }
}

fn put(id: i64) -> AgentDraftPut {
    AgentDraftPut {
        sheaf_id: id,
        finish: true,
        draft: SheafDraft {
            ai: "Claude".into(),
            conclusion: Some("硫化物系が有望".into()),
            columns: vec![SheafColumn {
                name: "伝導度".into(),
                hint: String::new(),
            }],
            cells: vec![
                cell("2301.00001", "9.4 mS/cm", "ionic conductivity of 9.4 mS/cm"),
                cell("2301.00002", "3 mS/cm", ""),
                cell("2301.09999", "1", ""),
            ],
            papers: vec![paper("2301.00002v2"), paper("../etc")],
            ..Default::default()
        },
    }
}

async fn text(pool: &SqlitePool, key: &str, text: &str) {
    sqlx::query(
        "INSERT INTO doc_passages (user_id, item_key, seq, loc, text) VALUES (1, ?, 0, 1, ?)",
    )
    .bind(key)
    .bind(text)
    .execute(pool)
    .await
    .unwrap();
}

async fn library(pool: &SqlitePool) -> usize {
    crate::my_library::list_items(pool, 1).await.unwrap().len()
}

fn all() -> DraftApply {
    DraftApply {
        skip: Some(vec![]),
        seq: 0,
        rev: None,
    }
}

#[tokio::test]
async fn nothing_changes_until_the_draft_is_applied() {
    let pool = pool().await;
    let me = user(1, false);
    let id = sheaf(&pool, true).await;
    text(
        &pool,
        "2301.00001",
        "It has an ionic conductivity of 9.4 mS/cm.",
    )
    .await;
    let w = write(&pool, &me, put(id)).await.unwrap();
    // 読めない ID と、Sheaf に無い論文のマスは断り、理由を返す
    assert_eq!(w.rejected.len(), 2, "{:?}", w.rejected);
    let c = &w.state.draft.cells;
    assert_eq!(c.len(), 2);
    assert_eq!(c[0].check, QuoteCheck::Matched);
    assert_eq!(c[1].check, QuoteCheck::NoQuote);
    assert!(c.iter().all(|c| c.by_ai && !c.confirmed));
    // 本物は変わっていない
    let (body, rev) = load_body(&pool, id).await.unwrap();
    assert_eq!((body, rev), (SheafBody::default(), 0));
    assert_eq!(library(&pool).await, 0);

    let r = apply_draft(&pool, &me, id, &all()).await.unwrap();
    assert_eq!((r.papers, r.failed.len()), (1, 0));
    let (body, rev) = load_body(&pool, id).await.unwrap();
    assert_eq!((body.conclusion.as_str(), rev), ("硫化物系が有望", 1));
    assert_eq!(body.cells.len(), 2);
    assert_eq!(library(&pool).await, 1);
    let info = crate::sheaves::list(&pool, &me).await.unwrap();
    assert_eq!(info[0].papers.len(), 2);
    assert!(load_draft(&pool, 1, id).await.unwrap().is_none());
    assert!(apply_draft(&pool, &me, id, &all()).await.is_err());
}

#[tokio::test]
async fn revisions_go_back_and_forth_before_applying() {
    let pool = pool().await;
    let me = user(1, false);
    let id = sheaf(&pool, true).await;
    write(&pool, &me, put(id)).await.unwrap();
    revise(&pool, &me, id, "結論を短く").await.unwrap();
    let s = load_draft(&pool, 1, id).await.unwrap().unwrap().0;
    assert_eq!(
        (s.request.as_str(), s.ready, s.revision),
        ("結論を短く", false, 1)
    );
    let mut second = put(id);
    second.draft = SheafDraft {
        ai: "Claude".into(),
        conclusion: Some("短い結論".into()),
        // 要らないと言われた論文は、見送りに入れると下書きから消える
        skipped: vec![paper_reader_shared::agent::SkippedPaper {
            id: "2301.00002".into(),
            title: "T".into(),
            reason: "範囲外".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let s = write(&pool, &me, second).await.unwrap().state;
    assert_eq!((s.revision, s.history.len()), (2, 1));
    assert!(s.draft.papers.is_empty());
    assert_eq!(s.draft.cells.len(), 1, "見送った論文のマスも消える");
    // 前の案に戻せる
    restore(&pool, &me, id, 1).await.unwrap();
    let s = load_draft(&pool, 1, id).await.unwrap().unwrap().0;
    assert_eq!(s.draft.conclusion.as_deref(), Some("硫化物系が有望"));
    assert!(s.ready);
    discard(&pool, &me, id).await.unwrap();
    assert!(load_draft(&pool, 1, id).await.unwrap().is_none());
    assert_eq!(library(&pool).await, 0);
}

#[tokio::test]
async fn only_picked_changes_are_applied_and_user_edits_are_kept() {
    let pool = pool().await;
    let me = user(1, false);
    let id = sheaf(&pool, true).await;
    write(&pool, &me, put(id)).await.unwrap();
    // 下書きのあとに、利用者が結論を書いた
    let mine = SheafBody {
        conclusion: "自分の結論".into(),
        ..Default::default()
    };
    save_body(
        &pool,
        &me,
        id,
        &SheafBodyPut {
            body: mine.clone(),
            rev: 0,
        },
    )
    .await
    .unwrap();
    assert!(
        save_body(&pool, &me, id, &SheafBodyPut { body: mine, rev: 0 })
            .await
            .is_err(),
        "古い画面からの上書きは断る"
    );
    // 選ばずに反映すると、ぶつかる所は残す
    let r = apply_draft(
        &pool,
        &me,
        id,
        &DraftApply {
            skip: None,
            seq: 0,
            rev: None,
        },
    )
    .await
    .unwrap();
    let (body, _) = load_body(&pool, id).await.unwrap();
    assert_eq!(body.conclusion, "自分の結論");
    assert_eq!(r.papers, 1);

    // 外した論文は、自分の見送りとして残る
    write(&pool, &me, {
        let mut p = put(id);
        p.draft.papers = vec![paper("2301.00003")];
        p
    })
    .await
    .unwrap();
    let skip = DraftApply {
        skip: Some(vec!["paper:2301.00003".into()]),
        seq: 0,
        rev: None,
    };
    let r = apply_draft(&pool, &me, id, &skip).await.unwrap();
    let h = crate::research::get(&pool, 1, r.research_id).await.unwrap();
    assert!(
        h.items
            .iter()
            .any(|i| i.key == "2301.00003" && i.decision == Decision::SkippedByUser)
    );
}

#[tokio::test]
async fn a_draft_that_changed_meanwhile_is_not_applied() {
    let pool = pool().await;
    let me = user(1, false);
    let id = sheaf(&pool, true).await;
    write(&pool, &me, put(id)).await.unwrap();
    let seen = load_draft(&pool, 1, id).await.unwrap().unwrap().1;
    write(&pool, &me, put(id)).await.unwrap();
    let old = DraftApply {
        skip: Some(vec![]),
        seq: seen,
        rev: None,
    };
    assert!(apply_draft(&pool, &me, id, &old).await.is_err());
}

#[tokio::test]
async fn undo_takes_back_one_round() {
    let pool = pool().await;
    let me = user(1, false);
    let id = sheaf(&pool, true).await;
    let mut p = put(id);
    p.draft.lineage = Some(SheafLineage {
        title: "系譜".into(),
        papers: vec![
            LineageNode {
                id: "2301.00001".into(),
                short: "A".into(),
                ..Default::default()
            },
            LineageNode {
                id: "2301.00002".into(),
                short: "B".into(),
                ..Default::default()
            },
        ],
        ..Default::default()
    });
    let w = write(&pool, &me, p).await.unwrap();
    assert!(w.state.draft.lineage.is_some(), "{:?}", w.rejected);
    let r = apply_draft(&pool, &me, id, &all()).await.unwrap();
    let info = crate::sheaves::list(&pool, &me).await.unwrap();
    assert_eq!(info[0].items.len(), 1, "系統図も Sheaf に入る");
    assert_eq!(info[0].items[0].title, "系譜");
    undo(&pool, &me, r.research_id).await.unwrap();
    let (body, _) = load_body(&pool, id).await.unwrap();
    assert_eq!(body, SheafBody::default());
    let info = crate::sheaves::list(&pool, &me).await.unwrap();
    assert_eq!((info[0].papers.len(), info[0].items.len()), (1, 0));
    assert_eq!(library(&pool).await, 0);
    assert!(undo(&pool, &me, r.research_id).await.is_err());
}

#[tokio::test]
async fn ai_writes_only_where_the_user_allowed_it() {
    let pool = pool().await;
    let me = user(1, false);
    let off = sheaf(&pool, false).await;
    assert!(write(&pool, &me, put(off)).await.is_err());
    let on = sheaf(&pool, true).await;
    let other = user(2, false);
    assert!(write(&pool, &other, put(on)).await.is_err());
    write(&pool, &me, put(on)).await.unwrap();
    assert!(apply_draft(&pool, &other, on, &all()).await.is_err());
    assert!(revise(&pool, &other, on, "x").await.is_err());
    assert!(discard(&pool, &other, on).await.is_err());
    // 社外秘の論文のマスは、Sheaf に無い論文と同じ断り方をする
    crate::secrecy::set(&pool, 1, "2301.00001", Some(Secrecy::Confidential))
        .await
        .unwrap();
    let w = write(&pool, &me, put(on)).await.unwrap();
    let why = |k: &str| {
        w.rejected
            .iter()
            .find(|r| r.starts_with(k))
            .map(|r| r.replace(k, ""))
    };
    assert!(why("2301.00001").is_some());
    assert_eq!(why("2301.00001"), why("2301.09999"));
}

#[tokio::test]
async fn shared_sheaves_are_read_only_and_hide_confidential_papers() {
    let pool = pool().await;
    let me = user(1, false);
    let other = user(2, false);
    let id = sheaf(&pool, true).await;
    write(&pool, &me, put(id)).await.unwrap();
    apply_draft(&pool, &me, id, &all()).await.unwrap();
    assert!(detail(&pool, &other, id).await.is_err());
    let share = SheafUpdate {
        shared: Some(true),
        ..Default::default()
    };
    crate::sheaves::update(&pool, &me, id, &share)
        .await
        .unwrap();
    write(&pool, &me, put(id)).await.unwrap();
    let d = detail(&pool, &other, id).await.unwrap();
    assert_eq!(d.body.conclusion, "硫化物系が有望");
    // 下書きと履歴は、持ち主だけ
    assert!(d.draft.is_none() && d.history.is_empty());
    let list = crate::sheaves::list(&pool, &other).await.unwrap();
    assert!(!list[0].mine && list[0].papers.len() == 2);
    let put_body = SheafBodyPut {
        body: SheafBody::default(),
        rev: d.rev,
    };
    assert!(save_body(&pool, &other, id, &put_body).await.is_err());
    crate::secrecy::set(&pool, 1, "2301.00001", Some(Secrecy::Secret))
        .await
        .unwrap();
    let d = detail(&pool, &other, id).await.unwrap();
    assert!(d.body.conclusion.is_empty() && d.withheld);
    assert_eq!(d.body.cells.len(), 1);
    let list = crate::sheaves::list(&pool, &other).await.unwrap();
    assert_eq!(list[0].papers.len(), 1);
    assert_eq!(detail(&pool, &me, id).await.unwrap().body.cells.len(), 2);
}

/// 利用者が自分で書いた結論は、下書きより前のものでも、そのまま反映しても残る。
#[tokio::test]
async fn a_conclusion_the_user_wrote_survives_the_default_apply() {
    let pool = pool().await;
    let me = user(1, false);
    let id = sheaf(&pool, true).await;
    let mine = SheafBody {
        conclusion: "自分の結論".into(),
        ..Default::default()
    };
    save_body(&pool, &me, id, &SheafBodyPut { body: mine, rev: 0 })
        .await
        .unwrap();
    write(&pool, &me, put(id)).await.unwrap();
    let d = detail(&pool, &me, id).await.unwrap();
    let seq = d.seq;
    // 見ていた中身から変わっていたら、反映しない
    let stale = DraftApply {
        skip: Some(vec![]),
        seq,
        rev: Some(d.rev - 1),
    };
    assert!(apply_draft(&pool, &me, id, &stale).await.is_err());
    let keep = DraftApply {
        skip: None,
        seq,
        rev: Some(d.rev),
    };
    apply_draft(&pool, &me, id, &keep).await.unwrap();
    assert_eq!(
        load_body(&pool, id).await.unwrap().0.conclusion,
        "自分の結論"
    );
}

/// 社外秘の本文は、下書きの照合でも読まない（本文を探れないようにする）。
#[tokio::test]
async fn confidential_text_is_never_used_to_check_a_quote() {
    let pool = pool().await;
    let me = user(1, false);
    let id = sheaf(&pool, true).await;
    text(
        &pool,
        "2301.00002",
        "It has an ionic conductivity of 9.4 mS/cm.",
    )
    .await;
    crate::secrecy::set(&pool, 1, "2301.00002", Some(Secrecy::Confidential))
        .await
        .unwrap();
    let mut p = put(id);
    p.draft.cells = vec![cell(
        "2301.00002",
        "9.4 mS/cm",
        "ionic conductivity of 9.4 mS/cm",
    )];
    let w = write(&pool, &me, p).await.unwrap();
    assert!(
        w.state
            .draft
            .cells
            .iter()
            .all(|c| c.check == QuoteCheck::NoText),
        "{:?}",
        w.state.draft.cells
    );
}

/// 持ち主の応答には、書き出しに印を付けるための社外秘の鍵が入る。
#[tokio::test]
async fn the_owner_learns_which_papers_are_confidential() {
    let pool = pool().await;
    let me = user(1, false);
    let id = sheaf(&pool, true).await;
    crate::secrecy::set(&pool, 1, "2301.00001", Some(Secrecy::Secret))
        .await
        .unwrap();
    let d = detail(&pool, &me, id).await.unwrap();
    assert_eq!(d.secret, vec!["2301.00001".to_string()]);
}

/// 元に戻したあと、Sheaf にある論文はマイライブラリにもある（片方だけ残さない）。
#[tokio::test]
async fn undo_keeps_the_sheaf_and_the_library_in_step() {
    let pool = pool().await;
    let me = user(1, false);
    let id = sheaf(&pool, true).await;
    let r = {
        write(&pool, &me, put(id)).await.unwrap();
        apply_draft(&pool, &me, id, &all()).await.unwrap()
    };
    // 反映のあとに、利用者がそのマスを直した（マスは残る）
    let (mut body, rev) = load_body(&pool, id).await.unwrap();
    for c in &mut body.cells {
        if c.paper == "2301.00002" {
            c.value = "直した値".into();
            c.by_ai = false;
        }
    }
    save_body(&pool, &me, id, &SheafBodyPut { body, rev })
        .await
        .unwrap();
    undo(&pool, &me, r.research_id).await.unwrap();
    let info = crate::sheaves::list(&pool, &me).await.unwrap();
    assert!(info[0].has_paper("2301.00002"));
    assert_eq!(library(&pool).await, 1);
}

fn graph(name: &str, papers: &[(&str, &str)]) -> SheafGraph {
    SheafGraph {
        name: name.into(),
        papers: papers
            .iter()
            .map(|(id, parent)| GraphNode {
                id: id.to_string(),
                parent: parent.to_string(),
            })
            .collect(),
    }
}

async fn nodes_of(pool: &SqlitePool, tree: i64) -> Vec<(String, Option<String>)> {
    sqlx::query_as("SELECT paper_id, parent_id FROM library_nodes WHERE user_id = 1 AND tree_id = ? ORDER BY paper_id")
        .bind(tree)
        .fetch_all(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_graph_becomes_a_new_tree_only_when_applied() {
    let pool = pool().await;
    let me = user(1, false);
    let id = sheaf(&pool, true).await;
    let mut p = put(id);
    p.draft.graph = Some(graph(
        "電解質の流れ",
        &[
            ("https://arxiv.org/abs/2301.00001v2", ""),
            ("2301.00002", "2301.00001"),
            ("2309.99999", ""),
        ],
    ));
    let w = write(&pool, &me, p).await.unwrap();
    assert!(
        w.rejected.iter().any(|r| r.contains("2309.99999")),
        "{:?}",
        w.rejected
    );
    assert_eq!(crate::trees::list_trees(&pool, &me).await.unwrap().len(), 1);
    let r = apply_draft(&pool, &me, id, &all()).await.unwrap();
    let trees = crate::trees::list_trees(&pool, &me).await.unwrap();
    let t = trees.iter().find(|t| t.name == "電解質の流れ").unwrap();
    assert_eq!(
        nodes_of(&pool, t.id).await,
        [
            ("2301.00001".to_string(), None),
            ("2301.00002".to_string(), Some("2301.00001".to_string()))
        ]
    );
    let info = &crate::sheaves::list(&pool, &me).await.unwrap()[0];
    assert!(info.items.iter().any(|i| i.title == "電解質の流れ"));
    // 戻すと、手を入れていないツリーは論文ごと消える（マイツリーに散らからない）
    undo(&pool, &me, r.research_id).await.unwrap();
    assert_eq!(crate::trees::list_trees(&pool, &me).await.unwrap().len(), 1);
    assert!(nodes_of(&pool, t.id).await.is_empty() && nodes_of(&pool, 0).await.is_empty());
}

#[tokio::test]
async fn existing_trees_are_never_changed_by_an_ai() {
    let pool = pool().await;
    let me = user(1, false);
    let id = sheaf(&pool, true).await;
    let node = |id: &str| paper_reader_shared::library::LibraryPut {
        paper_id: id.into(),
        parent_id: None,
        title: "mine".into(),
        authors: vec![],
        summary: String::new(),
        tree_id: 0,
    };
    crate::library::save_node(&pool, 1, &node("2301.00001"))
        .await
        .unwrap();
    let mut p = put(id);
    p.draft.graph = Some(graph(
        "G",
        &[("2301.00001", ""), ("2301.00002", "2301.00001")],
    ));
    let w = write(&pool, &me, p).await.unwrap();
    assert!(
        w.rejected.iter().any(|r| r.contains("ほかのツリー")),
        "{:?}",
        w.rejected
    );
    // 同じ名前のツリーがあっても、作れる
    crate::trees::create_tree(&pool, 1, "G").await.unwrap();
    let r = apply_draft(&pool, &me, id, &all()).await.unwrap();
    assert_eq!(nodes_of(&pool, 0).await.len(), 1);
    let trees = crate::trees::list_trees(&pool, &me).await.unwrap();
    let t = trees.iter().find(|t| t.name == "G 2").unwrap();
    assert_eq!(
        nodes_of(&pool, t.id).await,
        [("2301.00002".to_string(), None)]
    );
    // 反映のあとで手を入れたツリーは、戻しても残す
    let mut mine = node("2301.00009");
    mine.tree_id = t.id;
    crate::library::save_node(&pool, 1, &mine).await.unwrap();
    undo(&pool, &me, r.research_id).await.unwrap();
    assert_eq!(nodes_of(&pool, t.id).await.len(), 2);
}

#[tokio::test]
async fn a_graph_the_user_did_not_pick_is_not_made() {
    let pool = pool().await;
    let me = user(1, false);
    let id = sheaf(&pool, true).await;
    let mut p = put(id);
    p.draft.graph = Some(graph("G", &[("2301.00001", ""), ("2301.00002", "")]));
    write(&pool, &me, p).await.unwrap();
    let req = DraftApply {
        skip: Some(vec!["graph".into()]),
        seq: 0,
        rev: None,
    };
    apply_draft(&pool, &me, id, &req).await.unwrap();
    assert_eq!(crate::trees::list_trees(&pool, &me).await.unwrap().len(), 1);
}

#[tokio::test]
async fn quotes_are_checked_again_when_the_text_arrives() {
    let pool = pool().await;
    let me = user(1, false);
    let id = sheaf(&pool, true).await;
    write(&pool, &me, put(id)).await.unwrap();
    let checks = |cells: &[SheafCell]| -> Vec<QuoteCheck> {
        cells
            .iter()
            .filter(|c| c.paper == "2301.00001")
            .map(|c| c.check)
            .collect()
    };
    let draft = |d: Option<(DraftState, i64)>| d.unwrap();
    let (s, seq) = draft(load_draft(&pool, 1, id).await.unwrap());
    assert!(checks(&s.draft.cells).contains(&QuoteCheck::NoText));
    let text = |user: i64| {
        let pool = pool.clone();
        async move {
            let put = paper_reader_shared::passage::PassagesPut {
                key: "2301.00001".into(),
                title: "Old".into(),
                passages: vec![paper_reader_shared::passage::Passage {
                    loc: 1,
                    text: "We report an ionic conductivity of 9.4 mS/cm at room temperature."
                        .into(),
                }],
            };
            crate::passages::store(&pool, user, &put).await.unwrap();
        }
    };
    // ほかの人が取り込んでも、自分の照合は変わらない
    text(2).await;
    let (s, _) = draft(load_draft(&pool, 1, id).await.unwrap());
    assert!(checks(&s.draft.cells).contains(&QuoteCheck::NoText));
    text(1).await;
    let (s, now) = draft(load_draft(&pool, 1, id).await.unwrap());
    assert!(checks(&s.draft.cells).contains(&QuoteCheck::Matched));
    // 見ている下書きを「変わった」ことにはしない
    assert_eq!(now, seq);
    // 反映したあとの比較表でも同じ
    sqlx::raw_sql("DELETE FROM doc_passages; DELETE FROM doc_titles")
        .execute(&pool)
        .await
        .unwrap();
    write(&pool, &me, put(id)).await.unwrap();
    apply_draft(&pool, &me, id, &all()).await.unwrap();
    let (body, rev) = load_body(&pool, id).await.unwrap();
    assert!(checks(&body.cells).contains(&QuoteCheck::NoText));
    text(1).await;
    let (body, after) = load_body(&pool, id).await.unwrap();
    assert!(
        checks(&body.cells).contains(&QuoteCheck::Matched),
        "{:?}",
        body.cells
    );
    assert_eq!(rev, after);
}
