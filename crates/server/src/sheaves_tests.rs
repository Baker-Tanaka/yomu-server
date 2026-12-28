use super::*;
use crate::groups::tests::{pool, user};
use paper_reader_shared::library::TreeUpdate;

fn named(name: &str) -> SheafPut {
    SheafPut {
        name: name.into(),
        note: String::new(),
    }
}

fn tree(id: i64) -> SheafItem {
    SheafItem {
        kind: SheafKind::Tree,
        id,
    }
}

fn add(items: &[SheafItem]) -> SheafUpdate {
    SheafUpdate {
        add: items.to_vec(),
        ..Default::default()
    }
}

async fn chart(pool: &SqlitePool, owner: i64, title: &str) -> SheafItem {
    let id = sqlx::query_scalar(
        "INSERT INTO lineage_charts (owner_id, title, xml, papers, created_at, updated_at)
         VALUES (?, ?, '', 2, 0, 0) RETURNING id",
    )
    .bind(owner)
    .bind(title)
    .fetch_one(pool)
    .await
    .unwrap();
    SheafItem {
        kind: SheafKind::Lineage,
        id,
    }
}

fn titles(s: &SheafInfo) -> Vec<&str> {
    s.items.iter().map(|i| i.title.as_str()).collect()
}

#[tokio::test]
async fn trees_and_charts_are_linked_to_several_sheaves_and_unlinked() {
    let pool = pool().await;
    let me = user(1, false);
    let t = crate::trees::create_tree(&pool, 1, "VLA").await.unwrap();
    let c = chart(&pool, 1, "系統").await;
    let a = create(&pool, 1, &named(" 調査 A ")).await.unwrap();
    let b = create(&pool, 1, &named("調査 B")).await.unwrap();
    update(&pool, &me, a, &add(&[c, tree(t), tree(0)]))
        .await
        .unwrap();
    // 同じものをもう一度紐づけても増えない
    update(&pool, &me, a, &add(&[tree(t)])).await.unwrap();
    update(&pool, &me, b, &add(&[tree(t)])).await.unwrap();
    let all = list(&pool, &me).await.unwrap();
    let of = |id: i64| all.iter().find(|s| s.id == id).unwrap();
    assert_eq!(of(a).name, "調査 A");
    assert_eq!(titles(of(a)), ["系統", "VLA", "マイツリー"]);
    assert_eq!(titles(of(b)), ["VLA"]);

    let req = SheafUpdate {
        name: Some("改名".into()),
        note: Some("メモ".into()),
        remove: vec![c],
        ..Default::default()
    };
    update(&pool, &me, a, &req).await.unwrap();
    let all = list(&pool, &me).await.unwrap();
    let s = all.iter().find(|s| s.id == a).unwrap();
    assert_eq!((s.name.as_str(), s.note.as_str()), ("改名", "メモ"));
    assert_eq!(titles(s), ["VLA", "マイツリー"]);

    // Sheaf を消してもツリーは残る
    delete(&pool, 1, a).await.unwrap();
    assert_eq!(list(&pool, &me).await.unwrap().len(), 1);
    assert!(crate::trees::check_own_tree(&pool, 1, t).await.is_ok());
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sheaf_items WHERE sheaf_id = ?")
        .bind(a)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 0);
}

fn paper(key: &str, title: &str) -> SheafPaper {
    SheafPaper {
        key: key.into(),
        title: title.into(),
        ..Default::default()
    }
}

fn add_papers(papers: &[SheafPaper]) -> SheafUpdate {
    SheafUpdate {
        add_papers: papers.to_vec(),
        ..Default::default()
    }
}

fn keys(s: &SheafInfo) -> Vec<&str> {
    s.papers.iter().map(|p| p.key.as_str()).collect()
}

#[tokio::test]
async fn papers_are_linked_to_several_sheaves_and_survive_the_library() {
    let pool = pool().await;
    let me = user(1, false);
    let a = create(&pool, 1, &named("A")).await.unwrap();
    let b = create(&pool, 1, &named("B")).await.unwrap();
    crate::my_library::put_item(&pool, 1, "1706.03762", "Attention", &["V".into()], 10)
        .await
        .unwrap();
    let two = [
        paper("1706.03762", "ちがう題名"),
        paper("1512.03385", "ResNet"),
    ];
    update(&pool, &me, a, &add_papers(&two)).await.unwrap();
    // もう一度入れても増えない
    update(&pool, &me, a, &add_papers(&two[..1])).await.unwrap();
    update(&pool, &me, b, &add_papers(&two[..1])).await.unwrap();
    let all = list(&pool, &me).await.unwrap();
    let of = |id: i64| all.iter().find(|s| s.id == id).unwrap();
    assert_eq!(keys(of(a)), ["1512.03385", "1706.03762"]);
    // マイライブラリの題名・著者を使う
    assert_eq!(of(b).papers[0].title, "Attention");
    assert_eq!(of(b).papers[0].authors, ["V"]);
    assert!(of(b).has_paper("1706.03762v5") && !of(b).has_paper("1512.03385"));
    // マイライブラリから外しても、Sheaf には残る
    crate::my_library::delete_item(&pool, 1, "1706.03762")
        .await
        .unwrap();
    let req = SheafUpdate {
        remove_papers: vec!["1512.03385".into()],
        ..Default::default()
    };
    update(&pool, &me, a, &req).await.unwrap();
    delete(&pool, 1, b).await.unwrap();
    let all = list(&pool, &me).await.unwrap();
    assert_eq!(keys(&all[0]), ["1706.03762"]);
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sheaf_papers")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 1);
}

#[tokio::test]
async fn only_readable_papers_are_linked_and_shown() {
    let pool = pool().await;
    let me = user(1, false);
    let a = create(&pool, 1, &named("A")).await.unwrap();
    let pdf = format!("pdf:{}", "a".repeat(64));
    let web = paper_reader_shared::mylib::article_key("https://example.com/x");
    // 持っていない PDF・登録していない記事・題名の無い論文・壊れた ID は入らず、一緒に頼んだものも入らない
    for bad in [
        paper(&pdf, "PDF"),
        paper(&web, "記事"),
        paper("1512.03385", " "),
        paper("../etc", "x"),
    ] {
        let req = add_papers(&[paper("1706.03762", "ok"), bad]);
        assert!(update(&pool, &me, a, &req).await.is_err());
    }
    assert!(list(&pool, &me).await.unwrap()[0].papers.is_empty());
    // 記事は、マイライブラリの URL を使う（画面から来た URL は使わない）
    crate::my_library::put_article(&pool, 1, &web, "記事", "https://example.com/x", 10)
        .await
        .unwrap();
    let fake = SheafPaper {
        url: "javascript:alert(1)".into(),
        ..paper(&web, "記事")
    };
    update(&pool, &me, a, &add_papers(&[fake])).await.unwrap();
    assert_eq!(
        list(&pool, &me).await.unwrap()[0].papers[0].url,
        "https://example.com/x"
    );
    // 期限が過ぎた PDF は、題名も出さない
    sqlx::query(
        "INSERT INTO sheaf_papers (sheaf_id, user_id, item_key, title, added_at) VALUES (?, 1, ?, 'ひみつ', 0)",
    )
    .bind(a)
    .bind(&pdf)
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(list(&pool, &me).await.unwrap()[0].papers.len(), 1);
    // ほかの人の Sheaf には入れられない
    let other = user(2, false);
    let req = add_papers(&[paper("1706.03762", "x")]);
    assert!(update(&pool, &other, a, &req).await.is_err());
}

#[tokio::test]
async fn the_number_of_papers_is_capped() {
    let pool = pool().await;
    let me = user(1, false);
    let a = create(&pool, 1, &named("A")).await.unwrap();
    let many: Vec<SheafPaper> = (0..MAX_SHEAF_PAPERS + 1)
        .map(|i| paper(&format!("2301.{i:05}"), "t"))
        .collect();
    assert!(update(&pool, &me, a, &add_papers(&many)).await.is_err());
    for part in many[..MAX_SHEAF_PAPERS].chunks(MAX_SHEAF_PAPERS_AT_ONCE) {
        update(&pool, &me, a, &add_papers(part)).await.unwrap();
    }
    let last = &many[MAX_SHEAF_PAPERS..];
    assert!(update(&pool, &me, a, &add_papers(last)).await.is_err());
    assert_eq!(
        list(&pool, &me).await.unwrap()[0].papers.len(),
        MAX_SHEAF_PAPERS
    );
}

#[tokio::test]
async fn sheaves_belong_to_their_owner() {
    let pool = pool().await;
    let (me, other) = (user(1, false), user(2, false));
    let a = create(&pool, 1, &named("A")).await.unwrap();
    assert!(list(&pool, &other).await.unwrap().is_empty());
    let rename = SheafUpdate {
        name: Some("x".into()),
        ..Default::default()
    };
    assert!(update(&pool, &other, a, &rename).await.is_err());
    assert!(update(&pool, &other, a, &add(&[tree(0)])).await.is_err());
    assert!(delete(&pool, 2, a).await.is_err());
    let mine = list(&pool, &me).await.unwrap();
    assert_eq!((mine[0].name.as_str(), mine[0].items.len()), ("A", 0));
}

#[tokio::test]
async fn only_visible_things_are_linked_and_shown() {
    let pool = pool().await;
    let me = user(1, false);
    let a = create(&pool, 1, &named("A")).await.unwrap();
    let t = crate::trees::create_tree(&pool, 2, "ひみつ").await.unwrap();
    let c = chart(&pool, 2, "ひみつの図").await;
    for item in [tree(t), c, tree(999)] {
        assert!(update(&pool, &me, a, &add(&[item])).await.is_err());
    }
    let share = |on: bool| TreeUpdate {
        shared: Some(on),
        ..Default::default()
    };
    let owner = user(2, false);
    crate::trees::update_tree(&pool, &owner, t, &share(true))
        .await
        .unwrap();
    update(&pool, &me, a, &add(&[tree(t)])).await.unwrap();
    assert_eq!(titles(&list(&pool, &me).await.unwrap()[0]), ["ひみつ"]);
    // 共有が止まったら題名も出さず、戻せばまた出る
    crate::trees::update_tree(&pool, &owner, t, &share(false))
        .await
        .unwrap();
    assert!(list(&pool, &me).await.unwrap()[0].items.is_empty());
    crate::trees::update_tree(&pool, &owner, t, &share(true))
        .await
        .unwrap();
    assert_eq!(list(&pool, &me).await.unwrap()[0].items.len(), 1);
}

#[tokio::test]
async fn deleting_a_tree_or_chart_removes_the_link() {
    let pool = pool().await;
    let me = user(1, false);
    let t = crate::trees::create_tree(&pool, 1, "T").await.unwrap();
    let c = chart(&pool, 1, "C").await;
    let a = create(&pool, 1, &named("A")).await.unwrap();
    update(&pool, &me, a, &add(&[tree(t), c])).await.unwrap();
    crate::trees::delete_tree(&pool, 1, t).await.unwrap();
    crate::lineage::delete_chart(&pool, 1, c.id).await.unwrap();
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sheaf_items")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 0);
}

#[tokio::test]
async fn bad_requests_change_nothing_and_counts_are_capped() {
    let pool = pool().await;
    let me = user(1, false);
    assert!(create(&pool, 1, &named(" ")).await.is_err());
    let a = create(&pool, 1, &named("A")).await.unwrap();
    // 途中で断られたら、名前も変えない
    let req = SheafUpdate {
        name: Some("B".into()),
        add: vec![tree(999)],
        ..Default::default()
    };
    assert!(update(&pool, &me, a, &req).await.is_err());
    assert_eq!(list(&pool, &me).await.unwrap()[0].name, "A");
    let many = vec![tree(0); MAX_SHEAF_ITEMS + 1];
    assert!(update(&pool, &me, a, &add(&many)).await.is_err());
    for i in 1..MAX_SHEAVES {
        create(&pool, 1, &named(&format!("S{i}"))).await.unwrap();
    }
    assert!(create(&pool, 1, &named("多すぎ")).await.is_err());
    assert!(create(&pool, 2, &named("別の人")).await.is_ok());
}
