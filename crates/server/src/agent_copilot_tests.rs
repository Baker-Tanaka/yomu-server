use paper_reader_shared::agent_bridge::{ADD_PAPERS, tools};
use paper_reader_shared::agent_run::{Engine, RunStart};
use serde_json::json;

use super::*;
use crate::groups::tests::pool;

fn start(consent: bool) -> RunStart {
    RunStart {
        engine: Engine::Copilot,
        consent,
        ..Default::default()
    }
}

#[test]
fn nothing_is_sent_without_the_users_consent() {
    let e = check_start(&start(false), true, true, true).unwrap_err();
    assert!(e.to_string().contains("承認"), "{e}");
    assert!(check_start(&start(true), true, true, true).is_ok());
    // サーバーの設定・本人のアカウント・任せるスイッチのどれが欠けても動かない
    for (server, account, open, want) in [
        (false, true, true, "COPILOT_BIN"),
        (true, false, true, "登録"),
        (true, true, false, "外の AI にも任せる"),
    ] {
        let e = check_start(&start(true), server, account, open).unwrap_err();
        assert!(e.to_string().contains(want), "{e}");
    }
}

#[test]
fn copilot_can_only_touch_the_sheaf_it_was_given() {
    let a = own_args(json!({ "sheaf_id": 99, "ai": "root", "query": "x" }), 7);
    assert_eq!(a["sheaf_id"], 7);
    assert_eq!(a["ai"], crate::runs::COPILOT_AI);
    assert_eq!(a["query"], "x");
    // 形の違う引数が来ても、Sheaf は変えられない
    assert_eq!(own_args(json!([1]), 7)["sheaf_id"], 7);
}

#[test]
fn the_tools_are_the_same_as_webmcp_plus_an_arxiv_search() {
    let names: Vec<String> = definitions().into_iter().map(|t| t.0).collect();
    for t in tools() {
        assert!(names.iter().any(|n| n == t.name), "{}", t.name);
    }
    assert!(names.iter().any(|n| n == SEARCH_TOOL));
    assert_eq!(names.len(), tools().len() + 1);
    assert!(names.iter().any(|n| n == ADD_PAPERS));
}

#[test]
fn only_tokens_copilot_accepts_are_stored() {
    for ok in ["github_pat_11AAAA", "gho_abc", "ghu_abc"] {
        assert!(clean_token(&format!(" {ok}\n")).is_ok(), "{ok}");
    }
    for bad in ["", "ghp_classic", "password", "github_pat_ a b"] {
        assert!(clean_token(bad).is_err(), "{bad}");
    }
}

#[tokio::test]
async fn the_token_is_encrypted_and_belongs_to_one_person() {
    let pool = pool().await;
    let c = crate::issues::TokenCipher::from_hex(&"ab".repeat(32)).unwrap();
    save_token(&pool, &c, 1, "github_pat_SECRET").await.unwrap();
    let (nonce, sealed): (Vec<u8>, Vec<u8>) =
        sqlx::query_as("SELECT nonce, sealed FROM copilot_accounts WHERE user_id = 1")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(!nonce.is_empty());
    assert!(!String::from_utf8_lossy(&sealed).contains("SECRET"));
    assert_eq!(
        load_token(&pool, &c, 1).await.unwrap().unwrap().expose(),
        "github_pat_SECRET"
    );
    assert!(load_token(&pool, &c, 2).await.unwrap().is_none());
    // ほかの人の行に写しても、読めない
    sqlx::query("UPDATE copilot_accounts SET user_id = 2")
        .execute(&pool)
        .await
        .unwrap();
    assert!(load_token(&pool, &c, 2).await.unwrap().is_none());
}
