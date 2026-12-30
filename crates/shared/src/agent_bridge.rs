//! ブラウザーの AI エージェント（WebMCP）との受け渡し: ツールの説明、送られてきたものの読み取り、利用者の返事、呼び出しの記録。
//! ブラウザーに登録するのは web の `webmcp.rs`。

use serde_json::{Value, json};

use crate::agent::{AgentScope, SkippedPaper, UPDATE_SHEAF_TOOL, agent_tool};
use crate::ai_import::ImportPaper;
use crate::lineage_gen::{GeneratedLane, GeneratedLink};
use crate::sheaf::AgentDraftPut;
use crate::sheaf_body::{
    DraftPaper, LineageNode, SheafCell, SheafColumn, SheafDraft, SheafLineage,
};
use crate::sheaf_graph::{GraphNode, SheafGraph};

pub const ADD_PAPERS: &str = "yomu_add_papers";
/// 1 回に渡せる論文の数
const MAX_PAPERS: usize = 100;
/// 残しておく呼び出しの記録の数
pub const MAX_CALLS: usize = 50;

// ───────────── ツール ─────────────

/// ブラウザーに登録するツール 1 つ。
#[derive(Debug, Clone)]
pub struct Tool {
    pub name: &'static str,
    pub description: &'static str,
    pub read_only: bool,
    pub input_schema: Value,
}

fn text(description: &str) -> Value {
    json!({ "type": "string", "description": description })
}

fn texts(description: &str) -> Value {
    json!({ "type": "array", "items": { "type": "string" }, "description": description })
}

fn many(description: &str, required: &[&str], properties: Value) -> Value {
    json!({ "type": "array", "description": description,
        "items": { "type": "object", "properties": properties, "required": required } })
}

fn schema(required: &[&str], mut properties: Value) -> Value {
    properties["ai"] = text("Your name (e.g. Claude). Shown to the user.");
    json!({ "type": "object", "properties": properties, "required": required })
}

/// 見せるツール（`agent::AGENT_TOOLS` と同じ並び）。
pub fn tools() -> Vec<Tool> {
    let sheaf = || json!({ "type": "integer", "description": "Sheaf id from yomu_read_sheaf." });
    let id = || text("arXiv id or URL");
    vec![
        Tool {
            name: "yomu_read_sheaf",
            read_only: true,
            description: "A Sheaf is one research theme: question, conclusion, open points, comparison table, papers, graphs. Returns also last_applied_at, new_candidates, skipped_before, fixed Japanese terms (glossary), and draft.revision_request (what the user wants changed). Call this first.",
            input_schema: schema(
                &[],
                json!({ "sheaf_id": { "type": "integer", "description": "Omit to list the Sheaves open to you." } }),
            ),
        },
        Tool {
            name: "yomu_find_papers",
            read_only: true,
            description: "Search the user's library, or check candidates before recommending them: status is 'owned', 'skipped_before' (with reason and skipped_by) or 'new'.",
            input_schema: schema(
                &[],
                json!({
                    "query": text("Words in title, author, tag or id of the user's papers. Empty returns the newest."),
                    "papers": many("Instead of query: up to 100 candidates to check.", &[], json!({ "id": id(), "title": text("Title") })),
                    "sheaf_id": sheaf(),
                }),
            ),
        },
        Tool {
            name: "yomu_read_paper",
            read_only: true,
            description: "Key points of one paper, and passages of its text near the query, if the user allows. Works for the user's PDFs too.",
            input_schema: schema(
                &[],
                json!({
                    "id": text("Paper id. Omit for the paper the user is reading now, with the selected text."),
                    "query": text("What to look for in the full text. Returns the closest passages."),
                }),
            ),
        },
        Tool {
            name: "yomu_ask",
            read_only: true,
            description: "Ask a question over the user's own papers and reports. A local model answers with sources. Takes about 10-30 seconds.",
            input_schema: schema(
                &["question"],
                json!({ "question": text("One question, in Japanese or English."), "sheaf_id": sheaf() }),
            ),
        },
        Tool {
            name: ADD_PAPERS,
            read_only: false,
            description: "Put researched papers into the Sheaf's draft. Nothing is applied until the user approves the draft.",
            input_schema: schema(
                &["ai", "sheaf_id"],
                json!({
                    "sheaf_id": sheaf(),
                    "papers": many("Papers to use.", &["id", "title"], json!({
                        "id": id(),
                        "title": text("Title as published"),
                        "authors": texts("Authors"),
                        "tags": texts("Up to 10 short labels."),
                        "note": text("Japanese Markdown: key points."),
                        "reason": text("One Japanese sentence: why it matters for the question."),
                    })),
                    "skipped": many(
                        "Papers you decided against. Also removes a paper from the draft.",
                        &[],
                        json!({ "id": id(), "title": text("Title"), "reason": text("Why not (Japanese)") }),
                    ),
                }),
            ),
        },
        Tool {
            name: UPDATE_SHEAF_TOOL,
            read_only: false,
            description: "Write the draft of a Sheaf. Send only what changes. With finish: true it returns the user's decision: 'applied', 'revise' (fix as in feedback, then finish again), 'later', 'discarded', or why no answer came.",
            input_schema: schema(
                &["ai", "sheaf_id"],
                json!({
                    "sheaf_id": sheaf(),
                    "summary": text("One or two Japanese sentences: what you did."),
                    "question": text("Only if the user asked to change it."),
                    "conclusion": text("Japanese Markdown: the answer so far, with paper ids as evidence."),
                    "open_points": texts("What is still unknown. Replaces the list."),
                    "columns": many("Table columns to add.", &["name"], json!({
                        "name": text("Up to 30 characters"), "hint": text("What to write, with unit") })),
                    "cells": many(
                        "Table cells. Papers must be in the Sheaf or its draft.",
                        &["paper_id", "column", "value"],
                        json!({
                            "paper_id": id(),
                            "column": text("Column name"),
                            "value": text("Value with unit. Empty withdraws the cell."),
                            "quote": text("Verbatim sentence from the paper that shows the value. Yomu checks it against the text."),
                        }),
                    ),
                    "lineage": {
                        "type": "object", "description": "Optional lineage chart (系統図): method families over time. Becomes a new chart.",
                        "properties": {
                            "title": text("Title"),
                            "lanes": many("Method families (rows).", &["id", "name"], json!({
                                "id": text("a-z0-9_"), "name": text("Japanese name") })),
                            "papers": many("Papers on the chart.", &["id"], json!({
                                "id": id(),
                                "short": text("Short name, e.g. ViNT"),
                                "lane": text("Lane id"),
                                "mark": text("Optional short Japanese label that fits the theme, e.g. 量産ずみ or 試作. Use the same few words across papers; omit if unverified."),
                                "summary": text("One Japanese sentence"),
                            })),
                            "links": many("Relations.", &["from", "to"], json!({
                                "from": text("Paper id (earlier)"),
                                "to": text("Paper id (later)"),
                                "type": text("direct, inferred or reuse"),
                                "note": text("Why"),
                            })),
                        },
                    },
                    "graph": {
                        "type": "object", "description": "Optional paper graph (論文グラフ): a tree of which paper builds on which. Becomes a new tree; existing trees are not changed. A paper already in another tree is left out.",
                        "properties": {
                            "name": text("Name of the tree, up to 40 characters"),
                            "papers": many("Papers in the tree.", &["id"], json!({
                                "id": id(), "parent": text("Id of the paper it builds on. Omit for a root.") })),
                        },
                    },
                    "finish": { "type": "boolean", "description": "True when all work is ready. The call then waits (minutes) for the user." },
                }),
            ),
        },
    ]
}

// ───────────── 送られてきたもの ─────────────

fn s(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

fn strings(v: &Value) -> Vec<String> {
    list(v).iter().map(s).collect()
}

fn given(v: &Value) -> Option<&Value> {
    (!v.is_null()).then_some(v)
}

/// 呼び出しの Sheaf の番号（文字で来ても読む）。
pub fn sheaf_id(args: &Value) -> i64 {
    s(&args["sheaf_id"]).trim().parse().unwrap_or(0)
}

/// 書くツールの引数を、下書きにする。足りないものは、AI が直せる文で返す。
pub fn draft_put(tool: &str, args: &Value) -> Result<AgentDraftPut, String> {
    let sheaf_id = sheaf_id(args);
    if sheaf_id == 0 {
        return Err("sheaf_id がありません。yomu_read_sheaf で調べてください".into());
    }
    let skipped: Vec<SkippedPaper> = list(&args["skipped"])
        .iter()
        .map(|p| SkippedPaper {
            id: s(&p["id"]),
            title: s(&p["title"]),
            reason: s(&p["reason"]),
            ..Default::default()
        })
        .collect();
    if tool == ADD_PAPERS {
        let papers = list(&args["papers"]);
        if papers.is_empty() && skipped.is_empty() {
            return Err("papers か skipped を入れてください".into());
        }
        if papers.len() > MAX_PAPERS {
            return Err(format!("papers は 1 回に {MAX_PAPERS} 件までです"));
        }
        let papers = papers
            .iter()
            .map(|p| DraftPaper {
                paper: ImportPaper {
                    id: s(&p["id"]),
                    title: s(&p["title"]),
                    authors: strings(&p["authors"]),
                    tags: strings(&p["tags"]),
                    note: s(&p["note"]),
                    ..Default::default()
                },
                reason: s(&p["reason"]),
            })
            .collect();
        return Ok(AgentDraftPut {
            sheaf_id,
            finish: false,
            draft: SheafDraft {
                ai: s(&args["ai"]),
                papers,
                skipped,
                ..Default::default()
            },
        });
    }
    let column = |c: &Value| match c {
        Value::String(name) => SheafColumn {
            name: name.clone(),
            hint: String::new(),
        },
        c => SheafColumn {
            name: s(&c["name"]),
            hint: s(&c["hint"]),
        },
    };
    let lineage = given(&args["lineage"]).map(|l| SheafLineage {
        title: s(&l["title"]),
        lanes: list(&l["lanes"])
            .iter()
            .map(|x| GeneratedLane {
                id: s(&x["id"]),
                name: s(&x["name"]),
            })
            .collect(),
        papers: list(&l["papers"])
            .iter()
            .map(|x| LineageNode {
                id: s(&x["id"]),
                short: s(&x["short"]),
                lane: s(&x["lane"]),
                mark: s(&x["mark"]),
                summary: s(&x["summary"]),
            })
            .collect(),
        links: list(&l["links"])
            .iter()
            .map(|x| GeneratedLink {
                from: s(&x["from"]),
                to: s(&x["to"]),
                kind: s(&x["type"]),
                note: s(&x["note"]),
            })
            .collect(),
    });
    Ok(AgentDraftPut {
        sheaf_id,
        finish: args["finish"] == true,
        draft: SheafDraft {
            ai: s(&args["ai"]),
            summary: s(&args["summary"]),
            question: given(&args["question"]).map(s),
            conclusion: given(&args["conclusion"]).map(s),
            open_points: given(&args["open_points"]).map(strings),
            columns: list(&args["columns"]).iter().map(column).collect(),
            cells: list(&args["cells"])
                .iter()
                .map(|c| SheafCell {
                    paper: s(&c["paper_id"]),
                    column: s(&c["column"]),
                    value: s(&c["value"]),
                    quote: s(&c["quote"]),
                    ..Default::default()
                })
                .collect(),
            lineage,
            graph: given(&args["graph"]).map(|g| SheafGraph {
                name: s(&g["name"]),
                papers: list(&g["papers"])
                    .iter()
                    .map(|x| GraphNode {
                        id: s(&x["id"]),
                        parent: s(&x["parent"]),
                    })
                    .collect(),
            }),
            ..Default::default()
        },
    })
}

// ───────────── 利用者の返事 ─────────────

/// 利用者の返事（または返事が無かった理由）を、AI への返事にする。断られたのでなければ、断られたと言わない。
pub fn decision(why: &str, more: &Value) -> Value {
    let (label, message) = match why {
        "applied" => ("反映しました", "利用者が下書きを反映しました"),
        "revise" => (
            "直しを頼みました",
            "利用者が直しを頼んでいます。feedback のとおりに下書きを直し、もう一度 finish: true で渡してください",
        ),
        "later" => (
            "あとで確かめます",
            "利用者はあとで確かめます。下書きは保存してあります。いまは終わりにしてください",
        ),
        "discarded" => (
            "下書きを捨てました",
            "利用者が下書きを捨てました。もう一度頼まれるまで、書かないでください",
        ),
        _ => {
            let (reason, label, message) = match why {
                "paused" => (
                    "paused",
                    "一時停止しました",
                    "利用者が AI エージェントを一時停止しました",
                ),
                "timeout" => (
                    "timeout",
                    "時間切れです",
                    "15 分のあいだ返事がありませんでした",
                ),
                "replaced" => (
                    "replaced",
                    "新しい案に替わりました",
                    "同じ Sheaf の新しい案の確認に替わりました",
                ),
                _ => (
                    "closed",
                    "確認を閉じました",
                    "利用者がログアウトしたか、画面を開き直しました",
                ),
            };
            return json!({ "decision": "no_answer", "reason": reason, "label": label,
                "message": format!("{message}。下書きは残っています") });
        }
    };
    let mut out = json!({ "decision": why, "label": label, "message": message });
    if why == "applied" {
        out["papers_added"] = json!(more["papers"].as_u64().unwrap_or(0));
        out["left_out"] = json!(more["left_out"].as_u64().unwrap_or(0));
        out["failed"] = json!(list(&more["failed"]));
    }
    if why == "revise" {
        out["feedback"] = json!(s(&more["feedback"]));
    }
    out
}

// ───────────── 呼び出しの記録 ─────────────

/// 呼び出し 1 回（このタブで来たもの。「LLM 連携」に出す）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Call {
    pub id: u64,
    pub label: &'static str,
    pub ai: String,
    /// UNIX 秒
    pub at: i64,
    pub running: bool,
    /// AI に渡したものの短い説明
    pub passed: String,
    pub error: String,
    /// 範囲が足りずに断ったときの、要る範囲
    pub needs: Option<AgentScope>,
}

#[derive(Debug, Clone, Default)]
pub struct CallLog {
    pub rows: Vec<Call>,
    next: u64,
}

impl CallLog {
    pub fn start(&mut self, tool: &str, ai: &str, at: i64) -> u64 {
        self.next += 1;
        self.rows.push(Call {
            id: self.next,
            label: agent_tool(tool).map_or("知らないツール", |t| t.label),
            ai: crate::agent::agent_name(ai),
            at,
            running: true,
            ..Default::default()
        });
        if self.rows.len() > MAX_CALLS {
            self.rows.remove(0);
        }
        self.next
    }

    /// 終わった。失敗は（理由, 断られたか）、`scope` はいま渡してよい範囲。
    pub fn end(&mut self, id: u64, result: Result<String, (String, bool)>, scope: AgentScope) {
        let Some(row) = self.rows.iter_mut().find(|r| r.id == id) else {
            return;
        };
        row.running = false;
        match result {
            Ok(passed) => row.passed = passed,
            Err((error, refused)) => {
                row.error = error;
                row.needs = crate::agent::AGENT_TOOLS
                    .iter()
                    .find(|t| t.label == row.label)
                    .map(|t| t.needs)
                    .filter(|n| refused && *n > scope);
            }
        }
    }

    /// いま動いているものの短い説明。
    pub fn headline(&self) -> Option<String> {
        let row = self.rows.iter().rev().find(|r| r.running)?;
        Some(format!("{}: {}", row.ai, row.label))
    }
}

#[cfg(test)]
#[path = "agent_bridge_tests.rs"]
mod tests;
