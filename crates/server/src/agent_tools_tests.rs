use super::*;
use paper_reader_shared::agent::{ResearchStart, SkippedPaper};
use paper_reader_shared::governance::Secrecy;
use paper_reader_shared::sheaf::{SheafBodyPut, SheafItem, SheafPaper, SheafPut, SheafUpdate};
use paper_reader_shared::sheaf_body::{SheafBody, SheafColumn};

fn user(id: i64) -> CurrentUser {
    CurrentUser {
        id,
        name: format!("u{id}"),
        admin: false,
    }
}

/// 論文 2 本（片方は社外秘）と、それを入れた Sheaf。
async fn setup() -> (SqlitePool, i64) {
    let pool = crate::test_db::with_users(&[(1, "a", false), (2, "b", false)]).await;
    for (id, title) in [
        ("2301.00001", "Solid Battery"),
        ("2301.00002", "Secret Battery"),
    ] {
        crate::my_library::put_item(&pool, 1, id, title, &["A".into()], 100)
            .await
            .unwrap();
        crate::library::save_node(
            &pool,
            1,
            &paper_reader_shared::library::LibraryPut {
                paper_id: id.into(),
                parent_id: None,
                title: title.into(),
                authors: vec![],
                summary: String::new(),
                tree_id: 0,
            },
        )
        .await
        .unwrap();
    }
    let id = crate::sheaves::create(
        &pool,
        1,
        &SheafPut {
            name: "電解質".into(),
            note: String::new(),
        },
    )
    .await
    .unwrap();
    let paper = |k: &str| SheafPaper {
        key: k.into(),
        title: "t".into(),
        ..Default::default()
    };
    let req = SheafUpdate {
        ai: Some(true),
        add: vec![SheafItem {
            kind: SheafKind::Tree,
            id: 0,
        }],
        add_papers: vec![paper("2301.00001"), paper("2301.00002")],
        ..Default::default()
    };
    crate::sheaves::update(&pool, &user(1), id, &req)
        .await
        .unwrap();
    let cell = |k: &str, v: &str| SheafCell {
        paper: k.into(),
        column: "値".into(),
        value: v.into(),
        quote: "ORIGINAL".into(),
        ..Default::default()
    };
    let body = SheafBody {
        question: "いちばん高いのは".into(),
        conclusion: "結論X".into(),
        columns: vec![SheafColumn {
            name: "値".into(),
            hint: String::new(),
        }],
        cells: vec![cell("2301.00001", "9.4"), cell("2301.00002", "31.7")],
        ..Default::default()
    };
    crate::sheaf_content::save_body(&pool, &user(1), id, &SheafBodyPut { body, rev: 0 })
        .await
        .unwrap();
    (pool, id)
}

async fn classify(pool: &SqlitePool) {
    crate::secrecy::set(pool, 1, "2301.00002", Some(Secrecy::Confidential))
        .await
        .unwrap();
}

fn all(r: &AgentReply) -> String {
    format!("{}{}", r.result, r.passed)
}

#[tokio::test]
async fn a_sheaf_is_read_only_when_the_user_turned_it_on() {
    let (pool, id) = setup().await;
    let args = json!({ "sheaf_id": id });
    let r = read_sheaf(&pool, &user(1), &args, AgentScope::Excerpts)
        .await
        .unwrap();
    assert_eq!(r.result["conclusion"], "結論X");
    assert_eq!(r.result["table"].as_array().unwrap().len(), 2);
    assert_eq!(r.result["graphs"][0]["papers"].as_array().unwrap().len(), 2);
    let off = SheafUpdate {
        ai: Some(false),
        ..Default::default()
    };
    crate::sheaves::update(&pool, &user(1), id, &off)
        .await
        .unwrap();
    assert!(
        read_sheaf(&pool, &user(1), &args, AgentScope::Excerpts)
            .await
            .is_err()
    );
    let r = read_sheaf(&pool, &user(1), &json!({}), AgentScope::Excerpts)
        .await
        .unwrap();
    assert!(!all(&r).contains("電解質"), "{}", all(&r));
}

#[tokio::test]
async fn the_scope_decides_how_much_of_a_sheaf_is_handed_over() {
    let (pool, id) = setup().await;
    let args = json!({ "sheaf_id": id });
    let r = read_sheaf(&pool, &user(1), &args, AgentScope::Titles)
        .await
        .unwrap();
    let t = all(&r);
    assert!(t.contains("いちばん高いのは") && t.contains("Solid Battery"));
    assert!(!t.contains("結論X") && !t.contains("9.4") && !t.contains("ORIGINAL"));
    let r = read_sheaf(&pool, &user(1), &args, AgentScope::Summaries)
        .await
        .unwrap();
    let t = all(&r);
    assert!(t.contains("結論X") && t.contains("9.4") && !t.contains("ORIGINAL"));
}

#[tokio::test]
async fn confidential_papers_do_not_appear_in_any_reading_tool() {
    let (pool, id) = setup().await;
    classify(&pool).await;
    let me = user(1);
    let max = AgentScope::Excerpts;
    let sheaf = json!({ "sheaf_id": id });
    let mut out = vec![
        read_sheaf(&pool, &me, &json!({}), max).await.unwrap(),
        read_sheaf(&pool, &me, &sheaf, max).await.unwrap(),
    ];
    // 一覧の件数も、見せる分だけ
    assert_eq!(out[0].result["sheaves"][0]["papers"], 1);
    for args in [
        json!({ "query": "battery" }),
        json!({}),
        json!({ "papers": [{ "id": "2301.00002" }], "sheaf_id": id }),
    ] {
        out.push(find_papers(&pool, &me, &args).await.unwrap());
    }
    assert_eq!(out[4].result[0]["status"], "new");
    assert_eq!(out[4].result[0]["in_sheaf"], false);
    for args in [
        json!({ "id": "2301.00002" }),
        json!({ "reading": { "key": "2301.00002", "title": "Secret Battery", "selection": "x" } }),
    ] {
        out.push(read_paper(&pool, 1, &args, max, None).await.unwrap());
    }
    for r in &out {
        let t = all(r);
        assert!(!t.contains("Secret") && !t.contains("31.7"), "{t}");
        // 社外秘の論文を含む Sheaf では、結論も渡さない
        assert!(!t.contains("結論X"), "{t}");
    }
}

#[tokio::test]
async fn candidates_are_owned_skipped_or_new() {
    let (pool, id) = setup().await;
    let start = ResearchStart {
        ai: "X".into(),
        purpose: "p".into(),
        skipped: vec![SkippedPaper {
            id: "2301.00007".into(),
            title: "Skipped".into(),
            reason: "範囲外".into(),
            by_user: true,
            ..Default::default()
        }],
        ..Default::default()
    };
    crate::research::start(&pool, 1, &start).await.unwrap();
    let args = json!({ "sheaf_id": id, "papers": [
        { "id": "https://arxiv.org/abs/2301.00001v3" }, { "title": " solid  battery " },
        { "id": "2301.00007" }, { "id": "2301.00099", "title": "New" }] });
    let r = find_papers(&pool, &user(1), &args).await.unwrap();
    let list = r.result.as_array().unwrap();
    let s: Vec<_> = list.iter().map(|x| x["status"].as_str().unwrap()).collect();
    assert_eq!(s, ["owned", "owned", "skipped_before", "new"]);
    assert_eq!(list[0]["in_sheaf"], true);
    assert_eq!(list[2]["reason"], "範囲外");
    assert_eq!(list[2]["skipped_by"], "user");
    // 社外秘にしたら、前に扱ったことも知らせない（ID でも題名でも）
    crate::secrecy::set(&pool, 1, "2301.00007", Some(Secrecy::Confidential))
        .await
        .unwrap();
    let args = json!({ "papers": [{ "id": "2301.00007" }, { "title": "Skipped" }] });
    let r = find_papers(&pool, &user(1), &args).await.unwrap();
    for x in r.result.as_array().unwrap() {
        assert_eq!(x["status"], "new", "{x}");
    }
}

#[tokio::test]
async fn cards_and_selected_text_follow_the_scope() {
    let (pool, _) = setup().await;
    sqlx::query("INSERT INTO paper_cards (user_id, item_key, field, json, created_at) VALUES (1, '2301.00001', 'goal', ?, 0)")
        .bind(r#"{"field":"goal","points":[{"text":"目的です","sources":[{"loc":3,"quote":"ORIGINAL"}]}]}"#)
        .execute(&pool)
        .await
        .unwrap();
    let args = json!({ "reading": { "key": "2301.00001", "title": "Solid Battery", "selection": "We propose X." } });
    let mut seen = Vec::new();
    for scope in AgentScope::ALL {
        let t = all(&read_paper(&pool, 1, &args, scope, None).await.unwrap());
        assert!(t.contains("Solid Battery"));
        seen.push((
            t.contains("目的です"),
            t.contains("ORIGINAL"),
            t.contains("We propose"),
        ));
    }
    assert_eq!(
        seen,
        [
            (false, false, false),
            (true, false, false),
            (true, true, true)
        ]
    );
}

#[tokio::test]
async fn the_agent_is_told_what_was_left_out_and_what_it_wrote() {
    let (pool, id) = setup().await;
    classify(&pool).await;
    let req = paper_reader_shared::sheaf::AgentDraftPut {
        sheaf_id: id,
        finish: true,
        draft: paper_reader_shared::sheaf_body::SheafDraft {
            ai: "Claude".into(),
            skipped: vec![SkippedPaper {
                id: "2301.00009".into(),
                title: "S".into(),
                reason: "古い".into(),
                ..Default::default()
            }],
            columns: vec![SheafColumn {
                name: "値".into(),
                hint: String::new(),
            }],
            ..Default::default()
        },
    };
    let w = crate::sheaf_draft::write(&pool, &user(1), req)
        .await
        .unwrap();
    assert!(
        w.rejected.iter().any(|r| r.contains("値")),
        "すでにある列は、そう知らせる: {:?}",
        w.rejected
    );
    let r = read_sheaf(
        &pool,
        &user(1),
        &json!({ "sheaf_id": id }),
        AgentScope::Summaries,
    )
    .await
    .unwrap()
    .result;
    // 空ではなく「渡していない」と分かるようにする。理由（社外秘）は言わない
    assert!(r["conclusion_withheld"].is_string(), "{r}");
    assert!(
        r.get("conclusion").is_none() && r.get("open_points").is_none(),
        "{r}"
    );
    assert!(!r.to_string().contains("Secret"), "{r}");
    assert!(r.get("column_examples").is_none(), "{r}");
    assert_eq!(r["draft"]["skipped"][0]["id"], "2301.00009", "{r}");
}

#[tokio::test]
async fn unknown_papers_are_reported_as_not_found() {
    let (pool, _) = setup().await;
    let r = read_paper(
        &pool,
        1,
        &json!({ "id": "2399.99999" }),
        AgentScope::Summaries,
        None,
    )
    .await
    .unwrap()
    .result;
    assert_eq!(r["found"], false, "{r}");
}

/// この Mac の AI は社外秘の論文も読む。その下書きの中身は、外の AI に渡さない。
#[tokio::test]
async fn what_the_local_ai_wrote_from_a_confidential_paper_stays_inside() {
    use paper_reader_shared::sheaf::AgentDraftPut;
    use paper_reader_shared::sheaf_body::SheafDraft;
    let (pool, id) = setup().await;
    classify(&pool).await;
    let put = |ai: &str| {
        let cell = |k: &str, v: &str| SheafCell {
            paper: k.into(),
            column: "値".into(),
            value: v.into(),
            ..Default::default()
        };
        AgentDraftPut {
            sheaf_id: id,
            finish: false,
            draft: SheafDraft {
                ai: ai.into(),
                conclusion: Some("HIDDEN-CONCLUSION".into()),
                open_points: Some(vec!["HIDDEN-POINT".into()]),
                cells: vec![
                    cell("2301.00001", "OPEN-VALUE"),
                    cell("2301.00002", "HIDDEN-VALUE"),
                ],
                ..Default::default()
            },
        }
    };
    let inside = crate::sheaf_draft::write_inside(&pool, &user(1), put("この Mac の AI"))
        .await
        .unwrap();
    assert_eq!(inside.state.draft.cells.len(), 2);
    let args = json!({ "sheaf_id": id });
    let r = read_sheaf(&pool, &user(1), &args, AgentScope::Excerpts)
        .await
        .unwrap();
    let text = all(&r);
    assert!(text.contains("OPEN-VALUE"), "{text}");
    assert!(!text.contains("HIDDEN"), "{text}");
    // 続けて書いた外の AI への返事にも、社外秘のマスの数は入れない
    let w = crate::sheaf_draft::write(&pool, &user(1), put("Claude"))
        .await
        .unwrap();
    let reply = crate::agent::draft_reply(&pool, &user(1), id, w, AgentScope::Excerpts)
        .await
        .unwrap();
    assert_eq!(reply.cells, 1);
    assert_eq!(reply.unverified, 1);
    assert_eq!(reply.checks.unwrap().len(), 1);
}

#[test]
fn a_sheaf_number_means_the_same_everywhere() {
    assert_eq!(sheaf_id(&json!({ "sheaf_id": 7 })), 7);
    // 文字で送られても、確かめを飛ばさない
    assert_eq!(sheaf_id(&json!({ "sheaf_id": "7" })), 7);
    assert_eq!(sheaf_id(&json!({ "sheaf_id": "x" })), 0);
}

#[test]
fn a_skipped_paper_that_became_confidential_is_not_mentioned() {
    use paper_reader_shared::agent::{Decision, Research, ResearchItem};
    let item = |key: &str| ResearchItem {
        key: key.into(),
        title: format!("title of {key}"),
        decision: Decision::SkippedByUser,
        ..Default::default()
    };
    let d = SheafDetail {
        history: vec![Research {
            items: vec![item("2301.00001"), item("2301.00002")],
            ..Default::default()
        }],
        ..Default::default()
    };
    let hidden = HashSet::from(["2301.00002".to_string()]);
    let text = json!(skipped(&d, &hidden)).to_string();
    assert!(
        text.contains("2301.00001") && !text.contains("2301.00002"),
        "{text}"
    );
}

#[tokio::test]
async fn a_lineage_chart_can_be_read_without_confidential_papers() {
    let (pool, id) = setup().await;
    crate::secrecy::set(&pool, 1, "2301.00002", Some(Secrecy::Confidential))
        .await
        .unwrap();
    let xml = r#"<lineage title="L"><lanes><lane id="x" name="X"/></lanes><papers>
        <paper id="a" lane="x"><title>Solid Battery</title><arxiv>2301.00001</arxiv><summary>要旨の文</summary></paper>
        <paper id="b" lane="x"><title>Secret Battery</title><arxiv>2301.00002</arxiv></paper></papers>
        <links><link from="a" to="b" note="秘密の線"/></links></lineage>"#;
    let chart = crate::lineage::create_chart(&pool, 1, xml).await.unwrap();
    let req = SheafUpdate {
        add: vec![SheafItem {
            kind: SheafKind::Lineage,
            id: chart.id,
        }],
        ..Default::default()
    };
    crate::sheaves::update(&pool, &user(1), id, &req)
        .await
        .unwrap();
    let read = |scope| {
        let pool = pool.clone();
        async move {
            read_sheaf(&pool, &user(1), &json!({ "sheaf_id": id }), scope)
                .await
                .unwrap()
                .result["graphs"]
                .to_string()
        }
    };
    let titles = read(AgentScope::Titles).await;
    assert!(
        titles.contains("2301.00001") && !titles.contains("要旨の文"),
        "{titles}"
    );
    let more = read(AgentScope::Summaries).await;
    assert!(more.contains("要旨の文"));
    for t in [&titles, &more] {
        assert!(
            !t.contains("Secret") && !t.contains("2301.00002") && !t.contains("秘密の線"),
            "{t}"
        );
    }
}
