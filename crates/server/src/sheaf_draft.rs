//! AI の下書き（`/api/agent/draft`・`/api/sheaves/{id}/draft…`）: 生成 → 直しの依頼 → 生成 … → 反映。
//!
//! - AI が書くのは下書きだけ。利用者が反映するまで、マイライブラリ・Sheaf・系統図は変わらない
//! - 書けるのは、利用者が「外の AI にも任せる」をオンにした自分の Sheaf だけ
//! - 反映は 1 回分ずつ「調査の記録」に前後の中身を付けて残し、[`undo`] で戻せる

use std::collections::{HashMap, HashSet};

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use paper_reader_shared::agent::{ResearchPaper, ResearchStart, SkippedPaper, UndoResult};
use paper_reader_shared::ai_import::{ImportManifest, MAX_IMPORT_PAPERS, check_manifest};
use paper_reader_shared::library::{MAX_LIBRARY_NODES, MAX_TREE_NAME_CHARS};
use paper_reader_shared::lineage_gen::{
    GeneratedLineage, GeneratedLink, GeneratedPaper, MAX_GENERATE_PAPERS, SourcePaper,
    chart_from_generated, paper_key, to_xml,
};
use paper_reader_shared::sheaf::{
    AgentDraftPut, DraftApplied, DraftApply, DraftMark, DraftRestore, DraftRevise,
    MAX_SHEAF_PAPERS, SheafDetail,
};
use paper_reader_shared::sheaf_body::{
    self, DraftState, MAX_REQUEST_CHARS, SheafBody, SheafCell, SheafDraft, SheafLineage,
    clean_body, conflicts, paper_change_id, revert,
};
use paper_reader_shared::sheaf_graph::{self, GraphNode, GraphPlan, SheafGraph};
use sqlx::SqlitePool;

use crate::AppState;
use crate::auth::CurrentUser;
use crate::clock::now_secs;
use crate::error::{AppError, AppResult, json_body};
use crate::read_later::clean_text;
use crate::research;
#[cfg(test)]
use crate::sheaf_content::save_body;
use crate::sheaf_content::{check_cells, detail, load_body, store_body};
#[cfg(test)]
use paper_reader_shared::sheaf::SheafBodyPut;

const MAX_SUMMARY_CHARS: usize = 1_000;
/// 下書きに入れられる、見送った論文の数
const MAX_SKIPPED: usize = paper_reader_shared::agent::MAX_SKIPPED;

/// 下書きと番号（自分のものだけ）。
pub async fn load_draft(
    pool: &SqlitePool,
    user_id: i64,
    id: i64,
) -> AppResult<Option<(DraftState, i64)>> {
    let row: Option<(String, i64)> =
        sqlx::query_as("SELECT json, seq FROM sheaf_drafts WHERE sheaf_id = ? AND user_id = ?")
            .bind(id)
            .bind(user_id)
            .fetch_optional(pool)
            .await?;
    row.map(|(j, seq)| {
        serde_json::from_str(&j)
            .map(|d| (d, seq))
            .map_err(|e| AppError::Internal(e.into()))
    })
    .transpose()
}

/// 一覧に出す、下書きの状態（Sheaf ごと）。
pub async fn marks(pool: &SqlitePool, user_id: i64) -> sqlx::Result<HashMap<i64, DraftMark>> {
    let rows: Vec<(i64, String)> =
        sqlx::query_as("SELECT sheaf_id, json FROM sheaf_drafts WHERE user_id = ?")
            .bind(user_id)
            .fetch_all(pool)
            .await?;
    Ok(rows
        .iter()
        .filter_map(|(id, j)| {
            let s: DraftState = serde_json::from_str(j).ok()?;
            Some((*id, DraftMark::of(&s)))
        })
        .collect())
}

async fn store_draft(pool: &SqlitePool, user_id: i64, id: i64, s: &DraftState) -> AppResult<i64> {
    let json = serde_json::to_string(s).map_err(|e| AppError::Internal(e.into()))?;
    Ok(sqlx::query_scalar(
        "INSERT INTO sheaf_drafts (sheaf_id, user_id, json) VALUES (?, ?, ?)
         ON CONFLICT(sheaf_id) DO UPDATE SET json = excluded.json, seq = seq + 1 RETURNING seq",
    )
    .bind(id)
    .bind(user_id)
    .bind(json)
    .fetch_one(pool)
    .await?)
}

/// 本文が手元に入った論文の引用を、比較表と下書きで照らし直す。
/// 値は変わらないので、版（`rev`・`seq`）は進めない（見ている画面を「変わった」と断らない）。
pub async fn recheck(pool: &SqlitePool, user_id: i64, key: &str) -> AppResult<()> {
    let ids: Vec<i64> =
        sqlx::query_scalar("SELECT sheaf_id FROM sheaf_papers WHERE user_id = ? AND item_key = ?")
            .bind(user_id)
            .bind(key)
            .fetch_all(pool)
            .await?;
    for id in ids {
        let (mut body, rev) = load_body(pool, id).await?;
        if !check_paper(pool, user_id, &mut body.cells, key).await? {
            continue;
        }
        let json = serde_json::to_string(&body).map_err(|e| AppError::Internal(e.into()))?;
        // そのあいだに利用者が直していたら、そちらを残す（保存のときに照らしてある）
        sqlx::query("UPDATE sheaves SET body = ? WHERE id = ? AND user_id = ? AND rev = ?")
            .bind(json)
            .bind(id)
            .bind(user_id)
            .bind(rev)
            .execute(pool)
            .await?;
    }
    // 社外秘の本文は、AI の下書きの照合には使わない
    if crate::agent::hidden(pool, user_id).await?.contains(key) {
        return Ok(());
    }
    let drafts: Vec<(i64, i64, String)> =
        sqlx::query_as("SELECT sheaf_id, seq, json FROM sheaf_drafts WHERE user_id = ?")
            .bind(user_id)
            .fetch_all(pool)
            .await?;
    for (id, seq, json) in drafts.into_iter().filter(|d| d.2.contains(key)) {
        let mut s: DraftState =
            serde_json::from_str(&json).map_err(|e| AppError::Internal(e.into()))?;
        if !check_paper(pool, user_id, &mut s.draft.cells, key).await? {
            continue;
        }
        let json = serde_json::to_string(&s).map_err(|e| AppError::Internal(e.into()))?;
        sqlx::query(
            "UPDATE sheaf_drafts SET json = ? WHERE sheaf_id = ? AND user_id = ? AND seq = ?",
        )
        .bind(json)
        .bind(id)
        .bind(user_id)
        .bind(seq)
        .execute(pool)
        .await?;
    }
    Ok(())
}

/// 起動のとき、合わなかった・本文が無かった引用を、いまの見分け方と手元の本文で照らし直す。
pub async fn recheck_all(pool: &SqlitePool) -> AppResult<()> {
    let pairs: Vec<(i64, String)> = sqlx::query_as(
        "SELECT DISTINCT p.user_id, p.item_key FROM sheaf_papers p JOIN sheaves s ON s.id = p.sheaf_id
         WHERE (s.body LIKE '%numbers_differ%' OR s.body LIKE '%no_text%')
           AND EXISTS (SELECT 1 FROM doc_passages d WHERE d.user_id = p.user_id AND d.item_key = p.item_key)",
    )
    .fetch_all(pool)
    .await?;
    for (user_id, key) in pairs {
        recheck(pool, user_id, &key).await?;
    }
    Ok(())
}

/// 1 つの論文のマスだけを照らす。結果が変わったら true。
async fn check_paper(
    pool: &SqlitePool,
    user_id: i64,
    cells: &mut [SheafCell],
    key: &str,
) -> AppResult<bool> {
    let mut changed = false;
    for c in cells.iter_mut().filter(|c| c.paper == key) {
        let before = c.check;
        check_cells(pool, user_id, std::slice::from_mut(c), &HashSet::new()).await?;
        changed |= c.check != before;
    }
    Ok(changed)
}

async fn owned(pool: &SqlitePool, user: &CurrentUser, id: i64) -> AppResult<()> {
    let mut conn = pool.acquire().await?;
    crate::sheaves::check_owner(&mut conn, user.id, id).await
}

async fn need_draft(
    pool: &SqlitePool,
    user: &CurrentUser,
    id: i64,
) -> AppResult<(DraftState, i64)> {
    owned(pool, user, id).await?;
    load_draft(pool, user.id, id)
        .await?
        .ok_or_else(|| AppError::NotFound("下書きはありません".into()))
}

// ───────────── AI が書く ─────────────

/// 書いた結果。
#[derive(Debug)]
pub struct Written {
    pub name: String,
    pub state: DraftState,
    pub seq: i64,
    /// 入れなかったものと理由（「論文: 理由」）
    pub rejected: Vec<String>,
}

/// 外の AI が、下書きに足す・置き換える（任せた Sheaf だけ。社外秘の論文には書けない）。
/// AI の書いた「確認済み」「照合の結果」は使わない。
pub async fn write(
    pool: &SqlitePool,
    user: &CurrentUser,
    req: AgentDraftPut,
) -> AppResult<Written> {
    let hidden = crate::agent::hidden(pool, user.id).await?;
    write_with(pool, user, req, &hidden, true).await
}

/// この Mac の AI が書く（文書は外に出ないので、社外秘の論文も使い、「外の AI にも任せる」も要らない）。
pub async fn write_inside(
    pool: &SqlitePool,
    user: &CurrentUser,
    req: AgentDraftPut,
) -> AppResult<Written> {
    write_with(pool, user, req, &HashSet::new(), false).await
}

async fn write_with(
    pool: &SqlitePool,
    user: &CurrentUser,
    req: AgentDraftPut,
    hidden: &HashSet<String>,
    need_open: bool,
) -> AppResult<Written> {
    let id = req.sheaf_id;
    let row: Option<(String, bool)> =
        sqlx::query_as("SELECT name, ai <> 0 FROM sheaves WHERE id = ? AND user_id = ?")
            .bind(id)
            .bind(user.id)
            .fetch_optional(pool)
            .await?;
    // 任せていない Sheaf は、あることも知らせない
    let Some((name, _)) = row.filter(|(_, open)| *open || !need_open) else {
        return Err(AppError::NotFound(
            "その Sheaf は、AI に任されていません（利用者が Sheaf の「外の AI にも任せる」をオンにすると使えます）"
                .into(),
        ));
    };
    let (body, _) = load_body(pool, id).await?;
    let mut state = match load_draft(pool, user.id, id).await? {
        Some((s, _)) => s,
        None => DraftState {
            base: body.clone(),
            ..Default::default()
        },
    };
    state.begin_edit(now_secs());
    state.ready = req.finish;
    let mut rejected = Vec::new();
    merge(
        pool,
        user.id,
        id,
        &mut state.draft,
        req.draft,
        hidden,
        &mut rejected,
    )
    .await?;
    check(
        pool,
        user.id,
        hidden,
        id,
        &body,
        &mut state.draft,
        &mut rejected,
    )
    .await?;
    let seq = store_draft(pool, user.id, id, &state).await?;
    Ok(Written {
        name,
        state,
        seq,
        rejected,
    })
}

async fn merge(
    pool: &SqlitePool,
    user_id: i64,
    id: i64,
    draft: &mut SheafDraft,
    new: SheafDraft,
    hidden: &HashSet<String>,
    rejected: &mut Vec<String>,
) -> AppResult<()> {
    draft.ai = paper_reader_shared::agent::agent_name(&new.ai);
    if !new.summary.trim().is_empty() {
        draft.summary = clean_text(&new.summary, MAX_SUMMARY_CHARS);
    }
    draft.question = new.question.or(draft.question.take());
    draft.conclusion = new.conclusion.or(draft.conclusion.take());
    draft.open_points = new.open_points.or(draft.open_points.take());
    draft.lineage = new.lineage.or(draft.lineage.take());
    draft.graph = new.graph.map(clean_graph).or(draft.graph.take());
    let (body, _) = load_body(pool, id).await?;
    for c in new.columns {
        if body.columns.iter().any(|x| x.name == c.name) {
            rejected.push(format!(
                "列「{}」: もうあるので、そのまま使います（説明は変えません）",
                c.name
            ));
        }
        draft.columns.retain(|x| x.name != c.name);
        draft.columns.push(c);
    }
    for p in new.papers {
        let key = p.key();
        let ok = check_manifest(&ImportManifest {
            ai: draft.ai.clone(),
            purpose: "-".into(),
            papers: vec![p.paper.clone()],
            lineage: String::new(),
        });
        let error = match ok {
            Err(e) => Some(e),
            Ok(c) => c
                .papers
                .into_iter()
                .find_map(|r| r.err().map(|(_, why)| why)),
        };
        if let Some(e) = error {
            rejected.push(format!("{}: {e}", p.paper.id.trim()));
            continue;
        }
        draft.papers.retain(|x| x.key() != key);
        draft.skipped.retain(|x| key_of(&x.id) != key);
        if draft.papers.len() >= MAX_IMPORT_PAPERS {
            rejected.push(format!(
                "{key}: 1 回の下書きに入れられるのは {MAX_IMPORT_PAPERS} 件までです"
            ));
            continue;
        }
        draft.papers.push(p);
    }
    // 見送りにした論文は、下書きの論文とマスからも外す
    for s in new.skipped {
        let key = key_of(&s.id);
        draft.papers.retain(|x| x.key() != key);
        draft.cells.retain(|c| c.paper != key);
        draft.skipped.retain(|x| x.id != s.id || s.id.is_empty());
        if draft.skipped.len() < MAX_SKIPPED {
            draft.skipped.push(SkippedPaper {
                by_user: false,
                ai_reason: String::new(),
                ..s
            });
        }
    }
    let mut known: HashSet<String> = crate::sheaves::paper_keys(pool, id)
        .await?
        .into_iter()
        .filter(|k| !hidden.contains(k))
        .collect();
    known.extend(draft.papers.iter().map(sheaf_body::DraftPaper::key));
    let mut cells = Vec::new();
    for mut c in new.cells {
        c.paper = key_of(&c.paper);
        c.column = paper_reader_shared::normalize_whitespace(&c.column);
        if !known.contains(&c.paper) {
            rejected.push(format!(
                "{}: この Sheaf にも下書きにも無い論文です。先に yomu_add_papers で入れてください",
                c.paper
            ));
            continue;
        }
        c.by_ai = true;
        c.confirmed = false;
        draft
            .cells
            .retain(|x| x.paper != c.paper || x.column != c.column);
        // 空の値は、下書きのマスを取り下げる
        if !c.value.trim().is_empty() {
            cells.push(c);
        }
    }
    check_cells(pool, user_id, &mut cells, hidden).await?;
    draft.cells.extend(cells);
    Ok(())
}

/// 反映できる形か（長さ・列の数・系統図）。だめなものを保存しない。
async fn check(
    pool: &SqlitePool,
    user_id: i64,
    hidden: &HashSet<String>,
    id: i64,
    body: &SheafBody,
    draft: &mut SheafDraft,
    rejected: &mut Vec<String>,
) -> AppResult<()> {
    let mut keys = crate::sheaves::paper_keys(pool, id).await?;
    keys.extend(draft.papers.iter().map(sheaf_body::DraftPaper::key));
    let all = sheaf_body::apply(body, draft, &HashSet::new(), &keys);
    let clean = clean_body(&all).map_err(AppError::BadRequest)?;
    // 列の無いマスは反映されないので、書いた AI に知らせる
    for c in &draft.cells {
        if !clean.columns.iter().any(|x| x.name == c.column) {
            rejected.push(format!("{}: 列「{}」がありません", c.paper, c.column));
        }
    }
    draft
        .cells
        .retain(|c| clean.columns.iter().any(|x| x.name == c.column));
    if let Some(l) = &draft.lineage
        && let Err(e) = lineage_xml(pool, id, draft, l).await?
    {
        rejected.push(format!("系統図: {e}"));
        draft.lineage = None;
    }
    if let Some(g) = draft.graph.take() {
        let usable: HashSet<String> = keys
            .iter()
            .filter(|k| !hidden.contains(*k))
            .cloned()
            .collect();
        match graph_plan(pool, user_id, &g, &usable).await? {
            Ok(p) => {
                for k in &p.unknown {
                    rejected.push(format!(
                        "論文グラフの {k}: この Sheaf にも下書きにも無い論文です"
                    ));
                }
                for k in &p.elsewhere {
                    rejected.push(format!(
                        "論文グラフの {k}: もうほかのツリーにあるので、新しいツリーには入れません"
                    ));
                }
                draft.graph = Some(SheafGraph {
                    name: g.name,
                    papers: p.nodes,
                });
            }
            Err(e) => rejected.push(format!("論文グラフ: {e}")),
        }
    }
    Ok(())
}

pub(crate) fn key_of(id: &str) -> String {
    sheaf_body::DraftPaper {
        paper: paper_reader_shared::ai_import::ImportPaper {
            id: id.to_string(),
            ..Default::default()
        },
        reason: String::new(),
    }
    .key()
}

/// 論文の指し方と名前をそろえる。
fn clean_graph(g: SheafGraph) -> SheafGraph {
    let name = paper_reader_shared::normalize_whitespace(&g.name);
    let name: String = name.chars().take(MAX_TREE_NAME_CHARS).collect();
    let key = |id: &str| {
        if id.trim().is_empty() {
            String::new()
        } else {
            key_of(id)
        }
    };
    SheafGraph {
        name: if name.is_empty() {
            "AI の論文グラフ".into()
        } else {
            name
        },
        papers: g
            .papers
            .iter()
            .take(MAX_LIBRARY_NODES)
            .map(|n| GraphNode {
                id: key(&n.id),
                parent: key(&n.parent),
            })
            .filter(|n| !n.id.is_empty())
            .collect(),
    }
}

/// 論文グラフの下書きから、新しいツリーに入れるものを決める。`usable` は使ってよい論文。
async fn graph_plan(
    pool: &SqlitePool,
    user_id: i64,
    g: &SheafGraph,
    usable: &HashSet<String>,
) -> AppResult<Result<GraphPlan, String>> {
    let taken: HashSet<String> = crate::library::list_nodes(pool, user_id)
        .await?
        .into_iter()
        .map(|n| n.paper_id)
        .collect();
    let made = sheaf_graph::plan(g, usable, &taken);
    if made
        .as_ref()
        .is_ok_and(|p| taken.len() + p.nodes.len() > MAX_LIBRARY_NODES)
    {
        return Ok(Err(format!(
            "論文グラフに入れられるのは、ツリー全部で {MAX_LIBRARY_NODES} 件までです"
        )));
    }
    Ok(made)
}

/// 系統図の下書きを XML にする。題名・著者は、Sheaf と下書きの論文から取る。
async fn lineage_xml(
    pool: &SqlitePool,
    id: i64,
    draft: &SheafDraft,
    l: &SheafLineage,
) -> AppResult<Result<String, String>> {
    let mut known = known_papers(pool, id, draft).await?;
    let mut papers = Vec::new();
    let mut nodes = Vec::new();
    for n in &l.papers {
        let key = key_of(&n.id);
        let Some((title, authors)) = known.remove(&key) else {
            continue;
        };
        nodes.push(GeneratedPaper {
            key: paper_key(papers.len()),
            short: n.short.clone(),
            lane: n.lane.clone(),
            mark: n.mark.clone(),
            summary: n.summary.clone(),
        });
        papers.push(SourcePaper {
            id: key,
            title,
            authors,
            ..Default::default()
        });
    }
    if papers.is_empty() {
        return Ok(Err(
            "この Sheaf か下書きにある論文を papers に入れてください".into(),
        ));
    }
    if papers.len() > MAX_GENERATE_PAPERS {
        return Ok(Err(format!("論文は {MAX_GENERATE_PAPERS} 件までです")));
    }
    let symbol = |id: &str| {
        let key = key_of(id);
        papers
            .iter()
            .position(|p| p.id == key)
            .map(paper_key)
            .unwrap_or_default()
    };
    let answer = GeneratedLineage {
        title: l.title.clone(),
        lanes: l.lanes.clone(),
        links: l
            .links
            .iter()
            .map(|x| GeneratedLink {
                from: symbol(&x.from),
                to: symbol(&x.to),
                ..x.clone()
            })
            .collect(),
        papers: nodes,
    };
    // 題名と同じ言葉を渡すと「の系統図」が付くので、題名があるときは渡さない
    let topic = if l.title.trim().is_empty() {
        "Sheaf"
    } else {
        ""
    };
    Ok(chart_from_generated(topic, &papers, answer)
        .map(|mut c| {
            c.description = format!("{} が作りました（年月は arXiv の ID から）", draft.ai);
            to_xml(&c)
        })
        .map_err(|e| e.join(" / ")))
}

// ───────────── 利用者が決める ─────────────

/// 直しを頼む。
pub async fn revise(
    pool: &SqlitePool,
    user: &CurrentUser,
    id: i64,
    request: &str,
) -> AppResult<()> {
    let (mut s, _) = need_draft(pool, user, id).await?;
    let request = request.trim();
    if request.is_empty() {
        return Err(AppError::BadRequest("どう直すかを書いてください".into()));
    }
    if request.chars().count() > MAX_REQUEST_CHARS {
        return Err(AppError::BadRequest(format!(
            "直しの指示は {MAX_REQUEST_CHARS} 文字までです"
        )));
    }
    s.request = request.to_string();
    s.ready = false;
    store_draft(pool, user.id, id, &s).await?;
    Ok(())
}

pub async fn restore(
    pool: &SqlitePool,
    user: &CurrentUser,
    id: i64,
    revision: u32,
) -> AppResult<()> {
    let (mut s, _) = need_draft(pool, user, id).await?;
    if !s.restore(revision, now_secs()) {
        return Err(AppError::NotFound("その案は残っていません".into()));
    }
    store_draft(pool, user.id, id, &s).await?;
    Ok(())
}

pub async fn discard(pool: &SqlitePool, user: &CurrentUser, id: i64) -> AppResult<()> {
    need_draft(pool, user, id).await?;
    sqlx::query("DELETE FROM sheaf_drafts WHERE sheaf_id = ? AND user_id = ?")
        .bind(id)
        .bind(user.id)
        .execute(pool)
        .await?;
    Ok(())
}

/// 下書きを反映する。論文を 1 件ずつ取り込み、中身・紐づけ・履歴は最後にまとめて書く。
pub async fn apply_draft(
    pool: &SqlitePool,
    user: &CurrentUser,
    id: i64,
    req: &DraftApply,
) -> AppResult<DraftApplied> {
    let (state, seq) = need_draft(pool, user, id).await?;
    if req.seq > 0 && req.seq != seq {
        return Err(AppError::Conflict(
            "見ている間に下書きが変わりました。新しい下書きを確かめてください".into(),
        ));
    }
    let draft = &state.draft;
    let (body, rev) = load_body(pool, id).await?;
    if req.rev.is_some_and(|seen| seen != rev) {
        return Err(AppError::Conflict(
            "見ている間に Sheaf の中身が変わりました。読み直して、変わる所を確かめてください"
                .into(),
        ));
    }
    let skip: HashSet<String> = match &req.skip {
        Some(s) => s.iter().cloned().collect(),
        None => conflicts(&body, &state.base, draft).into_iter().collect(),
    };
    let all = sheaf_body::changes(&body, draft);
    let left = all.iter().filter(|c| skip.contains(&c.id)).count();
    if left == all.len() && draft.skipped.is_empty() && draft.columns.is_empty() {
        return Err(AppError::BadRequest(
            "反映するものがありません。1 つ以上選んでください".into(),
        ));
    }
    let had = crate::sheaves::paper_keys(pool, id).await?;
    let (picked, dropped): (Vec<_>, Vec<_>) = draft
        .papers
        .iter()
        .partition(|p| !skip.contains(&paper_change_id(&p.key())));
    // 取り込みの前に、全部入ったときの形で確かめる（途中で断らないように）
    let mut keys = had.clone();
    keys.extend(picked.iter().map(|p| p.key()));
    if keys.len() > MAX_SHEAF_PAPERS {
        return Err(AppError::BadRequest(format!(
            "1 つの Sheaf に紐づけられる論文は {MAX_SHEAF_PAPERS} 件までです"
        )));
    }
    clean_body(&sheaf_body::apply(&body, draft, &skip, &keys)).map_err(AppError::BadRequest)?;
    let xml = match draft.lineage.as_ref().filter(|_| !skip.contains("lineage")) {
        Some(l) => Some(
            lineage_xml(pool, id, draft, l)
                .await?
                .map_err(AppError::BadRequest)?,
        ),
        None => None,
    };
    let graph = draft.graph.as_ref().filter(|_| !skip.contains("graph"));
    if let Some(g) = graph {
        // 論文を取り込む前に、作れることを確かめる
        graph_plan(pool, user.id, g, &keys)
            .await?
            .map_err(AppError::BadRequest)?;
        crate::trees::check_room(pool, user.id).await?;
    }
    let name: String = sqlx::query_scalar("SELECT name FROM sheaves WHERE id = ?")
        .bind(id)
        .fetch_one(pool)
        .await?;

    let mut skipped = draft.skipped.clone();
    skipped.extend(dropped.iter().map(|p| SkippedPaper {
        id: p.key(),
        title: p.paper.title.clone(),
        ai_reason: p.reason.clone(),
        by_user: true,
        ..Default::default()
    }));
    let research_id = research::start(
        pool,
        user.id,
        &ResearchStart {
            ai: draft.ai.clone(),
            purpose: name,
            summary: draft.summary.clone(),
            skipped,
        },
    )
    .await?;
    let mut out = DraftApplied {
        research_id,
        skipped: left,
        ..Default::default()
    };
    let mut keys = had.clone();
    let mut linked = Vec::new();
    for p in &picked {
        let one = ResearchPaper {
            paper: p.paper.clone(),
            reason: p.reason.clone(),
        };
        let r = research::add_paper(pool, user.id, research_id, &one).await?;
        if !r.ok {
            out.failed.push(format!("{}: {}", r.title, r.message));
            continue;
        }
        out.papers += 1;
        if keys.insert(p.key()) {
            linked.push(*p);
        }
    }
    let lineage = match xml {
        Some(x) => Some(crate::lineage::create_chart(pool, user.id, &x).await?.id),
        None => None,
    };
    let tree = match graph {
        // 取り込めなかった論文は入れない
        Some(g) => match graph_plan(pool, user.id, g, &keys).await? {
            Ok(p) => Some(make_tree(pool, user.id, id, draft, &g.name, p.nodes).await?),
            Err(e) => {
                out.failed.push(format!("論文グラフ: {e}"));
                None
            }
        },
        None => None,
    };
    let after =
        clean_body(&sheaf_body::apply(&body, draft, &skip, &keys)).map_err(AppError::BadRequest)?;
    let json = |v: &SheafBody| serde_json::to_string(v).map_err(|e| AppError::Internal(e.into()));
    let linked_keys: Vec<String> = linked.iter().map(|p| p.key()).collect();
    let mut tx = pool.begin().await?;
    store_body(&mut tx, id, rev, &after).await?;
    for p in &linked {
        let authors = serde_json::to_string(&p.paper.authors).unwrap_or_else(|_| "[]".into());
        sqlx::query(
            "INSERT OR IGNORE INTO sheaf_papers (sheaf_id, user_id, item_key, title, authors, added_at)
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(id)
        .bind(user.id)
        .bind(p.key())
        .bind(clean_text(&p.paper.title, 500))
        .bind(authors)
        .bind(now_secs())
        .execute(&mut *tx)
        .await?;
    }
    if let Some(l) = lineage {
        sqlx::query("INSERT OR IGNORE INTO sheaf_items (sheaf_id, user_id, kind, ref_id) VALUES (?, ?, 'lineage', ?)")
            .bind(id)
            .bind(user.id)
            .bind(l)
            .execute(&mut *tx)
            .await?;
    }
    if let Some((t, _)) = &tree {
        sqlx::query("INSERT OR IGNORE INTO sheaf_items (sheaf_id, user_id, kind, ref_id) VALUES (?, ?, 'tree', ?)")
            .bind(id)
            .bind(user.id)
            .bind(t)
            .execute(&mut *tx)
            .await?;
    }
    let (tree_id, tree_json) = tree.unwrap_or_default();
    sqlx::query(
        "UPDATE researches SET sheaf_id = ?, lineage_id = ?, tree_id = ?, tree_json = ?, before_json = ?, after_json = ?, linked = ? WHERE id = ?",
    )
    .bind(id)
    .bind(lineage.unwrap_or(0))
    .bind(tree_id)
    .bind(tree_json)
    .bind(json(&body)?)
    .bind(json(&after)?)
    .bind(serde_json::to_string(&linked_keys).map_err(|e| AppError::Internal(e.into()))?)
    .bind(research_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM sheaf_drafts WHERE sheaf_id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(out)
}

/// 新しいツリーを作る。番号と、作ったときの形（戻すときに、手が入っていないかを確かめる）を返す。
async fn make_tree(
    pool: &SqlitePool,
    user_id: i64,
    sheaf: i64,
    draft: &SheafDraft,
    name: &str,
    nodes: Vec<GraphNode>,
) -> AppResult<(i64, String)> {
    let known = known_papers(pool, sheaf, draft).await?;
    let papers: Vec<crate::trees::NewNode> = nodes
        .iter()
        .map(|n| {
            let (title, authors) = known.get(&n.id).cloned().unwrap_or_default();
            crate::trees::NewNode {
                title: if title.is_empty() {
                    n.id.clone()
                } else {
                    title
                },
                authors,
                node: n.clone(),
            }
        })
        .collect();
    let (id, name) = crate::trees::create_with(pool, user_id, name, &papers).await?;
    let made = SheafGraph {
        name,
        papers: nodes,
    };
    let json = serde_json::to_string(&made).map_err(|e| AppError::Internal(e.into()))?;
    Ok((id, json))
}

/// Sheaf と下書きの論文の、題名と著者。
async fn known_papers(
    pool: &SqlitePool,
    id: i64,
    draft: &SheafDraft,
) -> AppResult<HashMap<String, (String, Vec<String>)>> {
    let rows: Vec<(String, String, String)> =
        sqlx::query_as("SELECT item_key, title, authors FROM sheaf_papers WHERE sheaf_id = ?")
            .bind(id)
            .fetch_all(pool)
            .await?;
    let mut known: HashMap<String, (String, Vec<String>)> = rows
        .into_iter()
        .map(|(k, t, a)| (k, (t, serde_json::from_str(&a).unwrap_or_default())))
        .collect();
    for p in &draft.papers {
        known.insert(p.key(), (p.paper.title.clone(), p.paper.authors.clone()));
    }
    Ok(known)
}

/// 反映を 1 回分戻す。そのあと手を入れた所は残す。
pub async fn undo(
    pool: &SqlitePool,
    user: &CurrentUser,
    research_id: i64,
) -> AppResult<UndoResult> {
    let row: Option<(i64, String, String, String)> = sqlx::query_as(
        "SELECT sheaf_id, before_json, after_json, linked FROM researches WHERE id = ? AND user_id = ?",
    )
    .bind(research_id)
    .bind(user.id)
    .fetch_optional(pool)
    .await?;
    let (id, before, after, linked) =
        row.ok_or_else(|| AppError::NotFound("その履歴はありません".into()))?;
    owned(pool, user, id).await?;
    let read = |j: &str| -> AppResult<SheafBody> {
        serde_json::from_str(j).map_err(|e| AppError::Internal(e.into()))
    };
    let (before, after) = (read(&before)?, read(&after)?);
    let linked: Vec<String> = serde_json::from_str(&linked).unwrap_or_default();
    let (now, rev) = load_body(pool, id).await?;
    let (body, kept) = revert(&before, &after, &now);
    // マスが残る論文は、Sheaf にもマイライブラリにも残す
    let in_use: HashSet<String> = body.cells.iter().map(|c| c.paper.clone()).collect();
    let (mut out, touched) = research::undo_keeping(pool, user.id, research_id, &in_use).await?;
    out.kept += kept as u32;
    let mut tx = pool.begin().await?;
    store_body(&mut tx, id, rev, &body).await?;
    for key in linked
        .iter()
        .filter(|k| !in_use.contains(*k) && !touched.contains(k))
    {
        sqlx::query("DELETE FROM sheaf_papers WHERE sheaf_id = ? AND item_key = ?")
            .bind(id)
            .bind(key)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(out)
}

// ───────────── ハンドラ ─────────────

/// `POST /api/sheaves/{id}/draft/apply` — 反映する。
pub async fn post_apply(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    body: Result<Json<DraftApply>, JsonRejection>,
) -> AppResult<Json<DraftApplied>> {
    let r = apply_draft(&state.db, &user, id, &json_body(body)?).await?;
    crate::audit::note(format!(
        "Sheaf {id} に AI の下書きを反映（論文 {} 件）",
        r.papers
    ));
    Ok(Json(r))
}

/// `POST /api/sheaves/{id}/draft/revise` — 直しを頼む。
pub async fn post_revise(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    body: Result<Json<DraftRevise>, JsonRejection>,
) -> AppResult<Json<SheafDetail>> {
    revise(&state.db, &user, id, &json_body(body)?.request).await?;
    Ok(Json(detail(&state.db, &user, id).await?))
}

/// `POST /api/sheaves/{id}/draft/restore` — 前の案に戻す。
pub async fn post_restore(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    body: Result<Json<DraftRestore>, JsonRejection>,
) -> AppResult<Json<SheafDetail>> {
    restore(&state.db, &user, id, json_body(body)?.revision).await?;
    Ok(Json(detail(&state.db, &user, id).await?))
}

/// `DELETE /api/sheaves/{id}/draft` — 下書きを捨てる。
pub async fn delete_draft(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> AppResult<StatusCode> {
    discard(&state.db, &user, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
#[path = "sheaf_draft_tests.rs"]
mod tests;
