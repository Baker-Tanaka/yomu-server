//! 系統図（論文グラフの「🌳 系統図」）: `/api/lineage`。XML で書いた系譜を読んで確かめ、利用者ごとに保存する。
//!
//! - XML は roxmltree で読む（DTD は読まない。外部の実体・実体の膨張は起きない）。大きさと要素の数に上限を付ける
//! - 中身の確かめは `paper_reader_shared::lineage::validate`（誤りは日本語で、行番号つき）
//! - 持ち主のもの。メンバーに共有できる（読むだけ。範囲はグループ、空なら全員）。グループを消しても全員には広がらない

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use paper_reader_shared::lineage::{
    Lane, LineageChart, LineageCreated, LineageDetail, LineageInfo, LineageLink, LineageList,
    LineagePaper, LineagePut, LinkKind, LinkNames, MAX_LINEAGE_CHARTS, MAX_LINEAGE_XML_BYTES, Mark,
    MarkShape, validate,
};
use paper_reader_shared::lineage_gen::{
    GeneratedLineage, LineageGenerate, MAX_GENERATE_PAPERS, SourcePaper, chart_from_generated,
    generation_prompt, response_format, to_xml,
};
use sqlx::SqlitePool;

use crate::AppState;
use crate::auth::CurrentUser;
use crate::clock::now_secs;
use crate::error::json_body;
use crate::error::{AppError, AppResult};

/// XML の要素・属性などの数の上限（大きすぎる文書で手間取らないように）
const MAX_XML_NODES: u32 = 100_000;

/// 子要素の文字（中の文字をつなげる）。
fn child_text(node: roxmltree::Node, name: &str) -> String {
    node.children()
        .find(|c| c.has_tag_name(name))
        .map(|c| {
            c.descendants()
                .filter(|d| d.is_text())
                .filter_map(|d| d.text())
                .collect::<String>()
        })
        .unwrap_or_default()
}

/// 属性か子要素の文字（属性を優先）。
fn attr_or_child(node: roxmltree::Node, name: &str) -> String {
    node.attribute(name)
        .map(str::to_string)
        .unwrap_or_else(|| child_text(node, name))
}

/// 著者: `<authors>A; B</authors>`（; か , で区切る）か、`<author>` を並べる。
fn authors_of(node: roxmltree::Node) -> Vec<String> {
    let many: Vec<String> = node
        .children()
        .filter(|c| c.has_tag_name("author"))
        .filter_map(|c| c.text().map(|t| t.trim().to_string()))
        .collect();
    if !many.is_empty() {
        return many;
    }
    let joined = attr_or_child(node, "authors");
    let sep = if joined.contains(';') { ';' } else { ',' };
    joined
        .split(sep)
        .map(|a| a.trim().to_string())
        .filter(|a| !a.is_empty())
        .collect()
}

/// 系統図の XML を読んで確かめる。誤りは日本語で（行番号つき）返す。
pub fn parse_xml(xml: &str) -> Result<LineageChart, Vec<String>> {
    if xml.len() > MAX_LINEAGE_XML_BYTES {
        return Err(vec![format!(
            "XML が大きすぎます（{} KB まで）",
            MAX_LINEAGE_XML_BYTES / 1024
        )]);
    }
    let options = roxmltree::ParsingOptions {
        allow_dtd: false,
        nodes_limit: MAX_XML_NODES,
        ..Default::default()
    };
    let doc = roxmltree::Document::parse_with_options(xml, options)
        .map_err(|e| vec![format!("XML として読めません: {e}")])?;
    let root = doc.root_element();
    if !root.has_tag_name("lineage") {
        return Err(vec!["いちばん外側の要素は <lineage> にしてください".into()]);
    }
    let line = |n: roxmltree::Node| doc.text_pos_at(n.range().start).row;
    let mut errors = Vec::new();
    let section = |name: &str| root.children().find(|c| c.has_tag_name(name));
    let elements = |name: &str, item: &'static str| {
        section(name)
            .map(|s| {
                s.children()
                    .filter(move |c| c.has_tag_name(item))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    };
    let lanes = elements("lanes", "lane")
        .into_iter()
        .map(|n| Lane {
            id: n.attribute("id").unwrap_or_default().to_string(),
            name: attr_or_child(n, "name"),
            color: n.attribute("color").unwrap_or_default().to_string(),
        })
        .collect();
    let mut marks = Vec::new();
    for n in elements("marks", "mark") {
        let shape = MarkShape::parse(n.attribute("shape").unwrap_or_default()).unwrap_or_else(|| {
            errors.push(format!(
                "{} 行目: mark の shape は circle・square・triangle・diamond のどれかにしてください",
                line(n)
            ));
            MarkShape::default()
        });
        marks.push(Mark {
            id: n.attribute("id").unwrap_or_default().to_string(),
            name: attr_or_child(n, "name"),
            color: n.attribute("color").unwrap_or_default().to_string(),
            shape,
        });
    }
    let link_names = section("links").map_or_else(LinkNames::default, |n| {
        let word = |key: &str| n.attribute(key).unwrap_or_default().to_string();
        LinkNames {
            direct: word("direct"),
            inferred: word("inferred"),
            reuse: word("reuse"),
        }
    });
    let mut papers = Vec::new();
    for n in elements("papers", "paper") {
        let number = |key: &str| -> Option<String> {
            let v = attr_or_child(n, key);
            let v = v.trim();
            (!v.is_empty()).then(|| v.to_string())
        };
        let year = match number("year").map(|v| v.parse::<u16>()) {
            None => None,
            Some(Ok(y)) => Some(y),
            Some(Err(_)) => {
                errors.push(format!("{} 行目: year は数字で書いてください", line(n)));
                None
            }
        };
        let month = match number("month").map(|v| v.parse::<u8>()) {
            None => None,
            Some(Ok(m)) => Some(m),
            Some(Err(_)) => {
                errors.push(format!(
                    "{} 行目: month は 1〜12 の数字で書いてください",
                    line(n)
                ));
                None
            }
        };
        // evidence は前の版の書き方（validate が印へ移す）
        let mark = match attr_or_child(n, "mark") {
            m if m.trim().is_empty() => attr_or_child(n, "evidence"),
            m => m,
        };
        papers.push(LineagePaper {
            id: n.attribute("id").unwrap_or_default().to_string(),
            short: attr_or_child(n, "short"),
            title: attr_or_child(n, "title"),
            lane: attr_or_child(n, "lane"),
            year,
            month,
            mark,
            arxiv: attr_or_child(n, "arxiv"),
            url: attr_or_child(n, "url"),
            authors: authors_of(n),
            summary: attr_or_child(n, "summary"),
        });
    }
    let mut links = Vec::new();
    for n in elements("links", "link") {
        let kind = LinkKind::parse(n.attribute("type").unwrap_or_default()).unwrap_or_else(|| {
            errors.push(format!(
                "{} 行目: link の type は direct・inferred・reuse のどれかにしてください",
                line(n)
            ));
            LinkKind::Direct
        });
        links.push(LineageLink {
            from: n.attribute("from").unwrap_or_default().to_string(),
            to: n.attribute("to").unwrap_or_default().to_string(),
            kind,
            note: attr_or_child(n, "note"),
        });
    }
    let chart = LineageChart {
        title: root.attribute("title").unwrap_or_default().to_string(),
        description: child_text(root, "description"),
        lanes,
        papers,
        links,
        marks,
        link_names,
    };
    match validate(chart) {
        Ok(c) if errors.is_empty() => Ok(c),
        Ok(_) => Err(errors),
        Err(mut e) => {
            errors.append(&mut e);
            errors.truncate(20);
            Err(errors)
        }
    }
}

fn bad_xml(errors: Vec<String>) -> AppError {
    AppError::BadRequest(format!(
        "系統図の XML を直してください:\n{}",
        errors.join("\n")
    ))
}

fn bad_chart(errors: Vec<String>) -> AppError {
    AppError::BadRequest(errors.join("\n"))
}

/// 自分の系統図と、自分に共有された系統図（自分のものが先、新しい順）。
pub async fn list_charts(pool: &SqlitePool, user: &CurrentUser) -> sqlx::Result<Vec<LineageInfo>> {
    let rows: Vec<(i64, i64, String, String, bool, i64, i64)> = sqlx::query_as(
        "SELECT c.id, c.owner_id, c.title, COALESCE(u.name, ''), c.shared <> 0, c.papers, c.updated_at
         FROM lineage_charts c LEFT JOIN users u ON u.id = c.owner_id
         WHERE c.owner_id = ?1 OR (c.shared <> 0 AND (
               NOT EXISTS (SELECT 1 FROM lineage_chart_groups g WHERE g.chart_id = c.id)
               OR EXISTS (SELECT 1 FROM lineage_chart_groups g
                          JOIN group_members m ON m.group_id = g.group_id
                          WHERE g.chart_id = c.id AND m.user_id = ?1)))
         ORDER BY (c.owner_id <> ?1), c.updated_at DESC, c.id DESC",
    )
    .bind(user.id)
    .fetch_all(pool)
    .await?;
    let group_rows: Vec<(i64, i64, String)> = sqlx::query_as(
        "SELECT g.chart_id, g.group_id, n.name FROM lineage_chart_groups g JOIN groups n ON n.id = g.group_id
         ORDER BY n.name COLLATE NOCASE",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, owner_id, title, owner, shared, papers, updated_at)| {
            let mine = owner_id == user.id;
            LineageInfo {
                id,
                title,
                owner: if mine { user.name.clone() } else { owner },
                mine,
                shared,
                groups: group_rows
                    .iter()
                    .filter(|g| g.0 == id)
                    .map(|g| g.1)
                    .collect(),
                group_names: group_rows
                    .iter()
                    .filter(|g| g.0 == id)
                    .map(|g| g.2.clone())
                    .collect(),
                papers: papers.max(0) as u32,
                updated_at,
            }
        })
        .collect())
}

/// XML から系統図を作る（取り込み #97 からも使う）。
pub async fn create_chart(pool: &SqlitePool, uid: i64, xml: &str) -> AppResult<LineageCreated> {
    let chart = parse_xml(xml).map_err(bad_xml)?;
    let mut tx = pool.begin().await?;
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM lineage_charts WHERE owner_id = ?")
        .bind(uid)
        .fetch_one(&mut *tx)
        .await?;
    if n as usize >= MAX_LINEAGE_CHARTS {
        return Err(AppError::BadRequest(format!(
            "系統図は {MAX_LINEAGE_CHARTS} 個までです。使わないものを消してください"
        )));
    }
    let now = now_secs();
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO lineage_charts (owner_id, title, xml, papers, shared, created_at, updated_at)
         VALUES (?, ?, ?, ?, 0, ?, ?) RETURNING id",
    )
    .bind(uid)
    .bind(&chart.title)
    .bind(xml)
    .bind(chart.papers.len() as i64)
    .bind(now)
    .bind(now)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(LineageCreated {
        id,
        title: chart.title,
    })
}

/// 見られる系統図の中身（持ち主か、範囲に入っている人）。
pub async fn get_chart(pool: &SqlitePool, user: &CurrentUser, id: i64) -> AppResult<LineageDetail> {
    let info = list_charts(pool, user)
        .await?
        .into_iter()
        .find(|c| c.id == id)
        .ok_or_else(|| AppError::NotFound("その系統図はありません".into()))?;
    let xml: String = sqlx::query_scalar("SELECT xml FROM lineage_charts WHERE id = ?")
        .bind(id)
        .fetch_one(pool)
        .await?;
    // 保存したときに確かめてあるので、ここで読めないのは版の違いなど（中身は空で返し、XML は渡す）
    let chart = parse_xml(&xml).unwrap_or_default();
    Ok(LineageDetail { info, chart, xml })
}

async fn owner_of(pool: &SqlitePool, id: i64) -> sqlx::Result<Option<i64>> {
    sqlx::query_scalar("SELECT owner_id FROM lineage_charts WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// 中身（XML）・共有・範囲を変える（持ち主だけ）。
pub async fn update_chart(
    pool: &SqlitePool,
    user: &CurrentUser,
    id: i64,
    req: &LineagePut,
) -> AppResult<()> {
    match owner_of(pool, id).await? {
        None => return Err(AppError::NotFound("その系統図はありません".into())),
        Some(o) if o != user.id => {
            return Err(AppError::Forbidden("自分の系統図だけ変えられます".into()));
        }
        Some(_) => {}
    }
    // 画面で直した中身は、確かめてから XML に書き直す（XML が元のデータ）
    let next: Option<(String, LineageChart)> = match (&req.xml, &req.chart) {
        (Some(xml), _) => Some((xml.clone(), parse_xml(xml).map_err(bad_xml)?)),
        (None, Some(chart)) => {
            let xml = to_xml(&validate(chart.clone()).map_err(bad_chart)?);
            let chart = parse_xml(&xml).map_err(bad_chart)?;
            Some((xml, chart))
        }
        (None, None) => None,
    };
    let groups = match &req.groups {
        Some(g) => Some(crate::groups::check_scope(pool, user, g).await?),
        None => None,
    };
    let mut tx = pool.begin().await?;
    if let Some((xml, chart)) = next {
        sqlx::query(
            "UPDATE lineage_charts SET xml = ?, title = ?, papers = ?, updated_at = ? WHERE id = ?",
        )
        .bind(xml)
        .bind(&chart.title)
        .bind(chart.papers.len() as i64)
        .bind(now_secs())
        .bind(id)
        .execute(&mut *tx)
        .await?;
    }
    if let Some(shared) = req.shared {
        sqlx::query("UPDATE lineage_charts SET shared = ? WHERE id = ?")
            .bind(shared)
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    if let Some(groups) = groups {
        sqlx::query("DELETE FROM lineage_chart_groups WHERE chart_id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        for g in groups {
            sqlx::query("INSERT INTO lineage_chart_groups (chart_id, group_id) VALUES (?, ?)")
                .bind(id)
                .bind(g)
                .execute(&mut *tx)
                .await?;
        }
    }
    tx.commit().await?;
    Ok(())
}

/// 消す（持ち主だけ）。
pub async fn delete_chart(pool: &SqlitePool, uid: i64, id: i64) -> AppResult<()> {
    match owner_of(pool, id).await? {
        None => return Ok(()),
        Some(o) if o != uid => {
            return Err(AppError::Forbidden("自分の系統図だけ消せます".into()));
        }
        Some(_) => {}
    }
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM lineage_chart_groups WHERE chart_id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    crate::sheaves::forget(&mut tx, paper_reader_shared::sheaf::SheafKind::Lineage, id).await?;
    sqlx::query("DELETE FROM lineage_charts WHERE id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

// ───────────── ローカル LLM で作る（#110） ─────────────

/// LLM の答えを待つ時間（論文が多いと長い答えになる）
const GENERATE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(240);
/// LLM の答えの長さの上限（トークン）
const GENERATE_MAX_TOKENS: u32 = 6_000;

/// 系統図にするツリーの名前と論文（見てよいツリーだけ。空なら Err）。
pub async fn source_papers(
    pool: &SqlitePool,
    user: &CurrentUser,
    tree_id: i64,
) -> AppResult<(String, Vec<SourcePaper>)> {
    let view = crate::trees::resolve(pool, user, Some(tree_id)).await?;
    let mut nodes = crate::library::tree_nodes(pool, view.owner_id, view.tree_id).await?;
    if view.read_only {
        nodes = crate::library::hide_confidential(pool, view.owner_id, nodes).await?;
    }
    if nodes.is_empty() {
        return Err(AppError::BadRequest(
            "このツリーに論文がありません。論文グラフに論文を入れてから作ってください".into(),
        ));
    }
    let name = crate::trees::list_trees(pool, user)
        .await?
        .into_iter()
        .find(|t| t.id == view.tree_id)
        .map_or_else(
            || paper_reader_shared::library::DEFAULT_TREE_NAME.to_string(),
            |t| t.name,
        );
    let papers = nodes
        .into_iter()
        .take(MAX_GENERATE_PAPERS)
        .map(|n| SourcePaper {
            id: n.paper_id,
            title: n.title,
            authors: n.authors,
            summary: n.summary,
            parent: n.parent_id,
        })
        .collect();
    Ok((name, papers))
}

/// LLM の答え（JSON）から系統図を作って保存する。読めない答えは保存しない。
pub async fn save_generated(
    pool: &SqlitePool,
    uid: i64,
    topic: &str,
    papers: &[SourcePaper],
    answer: &str,
) -> AppResult<LineageCreated> {
    let answer: GeneratedLineage = crate::llm::extract_json_object(answer)
        .and_then(|j| serde_json::from_str(&j).ok())
        .ok_or_else(|| {
            AppError::ServiceUnavailable(
                "LLM の答えを系統図として読めませんでした。もう一度試してください".into(),
            )
        })?;
    let chart = chart_from_generated(topic, papers, answer).map_err(|e| {
        tracing::warn!(errors = ?e, "generated lineage is invalid");
        AppError::ServiceUnavailable(format!(
            "LLM の答えから系統図を作れませんでした: {}",
            e.join(" / ")
        ))
    })?;
    create_chart(pool, uid, &to_xml(&chart)).await
}

/// `POST /api/lineage/generate` — 論文グラフのツリーから、ローカル LLM で系統図を作る（LLM の枠は解説と共通）。
pub async fn post_generate(
    State(state): State<AppState>,
    user: CurrentUser,
    body: Result<Json<LineageGenerate>, JsonRejection>,
) -> AppResult<Json<LineageCreated>> {
    let req = json_body(body)?;
    let (topic, papers) = source_papers(&state.db, &user, req.tree_id).await?;
    let (system, prompt) = generation_prompt(&topic, &papers);
    let started = std::time::Instant::now();
    let answer = crate::library::complete_json(
        &state,
        &system,
        &prompt,
        response_format(),
        GENERATE_MAX_TOKENS,
        GENERATE_TIMEOUT,
    )
    .await?;
    tracing::info!(
        papers = papers.len(),
        ms = started.elapsed().as_millis() as u64,
        "lineage generated"
    );
    Ok(Json(
        save_generated(&state.db, user.id, &topic, &papers, &answer).await?,
    ))
}

// ───────────── ハンドラ ─────────────

/// `GET /api/lineage`
pub async fn get_list(
    State(state): State<AppState>,
    user: CurrentUser,
) -> AppResult<Json<LineageList>> {
    Ok(Json(LineageList {
        charts: list_charts(&state.db, &user).await?,
    }))
}

/// `GET /api/lineage/{id}`
pub async fn get_one(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> AppResult<Json<LineageDetail>> {
    Ok(Json(get_chart(&state.db, &user, id).await?))
}

/// `POST /api/lineage` — XML から作る。
pub async fn post_create(
    State(state): State<AppState>,
    user: CurrentUser,
    body: Result<Json<LineagePut>, JsonRejection>,
) -> AppResult<Json<LineageCreated>> {
    let req = json_body(body)?;
    let xml = req
        .xml
        .ok_or_else(|| AppError::BadRequest("XML を入れてください".into()))?;
    Ok(Json(create_chart(&state.db, user.id, &xml).await?))
}

/// `POST /api/lineage/{id}` — 中身・共有・範囲を変える。
pub async fn post_update(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    body: Result<Json<LineagePut>, JsonRejection>,
) -> AppResult<StatusCode> {
    update_chart(&state.db, &user, id, &json_body(body)?).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /api/lineage/{id}`
pub async fn delete_handler(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> AppResult<StatusCode> {
    delete_chart(&state.db, user.id, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::groups::tests::{pool, user};
    use paper_reader_shared::lineage::TEMPLATE_XML;

    #[test]
    fn the_template_parses_into_lanes_papers_and_links() {
        let c = parse_xml(TEMPLATE_XML).unwrap();
        assert_eq!(c.title, "視覚ナビゲーション基盤モデルの系統図");
        assert_eq!(c.lanes.len(), 2);
        assert_eq!(c.papers.len(), 2);
        assert_eq!(c.papers[1].short, "ViNT");
        assert_eq!(c.papers[1].arxiv, "2306.14846");
        assert_eq!(c.papers[1].year, Some(2023));
        assert_eq!(c.papers[1].mark, "real");
        assert!(c.marks.iter().any(|m| m.id == "real"));
        assert_eq!(c.links[0].kind, LinkKind::Direct);
        assert_eq!(c.links[0].note, "同じグループの後継");
    }

    #[test]
    fn attributes_and_child_elements_are_both_accepted() {
        let xml = r#"<lineage title="T">
          <papers>
            <paper id="a" title="Alpha: x" lane="l" year="2020" authors="A, B"/>
            <paper id="b"><short>B</short><title>Beta</title><year>2021</year><author>C</author><author>D</author></paper>
          </papers>
          <links><link from="a" to="b" type="reuse"/></links>
        </lineage>"#;
        let c = parse_xml(xml).unwrap();
        assert_eq!(c.papers[0].authors, vec!["A", "B"]);
        assert_eq!(c.papers[1].authors, vec!["C", "D"]);
        assert_eq!(c.papers[1].lane, paper_reader_shared::lineage::DEFAULT_LANE);
        assert_eq!(c.links[0].kind, LinkKind::Reuse);
    }

    #[test]
    fn broken_xml_is_explained_with_line_numbers() {
        assert!(parse_xml("<lineage>").unwrap_err()[0].contains("XML として読めません"));
        assert!(parse_xml("<graph title='x'/>").unwrap_err()[0].contains("<lineage>"));
        let xml = "<lineage title=\"T\">\n<papers>\n<paper id=\"a\" title=\"A\" year=\"twenty\"/>\n</papers>\n<links><link from=\"a\" to=\"z\" type=\"odd\"/></links>\n</lineage>";
        let e = parse_xml(xml).unwrap_err().join("\n");
        assert!(e.contains("3 行目: year"), "{e}");
        assert!(e.contains("5 行目: link の type"), "{e}");
        assert!(e.contains("無いモデル"), "{e}");
    }

    #[test]
    fn dtds_and_huge_documents_are_refused() {
        let bomb = r#"<?xml version="1.0"?><!DOCTYPE l [<!ENTITY a "aaaa"><!ENTITY b "&a;&a;&a;">]><lineage title="&b;"/>"#;
        assert!(parse_xml(bomb).is_err());
        let ext = r#"<!DOCTYPE l [<!ENTITY x SYSTEM "file:///etc/passwd">]><lineage title="&x;"/>"#;
        assert!(parse_xml(ext).is_err());
        let huge = format!(
            "<lineage title=\"t\">{}</lineage>",
            " ".repeat(MAX_LINEAGE_XML_BYTES)
        );
        assert!(parse_xml(&huge).unwrap_err()[0].contains("大きすぎ"));
    }

    #[test]
    fn old_and_new_marks_are_both_read_and_survive_a_round_trip() {
        let old = r#"<lineage title="T"><papers><paper id="a" title="A" evidence="sim"/></papers></lineage>"#;
        assert_eq!(parse_xml(old).unwrap().papers[0].mark, "sim");
        let new = r##"<lineage title="T">
          <marks><mark id="m" name="量産" color="#aa3355" shape="diamond"/></marks>
          <lanes><lane id="l" name="L" color="#123456"/></lanes>
          <papers><paper id="a" title="A" lane="l" mark="m"/><paper id="b" title="B"/></papers>
          <links reuse="部品の流用"><link from="a" to="b" type="reuse"/></links>
        </lineage>"##;
        let c = parse_xml(new).unwrap();
        assert_eq!(c.marks[0].name, "量産");
        assert_eq!(c.link_names.reuse, "部品の流用");
        assert_eq!(parse_xml(&to_xml(&c)).unwrap(), c);
        let odd = new.replace("diamond", "star");
        assert!(parse_xml(&odd).unwrap_err()[0].contains("shape"));
    }

    #[tokio::test]
    async fn only_the_owner_can_change_the_words_and_colors() {
        let pool = pool().await;
        let made = create_chart(&pool, 1, TEMPLATE_XML).await.unwrap();
        let mut chart = get_chart(&pool, &user(1, false), made.id)
            .await
            .unwrap()
            .chart;
        chart.marks[0].name = "量産ずみ".into();
        let put = LineagePut {
            chart: Some(chart.clone()),
            ..Default::default()
        };
        assert!(
            update_chart(&pool, &user(2, false), made.id, &put)
                .await
                .is_err()
        );
        update_chart(&pool, &user(1, false), made.id, &put)
            .await
            .unwrap();
        let got = get_chart(&pool, &user(1, false), made.id).await.unwrap();
        assert_eq!(got.chart, chart);
        assert!(got.xml.contains("量産ずみ"));
        chart.marks[0].color = "javascript:".into();
        let bad = LineagePut {
            chart: Some(chart),
            ..Default::default()
        };
        assert!(
            update_chart(&pool, &user(1, false), made.id, &bad)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn charts_are_private_until_shared_and_then_scoped_to_groups() {
        let pool = pool().await;
        let alice = user(1, false);
        let bob = user(2, false);
        let carol = user(3, false);
        let made = create_chart(&pool, 1, TEMPLATE_XML).await.unwrap();
        assert_eq!(made.title, "視覚ナビゲーション基盤モデルの系統図");
        assert_eq!(list_charts(&pool, &alice).await.unwrap()[0].papers, 2);
        assert!(list_charts(&pool, &bob).await.unwrap().is_empty());
        assert!(matches!(
            get_chart(&pool, &bob, made.id).await,
            Err(AppError::NotFound(_))
        ));
        // 全員に共有
        let share = LineagePut {
            shared: Some(true),
            ..Default::default()
        };
        update_chart(&pool, &alice, made.id, &share).await.unwrap();
        assert_eq!(
            get_chart(&pool, &carol, made.id)
                .await
                .unwrap()
                .chart
                .papers
                .len(),
            2
        );
        // グループだけに
        let g = crate::groups::create_group(&pool, "G", 4).await.unwrap();
        for m in [1, 2] {
            crate::groups::set_member(&pool, g, m, paper_reader_shared::group::GroupRole::Member)
                .await
                .unwrap();
        }
        let scoped = LineagePut {
            groups: Some(vec![g]),
            ..Default::default()
        };
        update_chart(&pool, &alice, made.id, &scoped).await.unwrap();
        assert_eq!(list_charts(&pool, &bob).await.unwrap()[0].groups, vec![g]);
        assert!(list_charts(&pool, &carol).await.unwrap().is_empty());
        // 入っていないグループは選べない・持ち主のほかは変えられない・消せない
        let other = crate::groups::create_group(&pool, "H", 4).await.unwrap();
        let bad = LineagePut {
            groups: Some(vec![other]),
            ..Default::default()
        };
        assert!(update_chart(&pool, &alice, made.id, &bad).await.is_err());
        assert!(matches!(
            update_chart(&pool, &bob, made.id, &share).await,
            Err(AppError::Forbidden(_))
        ));
        assert!(matches!(
            delete_chart(&pool, 2, made.id).await,
            Err(AppError::Forbidden(_))
        ));
        // グループを消しても全員には広がらない
        crate::groups::delete_group(&pool, g, 4).await.unwrap();
        assert!(list_charts(&pool, &bob).await.unwrap().is_empty());
        assert!(list_charts(&pool, &carol).await.unwrap().is_empty());
        delete_chart(&pool, 1, made.id).await.unwrap();
        assert!(list_charts(&pool, &alice).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn bad_xml_is_not_saved_and_updates_replace_the_content() {
        let pool = pool().await;
        let alice = user(1, false);
        assert!(matches!(
            create_chart(&pool, 1, "<lineage title='x'/>").await,
            Err(AppError::BadRequest(_))
        ));
        assert!(list_charts(&pool, &alice).await.unwrap().is_empty());
        let made = create_chart(&pool, 1, TEMPLATE_XML).await.unwrap();
        let xml = TEMPLATE_XML.replace("視覚ナビゲーション基盤モデルの系統図", "新しい題名");
        let put = LineagePut {
            xml: Some(xml.clone()),
            ..Default::default()
        };
        update_chart(&pool, &alice, made.id, &put).await.unwrap();
        let d = get_chart(&pool, &alice, made.id).await.unwrap();
        assert_eq!(d.info.title, "新しい題名");
        assert_eq!(d.xml, xml);
        let broken = LineagePut {
            xml: Some("<lineage".into()),
            ..Default::default()
        };
        assert!(update_chart(&pool, &alice, made.id, &broken).await.is_err());
        assert_eq!(get_chart(&pool, &alice, made.id).await.unwrap().xml, xml);
    }

    async fn put_node(pool: &SqlitePool, uid: i64, id: &str, title: &str, parent: Option<&str>) {
        crate::library::save_node(
            pool,
            uid,
            &paper_reader_shared::library::LibraryPut {
                paper_id: id.into(),
                parent_id: parent.map(str::to_string),
                title: title.into(),
                authors: vec!["A".into()],
                summary: "abstract".into(),
                tree_id: 0,
            },
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn the_tree_papers_become_the_source_and_others_trees_stay_hidden() {
        let pool = pool().await;
        put_node(&pool, 1, "2210.03370", "GNM", None).await;
        put_node(&pool, 1, "2306.14846", "ViNT", Some("2210.03370")).await;
        let (name, papers) = source_papers(&pool, &user(1, false), 0).await.unwrap();
        assert_eq!(name, paper_reader_shared::library::DEFAULT_TREE_NAME);
        assert_eq!(papers.len(), 2);
        let vint = papers.iter().find(|p| p.id == "2306.14846").unwrap();
        assert_eq!(vint.parent.as_deref(), Some("2210.03370"));
        assert_eq!(vint.summary, "abstract");
        // 空のツリーは作れない。共有されていない他人のツリーは見えない
        assert!(matches!(
            source_papers(&pool, &user(2, false), 0).await,
            Err(AppError::BadRequest(_))
        ));
        let t = crate::trees::create_tree(&pool, 1, "秘密").await.unwrap();
        assert!(matches!(
            source_papers(&pool, &user(2, false), t).await,
            Err(AppError::NotFound(_))
        ));
    }

    #[tokio::test]
    async fn an_llm_answer_is_saved_as_a_chart_with_years_from_arxiv() {
        let pool = pool().await;
        put_node(&pool, 1, "2210.03370", "GNM", None).await;
        put_node(&pool, 1, "2306.14846", "ViNT", Some("2210.03370")).await;
        let (name, papers) = source_papers(&pool, &user(1, false), 0).await.unwrap();
        let answer = r#"考えました。{"title":"視覚ナビの系統図","lanes":[{"id":"bk","name":"Berkeley 系"}],
            "papers":[{"key":"p1","short":"GNM","lane":"bk","summary":"汎用モデル"},{"key":"p2","short":"ViNT","lane":"bk","summary":""}],
            "links":[{"from":"p1","to":"p2","type":"direct","note":"後継"}]}"#;
        let made = save_generated(&pool, 1, &name, &papers, answer)
            .await
            .unwrap();
        assert_eq!(made.title, "視覚ナビの系統図");
        let d = get_chart(&pool, &user(1, false), made.id).await.unwrap();
        assert_eq!(d.chart.papers.len(), 2);
        assert!(
            d.chart
                .papers
                .iter()
                .all(|p| p.year.is_some() && p.lane == "bk")
        );
        assert_eq!(d.chart.links.len(), 1);
        // 読めない答えは保存しない
        assert!(matches!(
            save_generated(&pool, 1, &name, &papers, "ごめんなさい").await,
            Err(AppError::ServiceUnavailable(_))
        ));
        assert_eq!(list_charts(&pool, &user(1, false)).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn chart_count_is_capped() {
        let pool = pool().await;
        for _ in 0..MAX_LINEAGE_CHARTS {
            create_chart(&pool, 1, TEMPLATE_XML).await.unwrap();
        }
        assert!(matches!(
            create_chart(&pool, 1, TEMPLATE_XML).await,
            Err(AppError::BadRequest(_))
        ));
    }
}
