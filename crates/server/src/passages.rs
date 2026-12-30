//! 本文の段落（`/api/passages`）: 画面が取り出した本文を場所つきで受け取り、埋め込みを付けて検索できるようにする。
//!
//! - 利用者ごとに持つ。期限の過ぎた共有の PDF・もう持っていない PDF の段落は使わない（[`READABLE`]）
//! - 埋め込みは後ろで作る（受け取りは待たせない）。Ollama がモデルを 1 つずつしか載せられない Mac では、
//!   LLM と交互に呼ぶたびに数秒の載せ替えが起きる。LLM の枠の中でまとめて作り、終わったら LLM を載せ直しておく。
//!   1 次元 1 バイトに丸めて、読む量を 4 分の 1 にする

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use axum::Json;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Query, State};
use paper_reader_shared::passage::{IndexState, PassagesPut, SourceRef, chunk};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;

use crate::AppState;
use crate::auth::CurrentUser;
use crate::clock::now_secs;
use crate::error::{AppError, AppResult, json_body};
use crate::knowledge;
use crate::my_library::valid_tag_key;

/// 1 人が取り込める文書の数（超えたら古いものから消す。取り込み直せる）
const MAX_DOCS: i64 = 1_000;
/// 1 回に埋め込みを頼む段落の数
const EMBED_BATCH: i64 = 32;
/// LLM の枠を 1 回取るあいだに作る段落の数（およそ 5 秒。長い文書の途中で、ほかの人の解説に譲る）
const EMBED_PER_TURN: usize = 128;
/// 覚えておく問い合わせの埋め込みの数
const QUERY_CACHE: usize = 64;
const EMBED_TIMEOUT: Duration = Duration::from_secs(60);
const QUERY_TIMEOUT: Duration = Duration::from_secs(15);
/// 根拠として画面に出す書き出しの長さ
const QUOTE_CHARS: usize = 120;

/// 読んでよい段落か（PDF は、持っていて期限内のものだけ）。`p` は doc_passages の別名。
const READABLE: &str = "(p.item_key NOT LIKE 'pdf:%' OR EXISTS (
    SELECT 1 FROM pdf_docs d WHERE d.user_id = p.user_id AND 'pdf:' || d.sha256 = p.item_key
      AND (d.expires_at IS NULL OR d.expires_at > unixepoch())))";

#[derive(Debug, Deserialize)]
pub struct KeyQuery {
    pub key: String,
}

pub fn key_of(q: Result<Query<KeyQuery>, QueryRejection>) -> AppResult<String> {
    let Query(q) = q.map_err(|_| AppError::BadRequest("key を指定してください".into()))?;
    valid_tag_key(&q.key).map_err(AppError::BadRequest)
}

/// 段落 1 つ。
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub key: String,
    pub title: String,
    pub seq: i64,
    pub loc: u32,
    pub text: String,
    pub score: f32,
}

impl Found {
    /// `hint` に当たる文を引いた根拠（[`quote_for`]）。
    pub fn source_for(&self, hint: &str, words: &[&str]) -> SourceRef {
        SourceRef {
            loc: self.loc,
            quote: quote_for(&self.text, hint, words),
        }
    }
}

pub fn quote(text: &str) -> String {
    let mut q: String = text.chars().take(QUOTE_CHARS).collect();
    if text.chars().count() > QUOTE_CHARS {
        q.push('…');
    }
    q
}

/// 抜粋の、`hint`（要点や質問の文）に当たる文からの引用。段落の頭は、許諾の文や前の話題のことがあるため。
/// 数・英単語・漢字とカタカナの並びの重なりで選び、手がかりが無ければ段落の頭から。`words` はその項目でよく出る語。
pub fn quote_for(text: &str, hint: &str, words: &[&str]) -> String {
    // 本文の組版で入る見えない文字は、抜き書きに残さない
    let text: String = text
        .chars()
        .filter(|c| !matches!(c, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{2060}'..='\u{2064}' | '\u{feff}'))
        .collect();
    let text = text.as_str();
    let hint = hint.to_lowercase();
    let terms: Vec<&str> = hint
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '.'))
        .map(|t| t.trim_matches('.'))
        .filter(|t| t.len() >= 3 || (t.len() == 2 && t.bytes().all(|b| b.is_ascii_digit())))
        .collect();
    let solid = |c: char| !c.is_ascii() && c.is_alphabetic() && !('ぁ'..='ゟ').contains(&c);
    let chars: Vec<char> = hint.chars().collect();
    let pairs: Vec<String> = chars
        .windows(2)
        .filter(|w| w.iter().all(|c| solid(*c)))
        .map(|w| w.iter().collect())
        .collect();
    let score = |s: &str| -> usize {
        let s = s.to_lowercase();
        let hits = |list: &[&str]| list.iter().filter(|w| s.contains(**w)).count();
        3 * hits(&terms) + hits(words) + pairs.iter().filter(|p| s.contains(p.as_str())).count()
    };
    let mut best = (0, 0);
    let mut start = 0;
    let mut it = text.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        let next = it.peek().map(|(_, n)| *n);
        let end = c == '。'
            || (matches!(c, '.' | '?' | '!') && next.is_none_or(char::is_whitespace))
            || next.is_none();
        if !end {
            continue;
        }
        let stop = i + c.len_utf8();
        let n = score(&text[start..stop]);
        if n > best.0 {
            best = (n, start);
        }
        start = stop;
    }
    let from = text[best.1..].trim_start();
    if best.1 == 0 {
        quote(from)
    } else {
        format!("…{}", quote(from))
    }
}

/// 正規化した埋め込みを 1 次元 1 バイトに丸める。
pub fn quantize(v: &[f32]) -> Vec<u8> {
    v.iter()
        .map(|x| ((x * 127.0).round().clamp(-127.0, 127.0) as i8) as u8)
        .collect()
}

/// 丸めた埋め込みと、丸めていない問い合わせの類似度。
pub fn similarity(a: &[u8], q: &[f32]) -> f32 {
    if a.len() != q.len() {
        return -1.0;
    }
    a.iter()
        .zip(q)
        .map(|(x, y)| f32::from(*x as i8) / 127.0 * y)
        .sum()
}

pub async fn index_state(pool: &SqlitePool, user_id: i64, key: &str) -> sqlx::Result<IndexState> {
    let (n, e): (i64, i64) = sqlx::query_as(
        "SELECT COUNT(*), COUNT(embedding) FROM doc_passages WHERE user_id = ? AND item_key = ?",
    )
    .bind(user_id)
    .bind(key)
    .fetch_one(pool)
    .await?;
    Ok(IndexState {
        passages: n as usize,
        embedded: e as usize,
    })
}

/// 段落を入れ替える。中身が前と同じなら何もしない（訳・埋め込み・要点を残す）。入れ替えたら true。
pub async fn replace(pool: &SqlitePool, user_id: i64, req: &PassagesPut) -> AppResult<bool> {
    let items = chunk(&req.passages);
    if items.is_empty() {
        return Err(AppError::BadRequest(
            "本文の文字を取り出せませんでした（画像だけの PDF は使えません）".into(),
        ));
    }
    let mut h = Sha256::new();
    for p in &items {
        h.update(p.loc.to_le_bytes());
        h.update((p.text.len() as u64).to_le_bytes());
        h.update(p.text.as_bytes());
    }
    let hash = crate::auth::hex(&h.finalize());
    let mut tx = pool.begin().await?;
    let old: Option<String> =
        sqlx::query_scalar("SELECT hash FROM doc_titles WHERE user_id = ? AND item_key = ?")
            .bind(user_id)
            .bind(&req.key)
            .fetch_optional(&mut *tx)
            .await?;
    let title = crate::read_later::clean_text(&req.title, 500);
    sqlx::query(
        "INSERT INTO doc_titles (user_id, item_key, title, hash, updated_at) VALUES (?, ?, ?, ?, ?)
         ON CONFLICT(user_id, item_key) DO UPDATE SET title = excluded.title, hash = excluded.hash, updated_at = excluded.updated_at",
    )
    .bind(user_id)
    .bind(&req.key)
    .bind(&title)
    .bind(&hash)
    .bind(now_secs())
    .execute(&mut *tx)
    .await?;
    if old.as_deref() == Some(hash.as_str()) {
        tx.commit().await?;
        return Ok(false);
    }
    for sql in [
        "DELETE FROM doc_passages WHERE user_id = ? AND item_key = ?",
        "DELETE FROM paper_cards WHERE user_id = ? AND item_key = ?",
    ] {
        sqlx::query(sql)
            .bind(user_id)
            .bind(&req.key)
            .execute(&mut *tx)
            .await?;
    }
    for (i, p) in items.iter().enumerate() {
        sqlx::query(
            "INSERT INTO doc_passages (user_id, item_key, seq, loc, text) VALUES (?, ?, ?, ?, ?)",
        )
        .bind(user_id)
        .bind(&req.key)
        .bind(i as i64)
        .bind(p.loc)
        .bind(&p.text)
        .execute(&mut *tx)
        .await?;
    }
    // 上限を超えたら、古く取り込んだ文書から消す
    for table in ["doc_passages", "paper_cards", "doc_titles"] {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "DELETE FROM {table} WHERE user_id = ?1 AND item_key NOT IN
               (SELECT item_key FROM doc_titles WHERE user_id = ?1 ORDER BY updated_at DESC, item_key LIMIT ?2)"
        )))
        .bind(user_id)
        .bind(MAX_DOCS)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(true)
}

/// まだ埋め込みの無い段落に、少しずつ付ける。
async fn embed_all(state: &AppState, user_id: i64, key: &str) -> Result<(), String> {
    let model = state.config.embed_model.clone();
    let mut permit = None;
    let mut in_turn = 0;
    loop {
        if permit.is_none() || in_turn >= EMBED_PER_TURN {
            drop(permit.take());
            permit = Some(
                state
                    .llm_gate
                    .clone()
                    .acquire_owned()
                    .await
                    .map_err(|e| e.to_string())?,
            );
            in_turn = 0;
        }
        let rows: Vec<(i64, String)> = sqlx::query_as(
            "SELECT seq, text FROM doc_passages WHERE user_id = ? AND item_key = ? AND (embedding IS NULL OR embed_model <> ?)
             ORDER BY seq LIMIT ?",
        )
        .bind(user_id)
        .bind(key)
        .bind(&model)
        .bind(EMBED_BATCH)
        .fetch_all(&state.db)
        .await
        .map_err(|e| e.to_string())?;
        if rows.is_empty() {
            // 次の解説を待たせないよう、LLM を載せ直しておく
            crate::explain::reload_model(state).await;
            return Ok(());
        }
        in_turn += rows.len();
        let inputs: Vec<String> = rows
            .iter()
            .map(|(_, t)| knowledge::document_input(&model, "none", t))
            .collect();
        let vectors = knowledge::embed(state, &inputs, EMBED_TIMEOUT).await?;
        for ((seq, text), v) in rows.iter().zip(vectors) {
            // 作っている間に入れ替わった段落には付けない（文字も比べる）
            sqlx::query(
                "UPDATE doc_passages SET embedding = ?, embed_model = ?
                 WHERE user_id = ? AND item_key = ? AND seq = ? AND text = ?",
            )
            .bind(quantize(&v))
            .bind(&model)
            .bind(user_id)
            .bind(key)
            .bind(seq)
            .bind(text)
            .execute(&state.db)
            .await
            .map_err(|e| e.to_string())?;
        }
    }
}

/// `GET /api/passages?key=`
pub async fn get_state(
    State(state): State<AppState>,
    user: CurrentUser,
    query: Result<Query<KeyQuery>, QueryRejection>,
) -> AppResult<Json<IndexState>> {
    let key = key_of(query)?;
    Ok(Json(index_state(&state.db, user.id, &key).await?))
}

/// `PUT /api/passages` — 本文を受け取る。埋め込みは後ろで作る。
pub async fn put_passages(
    State(state): State<AppState>,
    user: CurrentUser,
    body: Result<Json<PassagesPut>, JsonRejection>,
) -> AppResult<Json<IndexState>> {
    let mut req = json_body(body)?;
    req.key = valid_tag_key(&req.key).map_err(AppError::BadRequest)?;
    if req.key.starts_with("pdf:") {
        crate::biblio::valid_node_id(&state.db, user.id, &req.key).await?;
    }
    store(&state.db, user.id, &req).await?;
    let now = index_state(&state.db, user.id, &req.key).await?;
    if now.embedded < now.passages && !state.config.embed_model.is_empty() {
        let (state, key) = (state.clone(), req.key.clone());
        tokio::spawn(async move {
            if let Err(e) = embed_all(&state, user.id, &key).await {
                tracing::warn!(error = %e, "failed to embed passages");
            }
        });
    }
    Ok(Json(now))
}

/// 本文の段落を保存し、この論文の引用を照らし直す。
pub async fn store(pool: &SqlitePool, user_id: i64, req: &PassagesPut) -> AppResult<()> {
    replace(pool, user_id, req).await?;
    // 照らし直せなくても、本文は使える
    if let Err(e) = crate::sheaf_draft::recheck(pool, user_id, &req.key).await {
        tracing::warn!(error = %e, "failed to check the quotes again");
    }
    Ok(())
}

/// 本文から作ったもの（要点など）を見せてよいか。PDF は、持っていて期限内のものだけ。
pub async fn readable(pool: &SqlitePool, user_id: i64, key: &str) -> sqlx::Result<bool> {
    let Some(sha) = key.strip_prefix("pdf:") else {
        return Ok(true);
    };
    let ok: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM pdf_docs WHERE user_id = ? AND sha256 = ? AND (expires_at IS NULL OR expires_at > ?)",
    )
    .bind(user_id)
    .bind(sha)
    .bind(now_secs())
    .fetch_optional(pool)
    .await?;
    Ok(ok.is_some())
}

/// 1 つの文書の段落（順番どおり）。
pub async fn of_doc(pool: &SqlitePool, user_id: i64, key: &str) -> sqlx::Result<Vec<Found>> {
    let rows: Vec<(i64, i64, String, String)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT p.seq, p.loc, p.text, COALESCE(t.title, '') FROM doc_passages p
         LEFT JOIN doc_titles t ON t.user_id = p.user_id AND t.item_key = p.item_key
         WHERE p.user_id = ? AND p.item_key = ? AND {READABLE} ORDER BY p.seq"
    )))
    .bind(user_id)
    .bind(key)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(seq, loc, text, title)| Found {
            key: key.to_string(),
            title,
            seq,
            loc: loc as u32,
            text,
            score: 0.0,
        })
        .collect())
}

/// 問い合わせの埋め込み（同じ問い合わせは覚えておく。要点の項目ごとの言葉はいつも同じなので、モデルの載せ替えを避けられる）。
pub async fn embed_query(state: &AppState, q: &str) -> Result<Vec<f32>, String> {
    static CACHE: std::sync::Mutex<Vec<(String, Vec<f32>)>> = std::sync::Mutex::new(Vec::new());
    let input = knowledge::query_input(&state.config.embed_model, q);
    let id = format!("{}\n{input}", state.config.embed_model);
    let lock = || CACHE.lock().unwrap_or_else(|p| p.into_inner());
    if let Some((_, v)) = lock().iter().find(|(k, _)| *k == id) {
        return Ok(v.clone());
    }
    let v = knowledge::embed(state, &[input], QUERY_TIMEOUT)
        .await?
        .pop()
        .ok_or("埋め込みが空です")?;
    let mut cache = lock();
    if cache.len() >= QUERY_CACHE {
        cache.remove(0);
    }
    cache.push((id, v.clone()));
    Ok(v)
}

/// 質問に近い段落を、近い順に `k` 件（1 つの文書からは `per_doc` 件まで）。`key`・`tag` は空なら絞らない。
pub async fn search(
    pool: &SqlitePool,
    user_id: i64,
    vector: &[f32],
    key: &str,
    tag: &str,
    k: usize,
    per_doc: usize,
) -> sqlx::Result<Vec<Found>> {
    let rows: Vec<(String, i64, Vec<u8>)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT p.item_key, p.seq, p.embedding FROM doc_passages p
         WHERE p.user_id = ?1 AND p.embedding IS NOT NULL AND (?2 = '' OR p.item_key = ?2)
           AND (?3 = '' OR EXISTS (SELECT 1 FROM paper_tags g
                WHERE g.user_id = ?1 AND g.item_key = p.item_key AND g.tag = ?3))
           AND {READABLE}"
    )))
    .bind(user_id)
    .bind(key)
    .bind(tag)
    .fetch_all(pool)
    .await?;
    closest(pool, user_id, vector, rows, k, per_doc).await
}

/// [`search`] と同じだが、`keys` の文書だけから探す。
pub async fn search_within(
    pool: &SqlitePool,
    user_id: i64,
    vector: &[f32],
    keys: &HashSet<String>,
    k: usize,
    per_doc: usize,
) -> sqlx::Result<Vec<Found>> {
    let list = serde_json::to_string(keys).unwrap_or_default();
    let rows: Vec<(String, i64, Vec<u8>)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT p.item_key, p.seq, p.embedding FROM doc_passages p
         WHERE p.user_id = ?1 AND p.embedding IS NOT NULL
           AND p.item_key IN (SELECT value FROM json_each(?2)) AND {READABLE}"
    )))
    .bind(user_id)
    .bind(list)
    .fetch_all(pool)
    .await?;
    closest(pool, user_id, vector, rows, k, per_doc).await
}

/// 近い順に並べて、`k` 件の本文を読む。
async fn closest(
    pool: &SqlitePool,
    user_id: i64,
    vector: &[f32],
    rows: Vec<(String, i64, Vec<u8>)>,
    k: usize,
    per_doc: usize,
) -> sqlx::Result<Vec<Found>> {
    let mut hits: Vec<(f32, String, i64)> = rows
        .into_iter()
        .map(|(key, seq, e)| (similarity(&e, vector), key, seq))
        .collect();
    hits.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut used: HashMap<String, usize> = HashMap::new();
    let mut out = Vec::new();
    for (score, key, seq) in hits {
        let n = used.entry(key.clone()).or_insert(0);
        if *n >= per_doc {
            continue;
        }
        *n += 1;
        let row: Option<(i64, String, String)> = sqlx::query_as(
            "SELECT p.loc, p.text, COALESCE(t.title, '') FROM doc_passages p
             LEFT JOIN doc_titles t ON t.user_id = p.user_id AND t.item_key = p.item_key
             WHERE p.user_id = ? AND p.item_key = ? AND p.seq = ?",
        )
        .bind(user_id)
        .bind(&key)
        .bind(seq)
        .fetch_optional(pool)
        .await?;
        if let Some((loc, text, title)) = row {
            out.push(Found {
                key,
                title,
                seq,
                loc: loc as u32,
                text,
                score,
            });
        }
        if out.len() >= k {
            break;
        }
    }
    Ok(out)
}

/// 番号つきの抜粋（プロンプトに入れる）。`budget` 文字に収まる分だけ。使った件数を返す。
pub fn numbered(items: &[Found], budget: usize, with_title: bool) -> (String, usize) {
    let mut out = String::new();
    let mut used = 0;
    for (i, f) in items.iter().enumerate() {
        let head = if with_title {
            format!("[{}] （{}）", i + 1, f.title)
        } else {
            format!("[{}] ", i + 1)
        };
        let len = head.chars().count() + f.text.chars().count();
        if i > 0 && used + len > budget {
            return (out, i);
        }
        used += len;
        out.push_str(&head);
        out.push_str(&f.text);
        out.push_str("\n\n");
    }
    (out, items.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use paper_reader_shared::passage::Passage;

    #[test]
    fn the_quote_starts_at_the_sentence_that_supports_the_point() {
        let text = "Provided proper attribution is provided, Google grants permission. \
                    We propose a new simple network architecture, the Transformer. \
                    Our model achieves 28.4 BLEU on the task.";
        let q = quote_for(text, "Transformer を提案した", &["propose"]);
        assert!(q.starts_with("…We propose"), "{q}");
        assert!(quote_for(text, "28.4 を達成", &[]).starts_with("…Our model"));
        // 手がかりが無ければ、これまでどおり頭から
        assert!(quote_for(text, "目的", &[]).starts_with("Provided"));
        let ja = "本発明は電池に関する。硫化物系の固体電解質は、伝導度が高い。";
        assert!(quote_for(ja, "固体電解質の伝導度", &[]).starts_with("…硫化物系"));
    }

    fn put(key: &str, text: &str) -> PassagesPut {
        PassagesPut {
            key: key.into(),
            title: format!("T {key}"),
            passages: vec![Passage {
                loc: 1,
                text: text.into(),
            }],
        }
    }

    async fn set_vector(pool: &SqlitePool, uid: i64, key: &str, v: &[f32]) {
        sqlx::query("UPDATE doc_passages SET embedding = ? WHERE user_id = ? AND item_key = ?")
            .bind(quantize(v))
            .bind(uid)
            .bind(key)
            .execute(pool)
            .await
            .unwrap();
    }

    #[test]
    fn quantized_similarity_is_close() {
        let v = knowledge::normalize(vec![0.3, -0.5, 0.8]).unwrap();
        assert!((similarity(&quantize(&v), &v) - 1.0).abs() < 0.02);
        assert_eq!(similarity(&[1, 2], &v), -1.0);
    }

    #[tokio::test]
    async fn same_text_is_not_reindexed_and_users_are_separate() {
        let pool = crate::test_db::with_users(&[(1, "a", false), (2, "b", false)]).await;
        assert!(
            replace(&pool, 1, &put("1706.03762", "hello"))
                .await
                .unwrap()
        );
        set_vector(&pool, 1, "1706.03762", &[1.0, 0.0]).await;
        assert!(
            !replace(&pool, 1, &put("1706.03762", "hello"))
                .await
                .unwrap()
        );
        assert_eq!(
            index_state(&pool, 1, "1706.03762").await.unwrap().embedded,
            1
        );
        assert_eq!(
            search(&pool, 1, &[1.0, 0.0], "", "", 5, 3)
                .await
                .unwrap()
                .len(),
            1
        );
        assert!(
            search(&pool, 2, &[1.0, 0.0], "", "", 5, 3)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            replace(&pool, 1, &put("1706.03762", "changed"))
                .await
                .unwrap()
        );
        assert_eq!(
            index_state(&pool, 1, "1706.03762").await.unwrap().embedded,
            0
        );
    }

    #[tokio::test]
    async fn expired_or_removed_pdfs_are_not_searched() {
        let pool = crate::test_db::with_users(&[(1, "a", false)]).await;
        let sha = "c".repeat(64);
        let key = format!("pdf:{sha}");
        replace(&pool, 1, &put(&key, "secret")).await.unwrap();
        set_vector(&pool, 1, &key, &[1.0]).await;
        // 持っていない PDF
        assert!(
            search(&pool, 1, &[1.0], "", "", 5, 3)
                .await
                .unwrap()
                .is_empty()
        );
        sqlx::query("INSERT INTO pdf_docs (user_id, title, filename, size, sha256, created_at, fetched) VALUES (1, 'P', 'p', 1, ?, 0, 0)")
            .bind(&sha)
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            search(&pool, 1, &[1.0], "", "", 5, 3).await.unwrap().len(),
            1
        );
        sqlx::query("UPDATE pdf_docs SET expires_at = 1")
            .execute(&pool)
            .await
            .unwrap();
        assert!(
            search(&pool, 1, &[1.0], "", "", 5, 3)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(of_doc(&pool, 1, &key).await.unwrap().is_empty());
        assert!(!readable(&pool, 1, &key).await.unwrap());
        assert!(readable(&pool, 1, "1706.03762").await.unwrap());
    }

    #[test]
    fn numbered_stays_within_the_budget() {
        let f = |t: &str| Found {
            key: "k".into(),
            title: "T".into(),
            seq: 0,
            loc: 0,
            text: t.into(),
            score: 0.0,
        };
        let items = [f(&"a".repeat(50)), f(&"b".repeat(50))];
        let (s, n) = numbered(&items, 70, false);
        assert_eq!(n, 1);
        assert!(s.starts_with("[1] a") && !s.contains('b'));
        assert_eq!(numbered(&items, 1000, true).1, 2);
    }

    #[test]
    fn quotes_drop_invisible_characters() {
        let q = quote_for(
            "The model\u{200b} is \u{2062}small\u{ad}.",
            "model small",
            &[],
        );
        assert_eq!(q, "The model is small.");
    }
}
