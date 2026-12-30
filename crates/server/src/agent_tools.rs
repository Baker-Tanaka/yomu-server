//! AI エージェントの読むツール（`yomu_read_sheaf`・`yomu_find_papers`・`yomu_read_paper`・`yomu_ask`）。
//!
//! - 渡してよいか（範囲・一時停止・管理者の決まり）は [`crate::agent`] が先に確かめる
//! - 社外秘・極秘のものは、題名も、件数も、あることも知らせない

use std::collections::HashSet;
use std::time::Duration;

use paper_reader_shared::agent::{AgentReply, AgentScope, MAX_CHECK_PAPERS, passed_titles};
use paper_reader_shared::listing::matches_query;
use paper_reader_shared::normalize_whitespace;
use paper_reader_shared::paper_packet::openable_id;
use paper_reader_shared::passage::{MAX_QUESTION_CHARS, loc_label};
use paper_reader_shared::sheaf::{SheafDetail, SheafInfo, SheafKind};
use paper_reader_shared::sheaf_body::{COLUMN_SETS, SheafCell, public_body};
use serde_json::{Value, json};
use sqlx::SqlitePool;

use crate::AppState;
use crate::agent::hidden;
use crate::auth::CurrentUser;
use crate::error::{AppError, AppResult};
use crate::{passages, research, secrecy};

/// 1 回に渡す論文・用語の数
const MAX_PAPERS: usize = 50;
const MAX_GLOSSARY: usize = 50;
/// 1 つのツリーから渡す論文の数
const MAX_NODES: usize = 200;
const MAX_SELECTION_CHARS: usize = 2_000;
/// 質問の根拠にする段落の数と、抜粋の合計の長さ
const EXCERPTS: usize = 8;
const PER_DOC: usize = 3;
const EXCERPT_CHARS: usize = 6_000;
/// Sheaf で絞るときに、先に多めに集める段落の数
const WIDE: usize = 400;
const ANSWER_TOKENS: u32 = 900;
const ANSWER_TIMEOUT: Duration = Duration::from_secs(120);

pub fn text(args: &Value, key: &str) -> String {
    args.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string()
}

/// 引数の Sheaf の番号（無ければ 0）。文字で送ってくる AI もいる。
pub fn sheaf_id(args: &Value) -> i64 {
    let id = &args["sheaf_id"];
    id.as_i64()
        .or_else(|| id.as_str()?.trim().parse().ok())
        .unwrap_or(0)
}

/// 引数の論文の指定（ID・URL・`pdf:<鍵>`）を、保存してある鍵の形にする。
fn key_of(id: &str) -> Option<String> {
    let id = id.trim();
    if id.starts_with("pdf:") {
        return crate::my_library::valid_tag_key(id).ok();
    }
    openable_id(id).map(|n| crate::arxiv::base_id(&n).to_string())
}

/// AI に任せている自分の Sheaf。
async fn open_sheaves(pool: &SqlitePool, user: &CurrentUser) -> AppResult<Vec<SheafInfo>> {
    Ok(crate::sheaves::list(pool, user)
        .await?
        .into_iter()
        .filter(|s| s.mine && s.ai)
        .collect())
}

async fn open_sheaf(pool: &SqlitePool, user: &CurrentUser, id: i64) -> AppResult<SheafInfo> {
    open_sheaves(pool, user)
        .await?
        .into_iter()
        .find(|s| s.id == id)
        .ok_or_else(|| {
            AppError::NotFound(
                "その Sheaf は、AI に任されていません（利用者が Sheaf の「外の AI にも任せる」をオンにすると使えます）"
                    .into(),
            )
        })
}

// ───────────── Sheaf を読む ─────────────

pub async fn read_sheaf(
    pool: &SqlitePool,
    user: &CurrentUser,
    args: &Value,
    scope: AgentScope,
) -> AppResult<AgentReply> {
    let id = sheaf_id(args);
    if id == 0 {
        return list_sheaves(pool, user).await;
    }
    let info = open_sheaf(pool, user, id).await?;
    let d = crate::sheaf_content::detail(pool, user, id).await?;
    let hidden = hidden(pool, user.id).await?;
    let has_hidden = info.papers.iter().any(|p| hidden.contains(&p.key));
    let body = public_body(&d.body, &hidden, has_hidden);
    let papers: Vec<_> = info
        .papers
        .iter()
        .filter(|p| !hidden.contains(&p.key))
        .collect();
    let mut out = json!({
        "id": id,
        "name": info.name,
        "question": body.question,
        "papers": papers.iter().map(|p| json!({ "id": p.key, "title": p.title })).collect::<Vec<_>>(),
        "graphs": graphs(pool, user, &info, &hidden, scope).await?,
        "columns": body.columns,
        "last_applied_at": d.history.iter().find(|h| h.undone_at == 0).map(|h| h.created_at),
        "new_candidates": candidates(pool, user.id, &info, &hidden).await?,
        "skipped_before": skipped(&d, &hidden),
    });
    if body.columns.is_empty() {
        out["column_examples"] = column_examples();
    }
    let titles: Vec<String> = papers.iter().map(|p| p.title.clone()).collect();
    let mut passed = format!("「{}」の問いと論文 {}", info.name, passed_titles(&titles));
    if scope >= AgentScope::Summaries {
        if has_hidden {
            // 空だと思って書き直さないように、渡していないことは伝える（理由は言わない）
            out["conclusion_withheld"] = json!(
                "Conclusion and open points are not provided for this Sheaf. They may not be empty."
            );
        } else {
            out["conclusion"] = json!(body.conclusion);
            out["open_points"] = json!(body.open_points);
        }
        out["table"] = cells(&body.cells, scope);
        out["glossary"] = glossary(pool, user.id, &body.question, &titles).await?;
        passed.push_str(&format!("・結論・比較表 {} マス", body.cells.len()));
    } else {
        out["withheld"] =
            json!("The user has not allowed handing over the conclusion and the table.");
    }
    if let Some(s) = &d.draft {
        // 直しの依頼は、AI への指示なので範囲に関わらず渡す
        out["draft"] = json!({
            "revision": s.revision,
            "revision_request": s.request,
            "waiting_for_user": s.ready,
            "summary": s.draft.summary,
        });
        if scope >= AgentScope::Summaries {
            let c = &mut out["draft"];
            c["papers"] = s
                .draft
                .papers
                .iter()
                .filter(|p| !hidden.contains(&p.key()))
                .map(|p| json!({ "id": p.key(), "title": p.paper.title, "reason": p.reason }))
                .collect();
            let own: Vec<SheafCell> = s
                .draft
                .cells
                .iter()
                .filter(|c| !hidden.contains(&c.paper))
                .cloned()
                .collect();
            c["table"] = cells(&own, scope);
            c["skipped"] = s
                .draft
                .skipped
                .iter()
                .filter(|x| !hidden.contains(&x.id))
                .map(|x| json!({ "id": x.id, "title": x.title, "reason": x.reason }))
                .collect();
            if let Some(l) = &s.draft.lineage {
                let mut l = l.clone();
                l.papers.retain(|n| !hidden.contains(&n.id));
                l.links
                    .retain(|x| !hidden.contains(&x.from) && !hidden.contains(&x.to));
                c["lineage"] = json!(l);
            }
            if let Some(g) = &s.draft.graph {
                let mut g = g.clone();
                g.papers.retain(|n| !hidden.contains(&n.id));
                for n in &mut g.papers {
                    if hidden.contains(&n.parent) {
                        n.parent.clear();
                    }
                }
                c["graph"] = json!(g);
            }
            if !has_hidden {
                c["conclusion"] = json!(s.draft.conclusion);
                c["open_points"] = json!(s.draft.open_points);
            }
        }
    }
    Ok(AgentReply {
        result: out,
        passed,
    })
}

async fn list_sheaves(pool: &SqlitePool, user: &CurrentUser) -> AppResult<AgentReply> {
    let all = open_sheaves(pool, user).await?;
    let hidden = hidden(pool, user.id).await?;
    let names: Vec<String> = all.iter().map(|s| s.name.clone()).collect();
    let sheaves: Vec<Value> = all
        .iter()
        .map(|s| {
            let n = s.papers.iter().filter(|p| !hidden.contains(&p.key)).count();
            json!({ "id": s.id, "name": s.name, "papers": n, "draft": s.draft })
        })
        .collect();
    let mut out = json!({ "sheaves": sheaves });
    if all.is_empty() {
        out["message"] = json!(
            "No Sheaf is open to agents. Ask the user to create a Sheaf in Yomu and turn on「外の AI にも任せる」."
        );
    }
    Ok(AgentReply {
        result: out,
        passed: format!("Sheaf {}", passed_titles(&names)),
    })
}

/// 列がまだ無いときに見せる、ひな形の名前。
fn column_examples() -> Value {
    COLUMN_SETS
        .iter()
        .map(|(name, cols)| {
            let names: Vec<&str> = cols.iter().map(|c| c.0).collect();
            json!({ "for": name, "columns": names })
        })
        .collect()
}

fn cells(cells: &[SheafCell], scope: AgentScope) -> Value {
    cells
        .iter()
        .map(|c| {
            let mut v = json!({
                "paper_id": c.paper, "column": c.column, "value": c.value,
                "confirmed_by_user": c.confirmed,
                "written_by_user": !c.by_ai,
            });
            if scope >= AgentScope::Excerpts {
                v["quote"] = json!(c.quote);
                v["check"] = json!(c.check);
            }
            v
        })
        .collect()
}

/// 系統図の中身。社外秘の論文と、それにつながる線は除く。1 文の説明は、要点まで渡してよいときだけ付ける。
async fn lineage(
    pool: &SqlitePool,
    user: &CurrentUser,
    id: i64,
    hidden: &HashSet<String>,
    scope: AgentScope,
) -> AppResult<Value> {
    let d = crate::lineage::get_chart(pool, user, id).await?;
    let owner: i64 = sqlx::query_scalar("SELECT owner_id FROM lineage_charts WHERE id = ?")
        .bind(id)
        .fetch_one(pool)
        .await?;
    // 持ち主が社外秘にしているものも除く
    let theirs = crate::agent::hidden(pool, owner).await?;
    let closed = |k: &str| hidden.contains(k) || theirs.contains(k);
    let name = |p: &paper_reader_shared::lineage::LineagePaper| {
        key_of(&p.arxiv).unwrap_or_else(|| p.id.clone())
    };
    let papers: Vec<_> = d
        .chart
        .papers
        .iter()
        .filter(|p| !closed(&name(p)) && !closed(&p.id))
        .take(MAX_NODES)
        .collect();
    let of = |id: &str| papers.iter().find(|p| p.id == id).map(|p| name(p));
    let summaries = scope >= AgentScope::Summaries;
    let nodes: Vec<Value> = papers
        .iter()
        .map(|p| {
            let mark = d.chart.marks.iter().find(|m| m.id == p.mark).map(|m| &m.name);
            let mut v = json!({ "id": name(p), "title": p.title, "short": p.short, "lane": p.lane, "year": p.year, "mark": mark });
            if summaries {
                v["summary"] = json!(p.summary);
            }
            v
        })
        .collect();
    let links: Vec<Value> = d
        .chart
        .links
        .iter()
        .filter_map(|l| {
            let mut v = json!({ "from": of(&l.from)?, "to": of(&l.to)?, "type": l.kind });
            if summaries {
                v["note"] = json!(l.note);
            }
            Some(v)
        })
        .collect();
    let lanes: Vec<Value> = d
        .chart
        .lanes
        .iter()
        .map(|l| json!({ "id": l.id, "name": l.name }))
        .collect();
    Ok(
        json!({ "kind": "lineage", "title": d.info.title, "lanes": lanes, "papers": nodes, "links": links }),
    )
}

/// 紐づけたツリーの論文と、系統図。
async fn graphs(
    pool: &SqlitePool,
    user: &CurrentUser,
    info: &SheafInfo,
    hidden: &HashSet<String>,
    scope: AgentScope,
) -> AppResult<Vec<Value>> {
    let mut out = Vec::new();
    for e in &info.items {
        if e.kind == SheafKind::Lineage {
            out.push(lineage(pool, user, e.id, hidden, scope).await?);
            continue;
        }
        let view = crate::trees::resolve(pool, user, Some(e.id)).await?;
        let nodes = crate::library::tree_nodes(pool, view.owner_id, view.tree_id).await?;
        // 持ち主が社外秘にしているものも、自分が社外秘にしているものも除く
        let nodes = crate::library::hide_confidential(pool, view.owner_id, nodes).await?;
        let nodes: Vec<Value> = nodes
            .iter()
            .filter(|n| !hidden.contains(&n.paper_id))
            .take(MAX_NODES)
            .map(|n| {
                let parent = n.parent_id.as_ref().filter(|p| !hidden.contains(*p));
                json!({ "id": n.paper_id, "title": n.title, "parent": parent })
            })
            .collect();
        out.push(json!({ "kind": "tree", "title": e.title, "papers": nodes }));
    }
    Ok(out)
}

/// この Sheaf の新着のうち、まだ入れていないもの。
async fn candidates(
    pool: &SqlitePool,
    user_id: i64,
    info: &SheafInfo,
    hidden: &HashSet<String>,
) -> AppResult<Vec<Value>> {
    Ok(crate::watches::list(pool, user_id)
        .await?
        .watches
        .into_iter()
        .filter(|w| w.sheaf_id == info.id)
        .flat_map(|w| w.items)
        .filter(|i| !info.has_paper(&i.item.id) && !hidden.contains(&i.item.id))
        .take(MAX_PAPERS)
        .map(|i| {
            json!({ "id": i.item.id, "title": i.item.title, "published": i.item.published, "found_at": i.found_at })
        })
        .collect())
}

fn skipped(d: &SheafDetail, hidden: &HashSet<String>) -> Vec<Value> {
    use paper_reader_shared::agent::Decision;
    let mut seen = HashSet::new();
    d.history
        .iter()
        .flat_map(|h| &h.items)
        .filter(|i| matches!(i.decision, Decision::SkippedByAi | Decision::SkippedByUser))
        // 見送ったあとで社外秘にしたもの
        .filter(|i| !hidden.contains(&i.key))
        // 新しい順なので、同じ論文はいちばん新しい判断だけを残す
        .filter(|i| seen.insert((i.key.clone(), i.title.clone())))
        .take(MAX_PAPERS)
        .map(|i| {
            let by = if i.decision == Decision::SkippedByUser {
                "user"
            } else {
                "ai"
            };
            json!({ "id": i.key, "title": i.title, "reason": i.reason, "by": by })
        })
        .collect()
}

/// 問い・題名に出てくる語の、決まった訳。
async fn glossary(
    pool: &SqlitePool,
    user_id: i64,
    question: &str,
    titles: &[String],
) -> AppResult<Value> {
    let all = format!("{question}\n{}", titles.join("\n")).to_lowercase();
    Ok(crate::glossary::all_for(pool, user_id)
        .await?
        .into_iter()
        .filter(|(s, t)| all.contains(&s.to_lowercase()) || all.contains(&t.to_lowercase()))
        .take(MAX_GLOSSARY)
        .map(|(s, t)| json!({ "source": s, "target": t }))
        .collect())
}

// ───────────── 論文を探す・確かめる ─────────────

pub async fn find_papers(
    pool: &SqlitePool,
    user: &CurrentUser,
    args: &Value,
) -> AppResult<AgentReply> {
    let papers = args.get("papers").and_then(Value::as_array);
    let inside: Option<HashSet<String>> = match sheaf_id(args) {
        0 => None,
        id => {
            let s = open_sheaf(pool, user, id).await?;
            Some(s.papers.into_iter().map(|p| p.key).collect())
        }
    };
    let mut reply = match papers {
        Some(p) if !p.is_empty() => check_papers(pool, user.id, p).await?,
        _ => search(pool, user.id, &text(args, "query")).await?,
    };
    let secret = hidden(pool, user.id).await?;
    if let (Some(inside), Some(list)) = (inside, reply.result.as_array_mut()) {
        for v in list {
            let key = v["id"].as_str().and_then(key_of).unwrap_or_default();
            // 社外秘のものは、入っているとも言わない
            v["in_sheaf"] = json!(!secret.contains(&key) && inside.contains(&key));
        }
    }
    Ok(reply)
}

async fn search(pool: &SqlitePool, user_id: i64, query: &str) -> AppResult<AgentReply> {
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
            .map(|(i, tags)| {
                json!({ "id": i.paper_id, "title": i.title, "authors": i.authors, "tags": tags, "status": "owned" })
            })
            .collect(),
    })
}

async fn check_papers(pool: &SqlitePool, user_id: i64, papers: &[Value]) -> AppResult<AgentReply> {
    if papers.len() > MAX_CHECK_PAPERS {
        return Err(AppError::BadRequest(format!(
            "papers は {MAX_CHECK_PAPERS} 件までです"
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

// ───────────── 論文を読む ─────────────

/// 1 つの論文の要点と、`query` に近い段落。ID が無ければ、画面が知らせた「いま読んでいる論文」（`reading`）。
pub async fn read_paper(
    pool: &SqlitePool,
    user_id: i64,
    args: &Value,
    scope: AgentScope,
    vector: Option<&[f32]>,
) -> AppResult<AgentReply> {
    let asked = text(args, "id");
    let reading = args.get("reading").cloned().unwrap_or(Value::Null);
    let current = asked.is_empty();
    let key = if current {
        crate::my_library::valid_tag_key(&text(&reading, "key")).ok()
    } else {
        Some(
            key_of(&asked)
                .ok_or_else(|| AppError::BadRequest("id が論文の ID ではありません".into()))?,
        )
    };
    let nothing = || AgentReply {
        result: json!({ "found": false, "message": "No paper is available." }),
        passed: "渡せる論文はありません".into(),
    };
    let Some(key) = key else {
        return Ok(nothing());
    };
    if !paper_reader_shared::agent::may_hand_over(secrecy::effective(pool, user_id, &key).await?)
        || !passages::readable(pool, user_id, &key).await?
    {
        return Ok(nothing());
    }
    let title = if current {
        crate::read_later::clean_text(&text(&reading, "title"), 500)
    } else {
        crate::my_library::list_items(pool, user_id)
            .await?
            .into_iter()
            .find(|i| i.paper_id == key)
            .map(|i| i.title)
            .unwrap_or_default()
    };
    if !current
        && title.is_empty()
        && passages::of_doc(pool, user_id, &key).await?.is_empty()
        && crate::paper_card::saved(pool, user_id, &key)
            .await?
            .is_empty()
    {
        return Ok(nothing());
    }
    let mut out = json!({ "found": true, "id": key, "title": title, "reading_now": current });
    let mut passed = format!("「{}」", if title.is_empty() { &key } else { &title });
    let selection: String = text(&reading, "selection")
        .chars()
        .take(MAX_SELECTION_CHARS)
        .collect();
    if scope >= AgentScope::Summaries {
        let card = card(pool, user_id, &key, scope).await?;
        passed.push_str(&format!("の要点 {} 項目", card.len()));
        out["card"] = json!(card);
    } else {
        out["card_withheld"] = json!("The user has allowed titles only.");
    }
    if scope >= AgentScope::Excerpts {
        if current && !selection.is_empty() {
            passed.push_str(&format!(
                "・選んでいる文（{} 文字）",
                selection.chars().count()
            ));
            out["selection"] = json!(selection);
        }
        if let Some(v) = vector {
            let found = passages::search(pool, user_id, v, &key, "", EXCERPTS, EXCERPTS).await?;
            passed.push_str(&format!("・本文 {} 段落", found.len()));
            out["passages"] = found
                .iter()
                .map(|f| json!({ "where": loc_label(&key, f.loc), "text": f.text }))
                .collect();
        }
    } else if !selection.is_empty() || !text(args, "query").is_empty() {
        out["text_withheld"] = json!("The user has not allowed handing over text excerpts.");
    }
    Ok(AgentReply {
        result: out,
        passed,
    })
}

async fn card(
    pool: &SqlitePool,
    user_id: i64,
    key: &str,
    scope: AgentScope,
) -> AppResult<Vec<Value>> {
    Ok(crate::paper_card::saved(pool, user_id, key)
        .await?
        .iter()
        .map(|e| {
            let points: Vec<Value> = e
                .points
                .iter()
                .map(|p| {
                    let sources: Vec<Value> = p
                        .sources
                        .iter()
                        .map(|s| source(key, s.loc, &s.quote, scope))
                        .collect();
                    json!({ "text": p.text, "sources": sources, "numbers_to_verify": p.unsupported })
                })
                .collect();
            json!({ "field": e.field.as_str(), "points": points })
        })
        .collect())
}

/// 根拠の場所。本文の抜粋は、許されているときだけ付ける。
fn source(key: &str, loc: u32, quote: &str, scope: AgentScope) -> Value {
    let mut v = json!({ "where": loc_label(key, loc) });
    if scope >= AgentScope::Excerpts {
        v["quote"] = json!(quote);
    }
    v
}

// ───────────── 質問（この Mac の LLM で答えを作ってから渡す） ─────────────

pub async fn ask(
    state: &AppState,
    user: &CurrentUser,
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
    let inside: Option<HashSet<String>> = match sheaf_id(args) {
        0 => None,
        id => {
            let s = open_sheaf(&state.db, user, id).await?;
            Some(s.papers.into_iter().map(|p| p.key).collect())
        }
    };
    let hidden = hidden(&state.db, user.id).await?;
    let vector = passages::embed_query(state, &question)
        .await
        .map_err(AppError::ServiceUnavailable)?;
    // 社外秘のものと、ほかの Sheaf の論文を除いても足りるように、多めに探す
    let wide = if inside.is_some() {
        WIDE
    } else {
        EXCERPTS + hidden.len().min(200) * PER_DOC
    };
    let mut found = passages::search(&state.db, user.id, &vector, "", "", wide, PER_DOC).await?;
    found.retain(|f| {
        f.score >= crate::ask::MIN_SCORE
            && !hidden.contains(&f.key)
            && inside.as_ref().is_none_or(|s| s.contains(&f.key))
    });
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

#[cfg(test)]
#[path = "agent_tools_tests.rs"]
mod tests;
