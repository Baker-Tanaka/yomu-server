use super::*;
use crate::agent::{AGENT_TOOLS, AgentScope};

#[test]
fn every_tool_is_described_once_and_matches_the_server_list() {
    let tools = tools();
    let names: Vec<&str> = tools.iter().map(|t| t.name).collect();
    let want: Vec<&str> = AGENT_TOOLS.iter().map(|t| t.name).collect();
    assert_eq!(names, want);
    for t in &tools {
        assert!(t.description.len() > 40, "{}", t.name);
        assert_eq!(t.input_schema["type"], "object");
        // だれが動かしているかを画面に出せるように、どのツールでも名乗れる
        assert!(t.input_schema["properties"]["ai"].is_object(), "{}", t.name);
        assert_eq!(
            t.read_only,
            !matches!(t.name, ADD_PAPERS | UPDATE_SHEAF_TOOL)
        );
    }
}

#[test]
fn what_an_ai_sends_becomes_a_draft() {
    let put = draft_put(
        ADD_PAPERS,
        &json!({ "ai": "Claude", "sheaf_id": "7", "papers": [{ "id": "2401.00001", "title": "A", "authors": ["X"], "reason": "r" }],
            "skipped": [{ "id": "2401.00002", "title": "B", "reason": "古い" }] }),
    )
    .unwrap();
    assert_eq!((put.sheaf_id, put.finish), (7, false));
    assert_eq!(put.draft.papers[0].paper.authors, ["X"]);
    assert_eq!(put.draft.skipped[0].reason, "古い");
    let put = draft_put(
        UPDATE_SHEAF_TOOL,
        &json!({ "ai": "Claude", "sheaf_id": 7, "finish": true, "conclusion": "C", "columns": ["値", { "name": "温度", "hint": "℃" }],
            "cells": [{ "paper_id": "2401.00001", "column": "値", "value": 9.4, "quote": "q" }],
            "lineage": { "title": "L", "papers": [{ "id": "2401.00001", "mark": "量産" }] },
            "graph": { "name": "G", "papers": [{ "id": "2401.00001" }, { "id": "2401.00002", "parent": "2401.00001" }] } }),
    )
    .unwrap();
    assert!(put.finish);
    let d = put.draft;
    // 送らなかった所は「変えない」。空にする指示とは分ける
    assert_eq!((d.question, d.conclusion.as_deref()), (None, Some("C")));
    assert_eq!(
        (d.columns[0].name.as_str(), d.columns[1].hint.as_str()),
        ("値", "℃")
    );
    assert_eq!(
        (d.cells[0].paper.as_str(), d.cells[0].value.as_str()),
        ("2401.00001", "9.4")
    );
    assert_eq!(d.lineage.unwrap().papers[0].mark, "量産");
    let g = d.graph.unwrap();
    assert_eq!(
        (g.name.as_str(), g.papers[1].parent.as_str()),
        ("G", "2401.00001")
    );
}

#[test]
fn mistakes_are_explained_to_the_ai() {
    for (tool, args, want) in [
        (ADD_PAPERS, json!({ "papers": [{}] }), "sheaf_id"),
        (ADD_PAPERS, json!({ "sheaf_id": 1 }), "papers か skipped"),
        (
            ADD_PAPERS,
            json!({ "sheaf_id": 1, "papers": vec![json!({}); 101] }),
            "100 件まで",
        ),
        (UPDATE_SHEAF_TOOL, json!({}), "sheaf_id"),
    ] {
        assert!(draft_put(tool, &args).unwrap_err().contains(want), "{want}");
    }
}

#[test]
fn the_answer_of_the_user_is_passed_on_as_it_is() {
    let a = decision(
        "applied",
        &json!({ "papers": 3, "left_out": 2, "failed": ["x: だめ"] }),
    );
    assert_eq!(
        (&a["decision"], &a["papers_added"], &a["left_out"]),
        (&json!("applied"), &json!(3), &json!(2))
    );
    assert_eq!(a["failed"][0], "x: だめ");
    let r = decision("revise", &json!({ "feedback": "単位をそろえて" }));
    assert_eq!(r["feedback"], "単位をそろえて");
    assert!(
        decision("later", &json!({}))["message"]
            .as_str()
            .unwrap()
            .contains("下書き")
    );
    assert_eq!(decision("discarded", &json!({}))["decision"], "discarded");
}

#[test]
fn no_answer_is_not_called_a_refusal() {
    for why in ["paused", "timeout", "closed", "replaced", "知らない理由"] {
        let v = decision(why, &json!({}));
        assert_eq!(v["decision"], "no_answer", "{why}");
        assert!(
            v["message"]
                .as_str()
                .unwrap()
                .contains("下書きは残っています")
        );
    }
    assert!(
        decision("paused", &json!({}))["message"]
            .as_str()
            .unwrap()
            .contains("一時停止")
    );
}

#[test]
fn the_log_says_what_was_handed_over_and_why_it_was_refused() {
    let mut log = CallLog::default();
    let a = log.start("yomu_ask", "Claude", 1);
    assert!(log.headline().unwrap().contains("手元の文書に質問"));
    log.end(
        a,
        Err(("範囲が足りません".into(), true)),
        AgentScope::Titles,
    );
    assert_eq!(log.rows[0].needs, Some(AgentScope::Summaries));
    // 範囲は足りている（一時停止など）なら、範囲のせいにしない
    let b = log.start("yomu_ask", "Claude", 2);
    log.end(b, Err(("一時停止".into(), true)), AgentScope::Excerpts);
    assert_eq!(log.rows[1].needs, None);
    let c = log.start("yomu_read_sheaf", "Claude", 3);
    log.end(
        c,
        Ok("「電池」の問いと論文 2 件".into()),
        AgentScope::Titles,
    );
    assert_eq!(log.rows[2].passed, "「電池」の問いと論文 2 件");
    assert!(log.headline().is_none());
    for i in 0..200 {
        let id = log.start("yomu_ask", "", i);
        log.end(id, Ok(String::new()), AgentScope::Titles);
    }
    assert_eq!(log.rows.len(), MAX_CALLS);
}
