//! ブラウザーの AI エージェント（WebMCP）のツールの入口（`/api/agent/*`）。
//!
//! - assets/webmcp.js のツールは全部ここを通る。渡してよい範囲・一時停止・管理者の決まり・情報の区分を、サーバーで確かめる
//! - 社外秘・極秘のものは、題名も、あることも知らせない
//! - 渡したものの短い説明を操作の記録に残す（質問の文・検索の言葉は残さない）

use std::collections::HashSet;
use std::time::Duration;

use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use paper_reader_shared::agent::{
    AgentCall, AgentPolicy, AgentPrefs, AgentReply, AgentScope, AgentSettings, MAX_CHECK_PAPERS,
    agent_name, check_tool, may_hand_over, passed_titles,
};
use paper_reader_shared::ai_import::WEBMCP_LINEAGE_TOOL;
use paper_reader_shared::lineage::{LineageCreated, SPEC, TEMPLATE_XML};
use paper_reader_shared::listing::matches_query;
use paper_reader_shared::normalize_whitespace;
use paper_reader_shared::paper_packet::openable_id;
use paper_reader_shared::passage::{CardEntry, MAX_QUESTION_CHARS, loc_label};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::SqlitePool;

use crate::AppState;
use crate::app_settings;
use crate::auth::CurrentUser;
use crate::clock::now_secs;
use crate::error::{AppError, AppResult, json_body};
use crate::{passages, research, secrecy};

const POLICY_KEY: &str = "agent";
/// 1 回に渡す論文・用語の数
const MAX_PAPERS: usize = 50;
const MAX_GLOSSARY: usize = 200;
const MAX_SELECTION_CHARS: usize = 2_000;
const MAX_DRAFT_CHARS: usize = paper_reader_shared::discussion::MAX_COMMENT_CHARS;
/// 質問の根拠にする段落の数と、抜粋の合計の長さ
const EXCERPTS: usize = 8;
const PER_DOC: usize = 3;
const EXCERPT_CHARS: usize = 6_000;
const ANSWER_TOKENS: u32 = 900;
const ANSWER_TIMEOUT: Duration = Duration::from_secs(120);

// ───────────── 設定 ─────────────

async fn load_settings(pool: &SqlitePool, user_id: i64) -> sqlx::Result<AgentSettings> {
    let json: Option<String> = sqlx::query_scalar("SELECT json FROM agent_prefs WHERE user_id = ?")
        .bind(user_id)
        .fetch_optional(pool)
        .await?;
    // 読めない設定は、いちばん狭い既定にする
    let prefs = json
        .and_then(|j| serde_json::from_str::<AgentPrefs>(&j).ok())
        .unwrap_or_default();
    Ok(AgentSettings {
        prefs,
        policy: app_settings::load::<AgentPolicy>(pool, POLICY_KEY).await?,
    })
}

/// ツールを使ってよいか確かめる（だめなら 403）。
pub async fn require(state: &AppState, user_id: i64, tool: &str) -> AppResult<AgentSettings> {
    let s = load_settings(&state.db, user_id).await?;
    check_tool(tool, &s).map_err(AppError::Forbidden)?;
    Ok(s)
}

/// `GET /api/agent/settings`
pub async fn get_settings(
    State(state): State<AppState>,
    user: CurrentUser,
) -> AppResult<Json<AgentSettings>> {
    Ok(Json(load_settings(&state.db, user.id).await?))
}

/// `PUT /api/agent/settings` — 自分の範囲と一時停止。
pub async fn put_settings(
    State(state): State<AppState>,
    user: CurrentUser,
    body: Result<Json<AgentPrefs>, JsonRejection>,
) -> AppResult<Json<AgentSettings>> {
    let prefs = json_body(body)?;
    let json = serde_json::to_string(&prefs).map_err(|e| AppError::Internal(e.into()))?;
    sqlx::query(
        "INSERT INTO agent_prefs (user_id, json, updated_at) VALUES (?, ?, ?)
         ON CONFLICT(user_id) DO UPDATE SET json = excluded.json, updated_at = excluded.updated_at",
    )
    .bind(user.id)
    .bind(json)
    .bind(now_secs())
    .execute(&state.db)
    .await?;
    crate::audit::note(format!(
        "AI エージェントに渡す範囲: {}{}",
        prefs.scope.label(),
        if prefs.paused { "・一時停止" } else { "" }
    ));
    Ok(Json(load_settings(&state.db, user.id).await?))
}

/// `PUT /api/agent/policy` — サーバー全体の決まり（Web アプリのアドミンだけ）。
pub async fn put_policy(
    State(state): State<AppState>,
    user: CurrentUser,
    body: Result<Json<AgentPolicy>, JsonRejection>,
) -> AppResult<Json<AgentSettings>> {
    user.require_admin()?;
    let p = json_body(body)?;
    app_settings::save(&state.db, POLICY_KEY, &p).await?;
    crate::audit::note(format!(
        "AI エージェントの決まり: {}・上限は{}",
        if p.enabled {
            "使える"
        } else {
            "使えない"
        },
        p.max_scope.label()
    ));
    Ok(Json(load_settings(&state.db, user.id).await?))
}

// ───────────── 読むツール ─────────────

fn text(args: &Value, key: &str) -> String {
    args.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string()
}

/// 渡してはいけないものの鍵。
pub(crate) async fn hidden(pool: &SqlitePool, user_id: i64) -> sqlx::Result<HashSet<String>> {
    Ok(secrecy::list_for(pool, user_id)
        .await?
        .into_iter()
        .filter(|(_, l)| !may_hand_over(Some(*l)))
        .map(|(k, _)| k)
        .collect())
}

/// 引数の論文の指定（ID・URL・`pdf:<鍵>`）を、保存してある鍵の形にする。
fn key_of(id: &str) -> Option<String> {
    let id = id.trim();
    if id.starts_with("pdf:") {
        return crate::my_library::valid_tag_key(id).ok();
    }
    if let Some(n) = openable_id(id) {
        return Some(crate::arxiv::base_id(&n).to_string());
    }
    None
}

/// 題名などを読むツール（LLM を使わないもの）。ここで扱わないツールなら None。
pub async fn read_tool(
    pool: &SqlitePool,
    user: &CurrentUser,
    call: &AgentCall,
    scope: AgentScope,
) -> AppResult<Option<AgentReply>> {
    let args = &call.args;
    let reply = match call.tool.as_str() {
        "yomu_search_my_library" => search_library(pool, user.id, &text(args, "query")).await?,
        "yomu_check_papers" => check_papers(pool, user.id, args).await?,
        "yomu_list_trees" => list_trees(pool, user).await?,
        "yomu_get_tree" => get_tree(pool, user, args).await?,
        "yomu_current_reading" => current_reading(pool, user.id, args, scope).await?,
        "yomu_get_card" => get_card(pool, user.id, &text(args, "id"), scope).await?,
        "yomu_get_glossary" => glossary(pool, user.id, &text(args, "query")).await?,
        "yomu_lineage_spec" => AgentReply {
            result: json!(format!("{SPEC}\n\nTemplate:\n{TEMPLATE_XML}")),
            passed: "書き方とひな形".into(),
        },
        "yomu_draft_comment" => draft_comment(&text(args, "body"))?,
        _ => return Ok(None),
    };
    Ok(Some(reply))
}

async fn search_library(pool: &SqlitePool, user_id: i64, query: &str) -> AppResult<AgentReply> {
    let hidden = hidden(pool, user_id).await?;
    let (_, tags) = crate::my_library::list_tags(pool, user_id).await?;
    let found: Vec<_> = crate::my_library::list_items(pool, user_id)
        .await?
        .into_iter()
        .filter(|i| !hidden.contains(&i.paper_id))
        .map(|i| {
            let t = tags
                .iter()
                .find(|(k, _)| *k == i.paper_id)
                .map(|(_, t)| t.clone())
                .unwrap_or_default();
            (i, t)
        })
        .filter(|(i, t)| {
            matches_query(
                &[&i.title, &i.authors.join(" "), &t.join(" "), &i.paper_id],
                query,
            )
        })
        .take(MAX_PAPERS)
        .collect();
    let titles: Vec<String> = found.iter().map(|(i, _)| i.title.clone()).collect();
    Ok(AgentReply {
        passed: passed_titles(&titles),
        result: found
            .into_iter()
            .map(|(i, tags)| json!({ "id": i.paper_id, "title": i.title, "authors": i.authors, "tags": tags }))
            .collect(),
    })
}

async fn check_papers(pool: &SqlitePool, user_id: i64, args: &Value) -> AppResult<AgentReply> {
    let papers = args
        .get("papers")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if papers.is_empty() || papers.len() > MAX_CHECK_PAPERS {
        return Err(AppError::BadRequest(format!(
            "papers に 1〜{MAX_CHECK_PAPERS} 件を入れてください"
        )));
    }
    let hidden = hidden(pool, user_id).await?;
    let same = |s: &str| normalize_whitespace(s).to_lowercase();
    let owned: Vec<(String, String)> = crate::my_library::list_items(pool, user_id)
        .await?
        .into_iter()
        // 社外秘のものは「持っている」とも知らせない
        .filter(|i| !hidden.contains(&i.paper_id))
        .map(|i| (i.paper_id, same(&i.title)))
        .collect();
    let skipped: Vec<_> = research::skipped_before(pool, user_id)
        .await?
        .into_iter()
        // 社外秘にしたものは、前に扱ったことも知らせない
        .filter(|s| !s.key.is_empty() && !hidden.contains(&s.key))
        .collect();
    let mut counts = [0usize; 3];
    let result: Vec<Value> = papers
        .iter()
        .map(|p| {
            let (id, title) = (text(p, "id"), text(p, "title"));
            let (key, name) = (key_of(&id), same(&title));
            let hit =
                |k: &str, t: &str| key.as_deref() == Some(k) || (!name.is_empty() && name == t);
            let old = skipped.iter().find(|s| hit(&s.key, &same(&s.title)));
            let mut out = json!({ "id": id, "title": title });
            let status = if owned.iter().any(|(k, t)| hit(k, t)) {
                counts[0] += 1;
                "owned"
            } else if let Some(s) = old {
                counts[1] += 1;
                out["skipped_by"] = json!(if s.by_user { "user" } else { "ai" });
                out["reason"] = json!(s.reason);
                "skipped_before"
            } else {
                counts[2] += 1;
                "new"
            };
            out["status"] = json!(status);
            out
        })
        .collect();
    Ok(AgentReply {
        result: Value::Array(result),
        passed: format!(
            "持っている {} 件・前に見送った {} 件・新しい {} 件",
            counts[0], counts[1], counts[2]
        ),
    })
}

async fn list_trees(pool: &SqlitePool, user: &CurrentUser) -> AppResult<AgentReply> {
    let trees = crate::trees::list_trees(pool, user).await?;
    let names: Vec<String> = trees.iter().map(|t| t.name.clone()).collect();
    // 件数も、渡してよい論文だけで数える（差から、隠した論文があると分かってしまうため）
    let hidden = hidden(pool, user.id).await?;
    let mut counts = Vec::with_capacity(trees.len());
    for t in &trees {
        counts.push(visible_nodes(pool, user, t.id, &hidden).await?.len());
    }
    Ok(AgentReply {
        passed: passed_titles(&names),
        result: trees
            .iter()
            .zip(counts)
            .map(|(t, n)| json!({ "id": t.id, "name": t.name, "owner": t.owner, "mine": t.mine, "papers": n }))
            .collect(),
    })
}

/// 1 つのツリーの、渡してよい論文。持ち主が社外秘にしているものも、自分が社外秘にしているものも除く。
async fn visible_nodes(
    pool: &SqlitePool,
    user: &CurrentUser,
    tree_id: i64,
    hidden: &HashSet<String>,
) -> AppResult<Vec<paper_reader_shared::library::LibraryNode>> {
    let view = crate::trees::resolve(pool, user, Some(tree_id)).await?;
    let nodes = crate::library::tree_nodes(pool, view.owner_id, view.tree_id).await?;
    let nodes = crate::library::hide_confidential(pool, view.owner_id, nodes).await?;
    Ok(nodes
        .into_iter()
        .filter(|n| !hidden.contains(&n.paper_id))
        .collect())
}

async fn get_tree(pool: &SqlitePool, user: &CurrentUser, args: &Value) -> AppResult<AgentReply> {
    let id = args.get("tree_id").and_then(Value::as_i64).unwrap_or(0);
    let hidden = hidden(pool, user.id).await?;
    let nodes = visible_nodes(pool, user, id, &hidden).await?;
    let titles: Vec<String> = nodes.iter().map(|n| n.title.clone()).collect();
    Ok(AgentReply {
        passed: passed_titles(&titles),
        result: nodes
            .iter()
            .map(|n| {
                let parent = n.parent_id.as_ref().filter(|p| !hidden.contains(*p));
                json!({ "id": n.paper_id, "title": n.title, "parent": parent })
            })
            .collect(),
    })
}

/// 画面が知らせた、読んでいる論文と選んでいる文。範囲と区分に合わせて落とす。
async fn current_reading(
    pool: &SqlitePool,
    user_id: i64,
    args: &Value,
    scope: AgentScope,
) -> AppResult<AgentReply> {
    let nothing = || AgentReply {
        result: json!({ "reading": false }),
        passed: "渡せる論文を開いていません".into(),
    };
    let Ok(key) = crate::my_library::valid_tag_key(&text(args, "key")) else {
        return Ok(nothing());
    };
    if !may_hand_over(secrecy::effective(pool, user_id, &key).await?) {
        return Ok(nothing());
    }
    let title = crate::read_later::clean_text(&text(args, "title"), 500);
    let mut result = json!({ "reading": true, "id": key, "title": title });
    let mut passed = format!("「{title}」");
    let selection: String = text(args, "selection")
        .chars()
        .take(MAX_SELECTION_CHARS)
        .collect();
    if !selection.is_empty() {
        if scope >= AgentScope::Excerpts {
            passed.push_str(&format!(
                "と、選んでいる文（{} 文字）",
                selection.chars().count()
            ));
            result["selection"] = json!(selection);
        } else {
            result["selection_withheld"] =
                json!("The user has not allowed handing over text excerpts.");
        }
    }
    Ok(AgentReply { result, passed })
}

async fn get_card(
    pool: &SqlitePool,
    user_id: i64,
    id: &str,
    scope: AgentScope,
) -> AppResult<AgentReply> {
    let none = || AgentReply {
        result: json!({ "card": null, "message": "No card is available for this paper." }),
        passed: "要点はありません".into(),
    };
    let Some(key) = key_of(id) else {
        return Err(AppError::BadRequest("id が論文の ID ではありません".into()));
    };
    if !may_hand_over(secrecy::effective(pool, user_id, &key).await?)
        || !passages::readable(pool, user_id, &key).await?
    {
        return Ok(none());
    }
    let entries: Vec<CardEntry> = crate::paper_card::saved(pool, user_id, &key).await?;
    if entries.is_empty() {
        return Ok(none());
    }
    let card: Vec<Value> = entries
        .iter()
        .map(|e| {
            let points: Vec<Value> = e
                .points
                .iter()
                .map(|p| {
                    let sources: Vec<Value> = p
                        .sources
                        .iter()
                        .map(|s| source(&key, s.loc, &s.quote, scope))
                        .collect();
                    json!({ "text": p.text, "sources": sources, "numbers_to_verify": p.unsupported })
                })
                .collect();
            json!({ "field": e.field.as_str(), "points": points })
        })
        .collect();
    Ok(AgentReply {
        passed: format!("要点 {} 項目（{key}）", card.len()),
        result: json!({ "id": key, "card": card }),
    })
}

/// 根拠の場所。本文の抜粋は、許されているときだけ付ける。
fn source(key: &str, loc: u32, quote: &str, scope: AgentScope) -> Value {
    let mut v = json!({ "where": loc_label(key, loc) });
    if scope >= AgentScope::Excerpts {
        v["quote"] = json!(quote);
    }
    v
}

async fn glossary(pool: &SqlitePool, user_id: i64, query: &str) -> AppResult<AgentReply> {
    let terms: Vec<(String, String)> = crate::glossary::all_for(pool, user_id)
        .await?
        .into_iter()
        .filter(|(s, t)| matches_query(&[s, t], query))
        .take(MAX_GLOSSARY)
        .collect();
    Ok(AgentReply {
        passed: format!("用語 {} 件", terms.len()),
        result: terms
            .iter()
            .map(|(s, t)| json!({ "source": s, "target": t }))
            .collect(),
    })
}

/// 下書きを確かめるだけ（入れるのは画面。送るのは利用者）。
fn draft_comment(body: &str) -> AppResult<AgentReply> {
    let n = body.chars().count();
    if n == 0 || n > MAX_DRAFT_CHARS {
        return Err(AppError::BadRequest(format!(
            "body は 1〜{MAX_DRAFT_CHARS} 文字で書いてください"
        )));
    }
    Ok(AgentReply {
        result: json!({ "drafted": true, "message": "The draft is in the comment box. The user decides whether to post it." }),
        passed: format!("下書き {n} 文字を受け取りました"),
    })
}

// ───────────── 質問（この Mac の LLM で答えを作ってから渡す） ─────────────

async fn ask_library(
    state: &AppState,
    user_id: i64,
    args: &Value,
    scope: AgentScope,
) -> AppResult<AgentReply> {
    let question = text(args, "question");
    if question.is_empty() || question.chars().count() > MAX_QUESTION_CHARS {
        return Err(AppError::BadRequest(format!(
            "question は 1〜{MAX_QUESTION_CHARS} 文字で書いてください"
        )));
    }
    if state.config.embed_model.is_empty() {
        return Err(AppError::BadRequest(
            "このサーバーではライブラリへの質問を使えません".into(),
        ));
    }
    let hidden = hidden(&state.db, user_id).await?;
    let vector = passages::embed_query(state, &question)
        .await
        .map_err(AppError::ServiceUnavailable)?;
    // 社外秘のものを除いても足りるように、多めに探す
    let mut found = passages::search(
        &state.db,
        user_id,
        &vector,
        "",
        &text(args, "tag"),
        EXCERPTS + hidden.len().min(200) * PER_DOC,
        PER_DOC,
    )
    .await?;
    found.retain(|f| f.score >= crate::ask::MIN_SCORE && !hidden.contains(&f.key));
    found.truncate(EXCERPTS);
    if found.is_empty() {
        return Ok(AgentReply {
            result: json!({ "answer": null, "message": "Nothing in the user's documents is close to this question." }),
            passed: "近い文書はありませんでした".into(),
        });
    }
    let (excerpts, n) = passages::numbered(&found, EXCERPT_CHARS, true);
    let content = crate::library::complete_json(
        state,
        &format!("{}\n- JSON {{\"answer\": \"答え\"}} だけを出力する。", crate::ask::SYSTEM),
        &format!("抜粋:\n{excerpts}\n\n質問: {question}"),
        json!({ "type": "json_schema", "json_schema": { "name": "answer", "strict": true, "schema": {
            "type": "object", "additionalProperties": false, "required": ["answer"],
            "properties": { "answer": { "type": "string" } } } } }),
        ANSWER_TOKENS,
        ANSWER_TIMEOUT,
    )
    .await?;
    let answer = crate::llm::extract_json_object(&content)
        .and_then(|j| serde_json::from_str::<Value>(&j).ok())
        .map(|v| text(&v, "answer"))
        .filter(|a| !a.is_empty())
        .ok_or_else(|| AppError::ServiceUnavailable("LLM が答えを作れませんでした".into()))?;
    let hint = format!("{question} {answer}");
    let sources: Vec<Value> = found[..n]
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let quote = passages::quote_for(&f.text, &hint, &[]);
            let mut v = source(&f.key, f.loc, &quote, scope);
            v["n"] = json!(i + 1);
            v["id"] = json!(f.key);
            v["title"] = json!(f.title);
            v
        })
        .collect();
    let mut titles: Vec<String> = found[..n].iter().map(|f| f.title.clone()).collect();
    titles.dedup();
    Ok(AgentReply {
        passed: format!("答えと根拠 — {}", passed_titles(&titles)),
        result: json!({ "answer": answer, "sources": sources, "note": "Written by a small local model from the user's documents. Verify numbers in the sources." }),
    })
}

/// `POST /api/agent/call` — 読むツールと質問。
pub async fn post_call(
    State(state): State<AppState>,
    user: CurrentUser,
    body: Result<Json<AgentCall>, JsonRejection>,
) -> AppResult<Json<AgentReply>> {
    let call = json_body(body)?;
    let label = paper_reader_shared::agent::agent_tool(&call.tool)
        .map_or("知らないツール", |t| t.label);
    let who = format!("{} / {label}", agent_name(&call.ai));
    // 断った・失敗したときも、何をしようとしたかを残す
    crate::audit::note(&who);
    let scope = require(&state, user.id, &call.tool).await?.scope();
    let reply = if call.tool == "yomu_ask_library" {
        ask_library(&state, user.id, &call.args, scope).await?
    } else {
        read_tool(&state.db, &user, &call, scope)
            .await?
            .ok_or_else(|| AppError::BadRequest("このツールは別の入口で使います".into()))?
    };
    crate::audit::note(format!("{who} → {}", reply.passed));
    Ok(Json(reply))
}

#[derive(Debug, Deserialize)]
pub struct AgentLineage {
    pub xml: String,
    #[serde(default)]
    pub ai: String,
    /// 結び付ける調査（無ければ 0）
    #[serde(default)]
    pub research_id: i64,
}

/// `POST /api/agent/lineage` — 系統図を作り、調査に結び付ける。
pub async fn post_lineage(
    State(state): State<AppState>,
    user: CurrentUser,
    body: Result<Json<AgentLineage>, JsonRejection>,
) -> AppResult<Json<LineageCreated>> {
    let req = json_body(body)?;
    crate::audit::note(format!("{} / 系統図を作る", agent_name(&req.ai)));
    require(&state, user.id, WEBMCP_LINEAGE_TOOL).await?;
    let made = crate::lineage::create_chart(&state.db, user.id, &req.xml).await?;
    if req.research_id > 0 {
        research::attach_lineage(&state.db, user.id, req.research_id, made.id).await?;
    }
    crate::audit::note(format!(
        "{} / 系統図を作る「{}」",
        agent_name(&req.ai),
        made.title
    ));
    Ok(Json(made))
}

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
        crate::secrecy::set(&pool, 1, "2301.00002", Some(Secrecy::Confidential))
            .await
            .unwrap();
        pool
    }

    async fn call(
        pool: &SqlitePool,
        uid: i64,
        tool: &str,
        args: Value,
        scope: AgentScope,
    ) -> AgentReply {
        let c = AgentCall {
            tool: tool.into(),
            args,
            ai: "Claude".into(),
        };
        read_tool(pool, &user(uid), &c, scope)
            .await
            .unwrap()
            .unwrap()
    }

    #[tokio::test]
    async fn confidential_papers_do_not_appear_in_any_reading_tool() {
        let pool = pool().await;
        for (tool, args) in [
            ("yomu_search_my_library", json!({"query": "battery"})),
            ("yomu_search_my_library", json!({})),
            ("yomu_get_tree", json!({"tree_id": 0})),
            (
                "yomu_check_papers",
                json!({"papers": [{"id": "2301.00002"}]}),
            ),
            ("yomu_get_card", json!({"id": "2301.00002"})),
            (
                "yomu_current_reading",
                json!({"key": "2301.00002", "title": "Secret Battery", "selection": "x"}),
            ),
        ] {
            let r = call(&pool, 1, tool, args, AgentScope::Excerpts).await;
            let all = format!("{}{}", r.result, r.passed);
            assert!(!all.contains("Secret"), "{tool}: {all}");
        }
        let r = call(
            &pool,
            1,
            "yomu_search_my_library",
            json!({"query": "solid"}),
            AgentScope::Titles,
        )
        .await;
        assert_eq!(r.result[0]["id"], "2301.00001");
        assert!(r.passed.contains("1 件: Solid Battery"));
    }

    #[tokio::test]
    async fn counts_and_old_decisions_do_not_reveal_confidential_papers() {
        let pool = pool().await;
        // ツリーの件数は、見せる論文の数と同じ
        let r = call(&pool, 1, "yomu_list_trees", json!({}), AgentScope::Titles).await;
        assert_eq!(r.result[0]["papers"], 1);
        // 社外秘にする前に見送っていても、扱ったことを知らせない（ID でも題名でも）
        let start = paper_reader_shared::agent::ResearchStart {
            ai: "X".into(),
            purpose: "p".into(),
            skipped: vec![paper_reader_shared::agent::SkippedPaper {
                id: "2301.00007".into(),
                title: "Skipped".into(),
                by_user: true,
                ..Default::default()
            }],
            ..Default::default()
        };
        crate::research::start(&pool, 1, &start).await.unwrap();
        crate::secrecy::set(&pool, 1, "2301.00007", Some(Secrecy::Confidential))
            .await
            .unwrap();
        let args =
            json!({"papers": [{"id": "2301.00007"}, {"title": "Skipped"}, {"id": "2301.00002"}]});
        let r = call(&pool, 1, "yomu_check_papers", args, AgentScope::Titles).await;
        for x in r.result.as_array().unwrap() {
            assert_eq!(x["status"], "new", "{x}");
        }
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
                ..Default::default()
            }],
            ..Default::default()
        };
        crate::research::start(&pool, 1, &start).await.unwrap();
        let args = json!({"papers": [
            {"id": "https://arxiv.org/abs/2301.00001v3"}, {"title": " solid  battery "},
            {"id": "2301.00007"}, {"id": "2301.00099", "title": "New"}]});
        let r = call(&pool, 1, "yomu_check_papers", args, AgentScope::Titles).await;
        let s: Vec<_> = r
            .result
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x["status"].as_str().unwrap())
            .collect();
        assert_eq!(s, ["owned", "owned", "skipped_before", "new"]);
        assert_eq!(r.result[2]["reason"], "範囲外");
        assert_eq!(r.result[2]["skipped_by"], "user");
    }

    #[tokio::test]
    async fn the_selected_text_needs_the_excerpt_scope() {
        let pool = pool().await;
        let args =
            json!({"key": "2301.00001", "title": "Solid Battery", "selection": "We propose X."});
        let r = call(
            &pool,
            1,
            "yomu_current_reading",
            args.clone(),
            AgentScope::Summaries,
        )
        .await;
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
        let r = call(
            &pool,
            1,
            "yomu_get_card",
            json!({"id": "2301.00001"}),
            AgentScope::Summaries,
        )
        .await;
        assert!(
            r.result.to_string().contains("目的です") && !r.result.to_string().contains("ORIGINAL")
        );
        let r = call(
            &pool,
            1,
            "yomu_get_card",
            json!({"id": "2301.00001"}),
            AgentScope::Excerpts,
        )
        .await;
        assert!(r.result.to_string().contains("ORIGINAL"));
    }
}
