//! ブラウザーの AI エージェント（WebMCP）のツールの入口。

use paper_reader_shared::agent::{AgentCall, AgentReply};

use crate::AppState;
use crate::auth::CurrentUser;
use crate::error::AppResult;

/// 題名などを読むツール（LLM を使わないもの）。
pub async fn read_tool(
    _: &sqlx::SqlitePool,
    _: &CurrentUser,
    _: &AgentCall,
    _: paper_reader_shared::agent::AgentScope,
) -> AppResult<Option<AgentReply>> {
    todo!()
}

#[allow(dead_code)]
fn unused(_: &AppState) {}

#[cfg(test)]
mod tests {
    use super::*;
    use paper_reader_shared::agent::AgentScope;
    use paper_reader_shared::governance::Secrecy;
    use serde_json::{Value, json};
    use sqlx::SqlitePool;

    fn user(id: i64) -> CurrentUser {
        CurrentUser {
            id,
            name: format!("u{id}"),
            admin: false,
        }
    }

    async fn pool() -> SqlitePool {
        let pool = crate::test_db::with_users(&[(1, "a", false), (2, "b", false)]).await;
        for (id, title) in [("2301.00001", "Solid Battery"), ("2301.00002", "Secret Battery")] {
            crate::my_library::put_item(&pool, 1, id, title, &["A".into()], 100).await.unwrap();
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
        crate::secrecy::set(&pool, 1, "2301.00002", Some(Secrecy::Confidential)).await.unwrap();
        pool
    }

    async fn call(pool: &SqlitePool, uid: i64, tool: &str, args: Value, scope: AgentScope) -> AgentReply {
        let c = AgentCall {
            tool: tool.into(),
            args,
            ai: "Claude".into(),
        };
        read_tool(pool, &user(uid), &c, scope).await.unwrap().unwrap()
    }

    #[tokio::test]
    async fn confidential_papers_do_not_appear_in_any_reading_tool() {
        let pool = pool().await;
        for (tool, args) in [
            ("yomu_search_my_library", json!({"query": "battery"})),
            ("yomu_search_my_library", json!({})),
            ("yomu_get_tree", json!({"tree_id": 0})),
            ("yomu_check_papers", json!({"papers": [{"id": "2301.00002"}]})),
            ("yomu_get_card", json!({"id": "2301.00002"})),
            ("yomu_current_reading", json!({"key": "2301.00002", "title": "Secret Battery", "selection": "x"})),
        ] {
            let r = call(&pool, 1, tool, args, AgentScope::Excerpts).await;
            let all = format!("{}{}", r.result, r.passed);
            assert!(!all.contains("Secret"), "{tool}: {all}");
        }
        let r = call(&pool, 1, "yomu_search_my_library", json!({"query": "solid"}), AgentScope::Titles).await;
        assert_eq!(r.result[0]["id"], "2301.00001");
        assert!(r.passed.contains("1 件: Solid Battery"));
    }

    #[tokio::test]
    async fn check_papers_reports_owned_and_skipped_before() {
        let pool = pool().await;
        let start = paper_reader_shared::agent::ResearchStart {
            ai: "X".into(),
            purpose: "p".into(),
            skipped: vec![paper_reader_shared::agent::SkippedPaper {
                id: "2301.00007".into(),
                title: "Skipped".into(),
                reason: "範囲外".into(),
                by_user: true,
            }],
            ..Default::default()
        };
        crate::research::start(&pool, 1, &start).await.unwrap();
        let args = json!({"papers": [
            {"id": "https://arxiv.org/abs/2301.00001v3"}, {"title": " solid  battery "},
            {"id": "2301.00007"}, {"id": "2301.00099", "title": "New"}]});
        let r = call(&pool, 1, "yomu_check_papers", args, AgentScope::Titles).await;
        let s: Vec<_> = r.result.as_array().unwrap().iter().map(|x| x["status"].as_str().unwrap()).collect();
        assert_eq!(s, ["owned", "owned", "skipped_before", "new"]);
        assert_eq!(r.result[2]["reason"], "範囲外");
    }

    #[tokio::test]
    async fn the_selected_text_needs_the_excerpt_scope() {
        let pool = pool().await;
        let args = json!({"key": "2301.00001", "title": "Solid Battery", "selection": "We propose X."});
        let r = call(&pool, 1, "yomu_current_reading", args.clone(), AgentScope::Summaries).await;
        assert_eq!(r.result["title"], "Solid Battery");
        assert!(!r.result.to_string().contains("We propose"));
        let r = call(&pool, 1, "yomu_current_reading", args, AgentScope::Excerpts).await;
        assert_eq!(r.result["selection"], "We propose X.");
    }

    #[tokio::test]
    async fn cards_hand_over_quotes_only_with_the_excerpt_scope() {
        let pool = pool().await;
        sqlx::query("INSERT INTO paper_cards (user_id, item_key, field, json, created_at) VALUES (1, '2301.00001', 'goal', ?, 0)")
            .bind(r#"{"field":"goal","points":[{"text":"目的です","sources":[{"loc":3,"quote":"ORIGINAL"}]}]}"#)
            .execute(&pool)
            .await
            .unwrap();
        let r = call(&pool, 1, "yomu_get_card", json!({"id": "2301.00001"}), AgentScope::Summaries).await;
        assert!(r.result.to_string().contains("目的です") && !r.result.to_string().contains("ORIGINAL"));
        let r = call(&pool, 1, "yomu_get_card", json!({"id": "2301.00001"}), AgentScope::Excerpts).await;
        assert!(r.result.to_string().contains("ORIGINAL"));
    }
}
