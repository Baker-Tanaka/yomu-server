use paper_reader_shared::passage::{Passage, PassagesPut};
use paper_reader_shared::sheaf::{SheafPaper, SheafPut, SheafUpdate};

use super::*;
use crate::groups::tests::{pool, user};

async fn sheaf(pool: &SqlitePool, uid: i64, keys: &[&str]) -> i64 {
    let put = SheafPut {
        name: "電池".into(),
        note: String::new(),
    };
    let id = crate::sheaves::create(pool, uid, &put).await.unwrap();
    let req = SheafUpdate {
        add_papers: keys
            .iter()
            .map(|k| SheafPaper {
                key: k.to_string(),
                title: format!("T {k}"),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    crate::sheaves::update(pool, &user(uid, false), id, &req)
        .await
        .unwrap();
    id
}

async fn index(pool: &SqlitePool, uid: i64, key: &str, v: Option<&[f32]>) {
    let put = PassagesPut {
        key: key.into(),
        title: format!("T {key}"),
        passages: vec![Passage {
            loc: 3,
            text: format!("text of {key}. ").repeat(30),
        }],
    };
    passages::replace(pool, uid, &put).await.unwrap();
    if let Some(v) = v {
        sqlx::query("UPDATE doc_passages SET embedding = ? WHERE user_id = ? AND item_key = ?")
            .bind(passages::quantize(v))
            .bind(uid)
            .bind(key)
            .execute(pool)
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn answers_use_only_the_papers_of_that_sheaf() {
    let pool = pool().await;
    let id = sheaf(&pool, 1, &["2401.00001", "2401.00002"]).await;
    // Sheaf の外の論文のほうが近くても、使わない
    index(&pool, 1, "2401.00009", Some(&[1.0, 0.0])).await;
    index(&pool, 1, "2401.00001", Some(&[0.9, 0.1])).await;
    let keys = crate::sheaves::paper_keys(&pool, id).await.unwrap();
    let found = passages::search_within(&pool, 1, &[1.0, 0.0], &keys, 8, 4)
        .await
        .unwrap();
    let got: Vec<&str> = found.iter().map(|f| f.key.as_str()).collect();
    assert_eq!(got, ["2401.00001"]);
}

#[tokio::test]
async fn the_chat_shows_which_papers_can_answer() {
    let pool = pool().await;
    let id = sheaf(&pool, 1, &["2401.00001", "2401.00002", "2401.00003"]).await;
    index(&pool, 1, "2401.00001", Some(&[1.0, 0.0])).await;
    index(&pool, 1, "2401.00002", None).await;
    let chat = load(&pool, &user(1, false), id).await.unwrap();
    let state = |k: &str| chat.docs.iter().find(|d| d.key == k).unwrap().state;
    assert_eq!(state("2401.00001"), DocState::Ready);
    assert_eq!(state("2401.00002"), DocState::Preparing);
    assert_eq!(state("2401.00003"), DocState::Missing);
}

#[tokio::test]
async fn conversations_are_kept_per_person_and_can_be_cleared() {
    let pool = pool().await;
    let id = sheaf(&pool, 1, &["2401.00001"]).await;
    let share = SheafUpdate {
        shared: Some(true),
        ..Default::default()
    };
    crate::sheaves::update(&pool, &user(1, false), id, &share)
        .await
        .unwrap();
    for i in 0..(MAX_TURNS + 2) {
        save(&pool, 1, id, &format!("Q{i}"), "A", &[])
            .await
            .unwrap();
    }
    save(&pool, 2, id, "bob の質問", "A", &[]).await.unwrap();
    let mine = load(&pool, &user(1, false), id).await.unwrap().turns;
    // 古いものから消え、並びは古い順
    assert_eq!(mine.len(), MAX_TURNS);
    assert_eq!(mine[0].question, "Q2");
    let bob = load(&pool, &user(2, false), id).await.unwrap().turns;
    assert_eq!(bob.len(), 1);
    clear(&pool, 1, id).await.unwrap();
    assert!(
        load(&pool, &user(1, false), id)
            .await
            .unwrap()
            .turns
            .is_empty()
    );
    assert_eq!(
        load(&pool, &user(2, false), id).await.unwrap().turns.len(),
        1
    );
    // Sheaf を消すと、会話も残らない
    crate::sheaves::delete(&pool, 1, id).await.unwrap();
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sheaf_chats")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 0);
}

#[tokio::test]
async fn a_sheaf_that_is_not_shared_cannot_be_asked() {
    let pool = pool().await;
    let id = sheaf(&pool, 1, &["2401.00001"]).await;
    assert!(load(&pool, &user(2, false), id).await.is_err());
}

#[tokio::test]
async fn a_follow_up_question_also_finds_papers_far_from_the_earlier_one() {
    let pool = pool().await;
    let keys = ["2401.00001", "2401.00002", "2401.00003"];
    let id = sheaf(&pool, 1, &keys).await;
    // 1 は前の質問、2 は今の質問に近い。3 はどちらにも遠いが、まとめに名前が出てくる
    index(&pool, 1, keys[0], Some(&[1.0, 0.0, 0.0])).await;
    index(&pool, 1, keys[1], Some(&[0.0, 1.0, 0.0])).await;
    index(&pool, 1, keys[2], Some(&[0.0, 0.3, 0.9])).await;
    let all = crate::sheaves::paper_keys(&pool, id).await.unwrap();
    let (now, joined) = (vec![0.0, 1.0, 0.0], vec![1.0, 0.0, 0.0]);
    let got = gather(&pool, 1, &all, &[now, joined], &[keys[2].to_string()])
        .await
        .unwrap();
    let got: Vec<&str> = got.iter().map(|f| f.key.as_str()).collect();
    assert_eq!(got, [keys[1], keys[2], keys[0]]);
}
