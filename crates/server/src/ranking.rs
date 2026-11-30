//! 学習ランキング（`GET /api/ranking`, `POST /api/ranking/reset`）。
//!
//! - 単語: 辞書で何度も引いた語ほど、まだ覚えていない語とみなして上に置く（引いた回数の多い順、同じなら最近の順）
//! - 文法: 解説した英文によく出た文法項目ほど、論文を読むのに要る項目とみなして上に置く（その項目を含む英文の数の多い順）
//! - 数え始める時刻（since）はリセットで変えられる。0 ならこれまでの全部（単語は単語帳の累計の検索回数を使う）

use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use paper_reader_shared::{RankedGrammar, RankedWord, RankingReset, RankingResponse};
use sqlx::SqlitePool;

use crate::AppState;
use crate::auth::CurrentUser;
use crate::error::{AppError, AppResult};
use crate::grammar::GrammarData;

/// 出す単語の数
const TOP_WORDS: usize = 30;
/// 基本語を除く前に取る数
const FETCH_WORDS: i64 = 80;

/// 学習の対象にしない、ごく基本的な機能語（誤って選んだ・確かめただけの語が上に来ないように）。
const BASIC_WORDS: &[&str] = &[
    "a", "an", "the", "and", "or", "but", "if", "of", "for", "to", "in", "on", "at", "by", "with",
    "from", "as", "into", "is", "are", "was", "were", "be", "been", "it", "its", "this", "that",
    "these", "those", "we", "our", "us", "i", "you", "he", "she", "they", "their", "them", "not",
    "no", "do", "does", "did", "has", "have", "had", "can", "will", "which", "what", "who",
];

/// ランキングに出す語か（ごく基本的な機能語と、1 文字の語は出さない）。
fn is_rankable(word: &str) -> bool {
    word.chars().count() > 1 && !BASIC_WORDS.contains(&word)
}
/// 出す文法項目の数
const TOP_GRAMMAR: usize = 20;
/// リセットで指定できる時刻の幅（今から 2 日前まで。画面がその日の 0 時を送るため）
const MAX_RESET_AGE_SECS: i64 = 2 * 86_400;

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub async fn get_ranking(
    State(state): State<AppState>,
    user: CurrentUser,
) -> AppResult<Json<RankingResponse>> {
    let since = load_since(&state.db, user.id).await?;
    Ok(Json(build(&state, user.id, since).await?))
}

pub async fn post_reset(
    State(state): State<AppState>,
    user: CurrentUser,
    body: Result<Json<RankingReset>, JsonRejection>,
) -> AppResult<Json<RankingResponse>> {
    let Json(req) =
        body.map_err(|e| AppError::BadRequest(format!("リクエストを解釈できません: {e}")))?;
    let since = validate_since(req.since, now_secs())?;
    sqlx::query(
        "INSERT INTO ranking_state (user_id, since) VALUES (?, ?)
         ON CONFLICT(user_id) DO UPDATE SET since = excluded.since",
    )
    .bind(user.id)
    .bind(since)
    .execute(&state.db)
    .await?;
    tracing::info!(since, "ranking reset");
    Ok(Json(build(&state, user.id, since).await?))
}

/// 0（これまでの全部）か、今から 2 日前までの時刻だけを受け付ける。
fn validate_since(since: i64, now: i64) -> AppResult<i64> {
    if since == 0 || (now - MAX_RESET_AGE_SECS..=now + 60).contains(&since) {
        Ok(since)
    } else {
        Err(AppError::BadRequest(
            "数え始める時刻が正しくありません（今日の 0 時か、0 を指定してください）".into(),
        ))
    }
}

async fn load_since(pool: &SqlitePool, uid: i64) -> sqlx::Result<i64> {
    Ok(
        sqlx::query_scalar::<_, i64>("SELECT since FROM ranking_state WHERE user_id = ?")
            .bind(uid)
            .fetch_optional(pool)
            .await?
            .unwrap_or(0),
    )
}

async fn build(state: &AppState, uid: i64, since: i64) -> sqlx::Result<RankingResponse> {
    let pool = &state.db;
    let (words, lookups) = word_counts(pool, uid, since).await?;
    let mut ranked = Vec::with_capacity(TOP_WORDS);
    for (word, count) in words
        .into_iter()
        .filter(|(w, _)| is_rankable(w))
        .take(TOP_WORDS)
    {
        let note = crate::words::get_note(pool, uid, &word).await?;
        let (meaning, kana) = note.map_or((None, None), |n| {
            (n.meanings.first().cloned().or(n.dict_summary), n.kana)
        });
        ranked.push(RankedWord {
            word,
            count,
            meaning,
            kana,
        });
    }
    let tag_counts: Vec<(String, i64)> = sqlx::query_as(
        "SELECT j.value, COUNT(*) FROM history, json_each(history.tags) AS j
         WHERE history.user_id = ? AND json_valid(history.tags) AND history.updated_at >= ?
         GROUP BY j.value",
    )
    .bind(uid)
    .bind(since)
    .fetch_all(pool)
    .await?;
    let sentences: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM history WHERE user_id = ? AND mode = 'sentence' AND updated_at >= ?",
    )
    .bind(uid)
    .bind(since)
    .fetch_one(pool)
    .await?;
    Ok(RankingResponse {
        since,
        words: ranked,
        grammar: rank_grammar(&state.grammar(), &tag_counts),
        lookups,
        sentences,
    })
}

/// 期間中に引いた回数の多い語と、引いた回数の合計。
async fn word_counts(
    pool: &SqlitePool,
    uid: i64,
    since: i64,
) -> sqlx::Result<(Vec<(String, i64)>, i64)> {
    if since == 0 {
        let words = sqlx::query_as(
            "SELECT word, lookup_count FROM word_notes WHERE user_id = ? AND lookup_count > 0
             ORDER BY lookup_count DESC, last_looked_at DESC LIMIT ?",
        )
        .bind(uid)
        .bind(FETCH_WORDS)
        .fetch_all(pool)
        .await?;
        let total: i64 = sqlx::query_scalar(
            "SELECT COALESCE(SUM(lookup_count), 0) FROM word_notes WHERE user_id = ?",
        )
        .bind(uid)
        .fetch_one(pool)
        .await?;
        return Ok((words, total));
    }
    let words = sqlx::query_as(
        "SELECT word, COUNT(*) AS c FROM word_lookups WHERE user_id = ? AND at >= ?
         GROUP BY word ORDER BY c DESC, MAX(at) DESC LIMIT ?",
    )
    .bind(uid)
    .bind(since)
    .bind(FETCH_WORDS)
    .fetch_all(pool)
    .await?;
    let total: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM word_lookups WHERE user_id = ? AND at >= ?")
            .bind(uid)
            .bind(since)
            .fetch_one(pool)
            .await?;
    Ok((words, total))
}

/// 文法タグの出現回数を、多い順（同じなら文法タグの一覧の順）に並べる。今の一覧に無いタグは除く。
fn rank_grammar(g: &GrammarData, counts: &[(String, i64)]) -> Vec<RankedGrammar> {
    let counts: HashMap<&str, i64> = counts.iter().map(|(id, c)| (id.as_str(), *c)).collect();
    let mut out: Vec<(usize, RankedGrammar)> = g
        .tags
        .iter()
        .enumerate()
        .filter_map(|(i, t)| {
            let count = *counts.get(t.id.as_str())?;
            (count > 0).then(|| {
                (
                    i,
                    RankedGrammar {
                        tag_id: t.id.clone(),
                        name: t.name.clone(),
                        category: t.category.clone(),
                        hint: t.hint.clone(),
                        count,
                    },
                )
            })
        })
        .collect();
    out.sort_by(|(ia, a), (ib, b)| b.count.cmp(&a.count).then(ia.cmp(ib)));
    out.into_iter().take(TOP_GRAMMAR).map(|(_, r)| r).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn words_are_counted_from_since() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();
        for w in ["model", "model", "paper", "model", "paper", "data"] {
            crate::words::record_lookup(&pool, 1, w, 100).await.unwrap();
        }
        // ほかの利用者が引いた語は数えない
        crate::words::record_lookup(&pool, 2, "paper", 100)
            .await
            .unwrap();
        // 古い記録（リセットより前）
        sqlx::query("UPDATE word_lookups SET at = 100 WHERE word = 'data'")
            .execute(&pool)
            .await
            .unwrap();
        let (all, total) = word_counts(&pool, 1, 0).await.unwrap();
        assert_eq!(all[0], ("model".to_string(), 3));
        assert_eq!(total, 6);
        let (recent, total) = word_counts(&pool, 1, 1_000).await.unwrap();
        assert_eq!(
            recent,
            vec![("model".to_string(), 3), ("paper".to_string(), 2)]
        );
        assert_eq!(total, 5);
        assert_eq!(word_counts(&pool, 2, 0).await.unwrap().1, 1);
    }

    #[test]
    fn basic_words_are_not_ranked() {
        for w in ["for", "we", "the", "a", "x"] {
            assert!(!is_rankable(w), "{w}");
        }
        for w in ["egocentric", "training", "whereby"] {
            assert!(is_rankable(w), "{w}");
        }
    }

    #[test]
    fn since_must_be_zero_or_recent() {
        let now = 1_800_000_000;
        assert_eq!(validate_since(0, now).unwrap(), 0);
        assert_eq!(validate_since(now - 3_600, now).unwrap(), now - 3_600);
        assert!(validate_since(now - 3 * 86_400, now).is_err());
        assert!(validate_since(now + 3_600, now).is_err());
        assert!(validate_since(-5, now).is_err());
    }

    #[test]
    fn grammar_is_sorted_by_count_and_skips_unknown_tags() {
        let g = crate::grammar::tests::sample();
        let ids: Vec<String> = g.tags.iter().map(|t| t.id.clone()).collect();
        assert!(ids.len() >= 3);
        let counts = vec![
            (ids[0].clone(), 1),
            (ids[1].clone(), 5),
            (ids[2].clone(), 1),
            ("no-such-tag".to_string(), 99),
        ];
        let r = rank_grammar(&g, &counts);
        assert_eq!(r.len(), 3);
        assert_eq!(r[0].tag_id, ids[1]);
        assert_eq!(r[0].count, 5);
        // 同じ回数なら一覧の順
        assert_eq!(r[1].tag_id, ids[0]);
        assert_eq!(r[2].tag_id, ids[2]);
    }
}
