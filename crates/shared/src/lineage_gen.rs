//! 論文グラフのツリーから、ローカル LLM で系統図を作る（#110）。
//!
//! - LLM には論文を `p1`・`p2`… の短い記号で渡し、系統（行）・省略名・ひとことの概要・関係だけを JSON で答えさせる
//!   （小さいモデルでも崩れにくいように、XML ではなく JSON の構造化出力にする）
//! - 題名・arXiv の ID・年月（arXiv の ID の YYMM から）は LLM に任せず、ツリーの論文から決める（間違えないように）
//! - 印は LLM には確かめられないので付けない（画面で付ける）
//! - 答えを [`chart_from_generated`] で系統図にし、[`to_xml`] で XML にして、ふつうの系統図と同じに保存する

use serde::{Deserialize, Serialize};

use crate::lineage::{
    DEFAULT_LANE, Lane, LineageChart, LineageLink, LineagePaper, LinkKind, escape_xml, validate,
};

/// 1 回に LLM に渡す論文の数の上限（多いと TTFT とコンテキストが重くなる）
pub const MAX_GENERATE_PAPERS: usize = 60;
/// LLM に渡す題名の長さ
const TITLE_CHARS: usize = 160;
/// LLM に渡す概要の長さ（論文ごと）
const SUMMARY_CHARS: usize = 240;

/// `POST /api/lineage/generate` の body。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineageGenerate {
    /// 論文グラフのツリー（0 は「マイツリー」）
    pub tree_id: i64,
}

/// 系統図にする論文（ツリーの論文）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SourcePaper {
    /// 版なしの arXiv の ID など
    pub id: String,
    pub title: String,
    pub authors: Vec<String>,
    pub summary: String,
    /// ツリーの親（あれば）
    pub parent: Option<String>,
}

/// LLM の答え。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GeneratedLineage {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub lanes: Vec<GeneratedLane>,
    #[serde(default)]
    pub papers: Vec<GeneratedPaper>,
    #[serde(default)]
    pub links: Vec<GeneratedLink>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GeneratedLane {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GeneratedPaper {
    /// `p1` などの記号
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub short: String,
    #[serde(default)]
    pub lane: String,
    /// 印の言葉（ローカル LLM には聞かない。外の AI が Sheaf の下書きに書いたとき）
    #[serde(default)]
    pub mark: String,
    #[serde(default)]
    pub summary: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GeneratedLink {
    #[serde(default)]
    pub from: String,
    #[serde(default)]
    pub to: String,
    #[serde(default, rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub note: String,
}

/// arXiv の ID の年月（新しい形 `YYMM.NNNNN` と古い形 `cs/YYMMNNN`）。読めなければ None。
pub fn arxiv_year_month(id: &str) -> Option<(u16, u8)> {
    let digits = match id.split_once('/') {
        // 古い形: archive/YYMMNNN
        Some((archive, rest))
            if !archive.is_empty()
                && archive
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c == '-' || c == '.') =>
        {
            rest
        }
        Some(_) => return None,
        None => {
            // 新しい形: YYMM.NNNN(N)
            let (head, tail) = id.split_once('.')?;
            if head.len() != 4 || tail.is_empty() || !tail.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
            head
        }
    };
    if digits.len() < 4 || !digits[..4].chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let yy: u16 = digits[..2].parse().ok()?;
    let mm: u8 = digits[2..4].parse().ok()?;
    if !(1..=12).contains(&mm) {
        return None;
    }
    // arXiv は 1991 年から。91〜99 は 1900 年代
    let year = if yy >= 91 { 1900 + yy } else { 2000 + yy };
    Some((year, mm))
}

/// 論文の記号（`p1` から）。
pub fn paper_key(index: usize) -> String {
    format!("p{}", index + 1)
}

/// LLM に渡す system と user のプロンプト。
pub fn generation_prompt(topic: &str, papers: &[SourcePaper]) -> (String, String) {
    let system = "あなたは研究の系譜を整理するアシスタントです。渡された論文（記号 p1, p2…）を、手法の系統ごとの行（lanes）に分け、\
                  各論文の短い省略名（モデル名など。例: ViNT）と日本語 1 文の概要を付け、論文どうしの関係（links）を答えます。\
                  関係の type は direct（直接の後継・基盤）・inferred（同じグループ・設計が似ているなど推定）・reuse（データ・手法の流用）のどれか。\
                  from が元、to が後継です。確かでない関係は inferred にするか書かない。渡されていない論文は答えに入れない。\
                  系統の id は英小文字・数字・_ だけ。出力は指定の JSON だけ。"
        .to_string();
    let keys: Vec<&str> = papers.iter().map(|p| p.id.as_str()).collect();
    let mut lines = Vec::new();
    for (i, p) in papers.iter().take(MAX_GENERATE_PAPERS).enumerate() {
        let year = arxiv_year_month(&p.id).map_or_else(String::new, |(y, _)| format!("（{y} 年）"));
        let mut line = format!(
            "{}: {}{year}",
            paper_key(i),
            crate::tree_image::clip_title(&crate::normalize_whitespace(&p.title), TITLE_CHARS)
        );
        if let Some(parent) = p
            .parent
            .as_deref()
            .and_then(|pid| keys.iter().position(|k| *k == pid))
            .filter(|&j| j < MAX_GENERATE_PAPERS)
        {
            line.push_str(&format!("　ツリーの親: {}", paper_key(parent)));
        }
        let summary = crate::normalize_whitespace(&p.summary);
        if !summary.is_empty() {
            line.push_str(&format!(
                "\n   概要: {}",
                crate::tree_image::clip_title(&summary, SUMMARY_CHARS)
            ));
        }
        lines.push(line);
    }
    let topic = topic.trim();
    let topic = if topic.is_empty() {
        "これらの論文"
    } else {
        topic
    };
    let user = format!(
        "「{topic}」の系統図を作ります。次の論文の系統・省略名・概要・関係を JSON で答えてください。\n\
         「ツリーの親」は利用者が整理したときの親子で、関係の手がかりにしてよい（後継とは限らない）。\n\n{}",
        lines.join("\n")
    );
    (system, user)
}

/// 構造化出力（response_format）の JSON Schema。
pub fn response_format() -> serde_json::Value {
    serde_json::json!({
        "type": "json_schema",
        "json_schema": {
            "name": "lineage",
            "strict": true,
            "schema": {
                "type": "object",
                "additionalProperties": false,
                "required": ["title", "lanes", "papers", "links"],
                "properties": {
                    "title": {"type": "string"},
                    "lanes": {"type": "array", "items": {
                        "type": "object", "additionalProperties": false,
                        "required": ["id", "name"],
                        "properties": {"id": {"type": "string"}, "name": {"type": "string"}}
                    }},
                    "papers": {"type": "array", "items": {
                        "type": "object", "additionalProperties": false,
                        "required": ["key", "short", "lane", "summary"],
                        "properties": {
                            "key": {"type": "string"}, "short": {"type": "string"},
                            "lane": {"type": "string"}, "summary": {"type": "string"}
                        }
                    }},
                    "links": {"type": "array", "items": {
                        "type": "object", "additionalProperties": false,
                        "required": ["from", "to", "type", "note"],
                        "properties": {
                            "from": {"type": "string"}, "to": {"type": "string"},
                            "type": {"type": "string", "enum": ["direct", "inferred", "reuse"]},
                            "note": {"type": "string"}
                        }
                    }}
                }
            }
        }
    })
}

/// 系統図で使える ID（英数字と `_ - . :`）にする。
fn safe_id(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':') {
                c
            } else {
                '_'
            }
        })
        .take(crate::lineage::MAX_ID_CHARS)
        .collect()
}

fn valid_lane_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= crate::lineage::MAX_ID_CHARS
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':'))
}

/// LLM の答えから系統図を作る。題名・ID・年月はツリーの論文から決め、知らない記号・自分自身への関係は捨てる。
pub fn chart_from_generated(
    topic: &str,
    papers: &[SourcePaper],
    answer: GeneratedLineage,
) -> Result<LineageChart, Vec<String>> {
    let papers = &papers[..papers.len().min(MAX_GENERATE_PAPERS)];
    // 系統: 使えない ID は作り直し、名前が空なら ID を名前に
    let mut lane_map: Vec<(String, String)> = Vec::new();
    let mut lanes: Vec<Lane> = Vec::new();
    for (i, l) in answer.lanes.iter().enumerate() {
        let raw = l.id.trim().to_string();
        let id = if valid_lane_id(&raw) {
            raw.clone()
        } else {
            format!("lane{}", i + 1)
        };
        if lanes.iter().any(|x| x.id == id) {
            continue;
        }
        let name = crate::normalize_whitespace(&l.name);
        lanes.push(Lane {
            id: id.clone(),
            name: if name.is_empty() { id.clone() } else { name },
            ..Default::default()
        });
        lane_map.push((raw, id));
    }
    let lane_of = |raw: &str| -> String {
        let raw = raw.trim();
        lane_map
            .iter()
            .find(|(r, _)| r == raw)
            .map(|(_, id)| id.clone())
            .unwrap_or_else(|| DEFAULT_LANE.to_string())
    };
    let ids: Vec<String> = papers.iter().map(|p| safe_id(&p.id)).collect();
    let key_to_id = |key: &str| -> Option<String> {
        let n: usize = key.trim().strip_prefix('p')?.parse().ok()?;
        ids.get(n.checked_sub(1)?).cloned()
    };
    let out_papers: Vec<LineagePaper> = papers
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let ans = answer.papers.iter().find(|a| a.key.trim() == paper_key(i));
            let (year, month) = match arxiv_year_month(&p.id) {
                Some((y, m)) => (Some(y), Some(m)),
                None => (None, None),
            };
            let short = ans
                .map(|a| crate::normalize_whitespace(&a.short))
                .filter(|s| s.chars().count() <= crate::lineage::MAX_SHORT_CHARS)
                .unwrap_or_default();
            LineagePaper {
                id: ids[i].clone(),
                short,
                title: p.title.clone(),
                lane: ans.map_or_else(|| DEFAULT_LANE.to_string(), |a| lane_of(&a.lane)),
                year,
                month,
                mark: ans
                    .map(|a| crate::normalize_whitespace(&a.mark))
                    .unwrap_or_default(),
                arxiv: if crate::is_arxiv_id(&p.id) {
                    p.id.clone()
                } else {
                    String::new()
                },
                url: String::new(),
                authors: p.authors.clone(),
                summary: ans
                    .map(|a| {
                        crate::tree_image::clip_title(&a.summary, crate::lineage::MAX_SUMMARY_CHARS)
                    })
                    .unwrap_or_default(),
            }
        })
        .collect();
    let mut links: Vec<LineageLink> = answer
        .links
        .iter()
        .filter_map(|l| {
            let (from, to) = (key_to_id(&l.from)?, key_to_id(&l.to)?);
            (from != to).then(|| LineageLink {
                from,
                to,
                // 知らない種類は「推定」にする（確かでないものを実線にしない）
                kind: LinkKind::parse(&l.kind).unwrap_or(LinkKind::Inferred),
                note: crate::normalize_whitespace(&l.note),
            })
        })
        .collect();
    // LLM が関係を返さなければ、ツリーの親子を推定の関係にする
    if links.is_empty() {
        for (i, p) in papers.iter().enumerate() {
            if let Some(j) = p
                .parent
                .as_deref()
                .and_then(|pid| papers.iter().position(|x| x.id == pid))
            {
                links.push(LineageLink {
                    from: ids[j].clone(),
                    to: ids[i].clone(),
                    kind: LinkKind::Inferred,
                    note: "論文グラフのツリーの親子".into(),
                });
            }
        }
    }
    let title = crate::normalize_whitespace(&answer.title);
    // 空か、ツリーの名前そのままなら「の系統図」を付ける
    let title = if title.is_empty() || title == crate::normalize_whitespace(topic) {
        format!("{} の系統図", topic.trim())
    } else {
        title
    };
    validate(LineageChart {
        title,
        description: "論文グラフのツリーからローカル LLM が作りました（年月は arXiv の ID から。印は付けていません）"
            .into(),
        lanes,
        papers: out_papers,
        links,
        ..Default::default()
    })
}

/// 系統図を XML にする（[`crate::lineage::SPEC`] の形。サーバーの読み取りで同じものに戻る）。
pub fn to_xml(chart: &LineageChart) -> String {
    let e = escape_xml;
    let mut s = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<lineage title=\"{}\">\n",
        e(&chart.title)
    );
    if !chart.description.is_empty() {
        s.push_str(&format!(
            "  <description>{}</description>\n",
            e(&chart.description)
        ));
    }
    if !chart.marks.is_empty() {
        s.push_str("  <marks>\n");
        for m in &chart.marks {
            s.push_str(&format!(
                "    <mark id=\"{}\" name=\"{}\" color=\"{}\" shape=\"{}\"/>\n",
                e(&m.id),
                e(&m.name),
                e(&m.color),
                m.shape.as_str()
            ));
        }
        s.push_str("  </marks>\n");
    }
    s.push_str("  <lanes>\n");
    // 系統を書かなかった論文の行（DEFAULT_LANE）は、読み取るときに自動で足される（名前か色を変えたときだけ書く）
    let plain = |l: &Lane| l.id == DEFAULT_LANE && l.name == DEFAULT_LANE && l.color.is_empty();
    for l in chart.lanes.iter().filter(|l| !plain(l)) {
        s.push_str(&format!(
            "    <lane id=\"{}\" name=\"{}\"",
            e(&l.id),
            e(&l.name)
        ));
        if !l.color.is_empty() {
            s.push_str(&format!(" color=\"{}\"", e(&l.color)));
        }
        s.push_str("/>\n");
    }
    s.push_str("  </lanes>\n  <papers>\n");
    for p in &chart.papers {
        s.push_str(&format!("    <paper id=\"{}\"", e(&p.id)));
        if !p.short.is_empty() {
            s.push_str(&format!(" short=\"{}\"", e(&p.short)));
        }
        if p.lane != DEFAULT_LANE {
            s.push_str(&format!(" lane=\"{}\"", e(&p.lane)));
        }
        if let Some(y) = p.year {
            s.push_str(&format!(" year=\"{y}\""));
        }
        if let Some(m) = p.month {
            s.push_str(&format!(" month=\"{m}\""));
        }
        if !p.mark.is_empty() {
            s.push_str(&format!(" mark=\"{}\"", e(&p.mark)));
        }
        s.push_str(">\n");
        s.push_str(&format!("      <title>{}</title>\n", e(&p.title)));
        if !p.arxiv.is_empty() {
            s.push_str(&format!("      <arxiv>{}</arxiv>\n", e(&p.arxiv)));
        }
        if !p.url.is_empty() {
            s.push_str(&format!("      <url>{}</url>\n", e(&p.url)));
        }
        if !p.authors.is_empty() {
            s.push_str(&format!(
                "      <authors>{}</authors>\n",
                e(&p.authors.join("; "))
            ));
        }
        if !p.summary.is_empty() {
            s.push_str(&format!("      <summary>{}</summary>\n", e(&p.summary)));
        }
        s.push_str("    </paper>\n");
    }
    s.push_str("  </papers>\n  <links");
    for (key, name) in [
        ("direct", &chart.link_names.direct),
        ("inferred", &chart.link_names.inferred),
        ("reuse", &chart.link_names.reuse),
    ] {
        if !name.is_empty() {
            s.push_str(&format!(" {key}=\"{}\"", e(name)));
        }
    }
    s.push_str(">\n");
    for l in &chart.links {
        let kind = match l.kind {
            LinkKind::Direct => "direct",
            LinkKind::Inferred => "inferred",
            LinkKind::Reuse => "reuse",
        };
        s.push_str(&format!(
            "    <link from=\"{}\" to=\"{}\" type=\"{kind}\"",
            e(&l.from),
            e(&l.to)
        ));
        if !l.note.is_empty() {
            s.push_str(&format!(" note=\"{}\"", e(&l.note)));
        }
        s.push_str("/>\n");
    }
    s.push_str("  </links>\n</lineage>\n");
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn src(id: &str, title: &str, parent: Option<&str>) -> SourcePaper {
        SourcePaper {
            id: id.into(),
            title: title.into(),
            authors: vec!["A. Author".into()],
            summary: "A long abstract about navigation. ".repeat(20),
            parent: parent.map(str::to_string),
        }
    }

    fn papers() -> Vec<SourcePaper> {
        vec![
            src("2210.03370", "GNM: A General Navigation Model", None),
            src(
                "2306.14846",
                "ViNT: A Foundation Model for Visual Navigation",
                Some("2210.03370"),
            ),
            src("cs/0701001", "An Old Paper", None),
        ]
    }

    fn generated() -> GeneratedLineage {
        GeneratedLineage {
            title: "視覚ナビの系統図".into(),
            lanes: vec![
                GeneratedLane {
                    id: "berkeley".into(),
                    name: "Berkeley 系".into(),
                },
                GeneratedLane {
                    id: "bad id!".into(),
                    name: "変な ID".into(),
                },
            ],
            papers: vec![
                GeneratedPaper {
                    key: "p1".into(),
                    mark: String::new(),
                    short: "GNM".into(),
                    lane: "berkeley".into(),
                    summary: "汎用のナビゲーションモデル".into(),
                },
                GeneratedPaper {
                    key: "p2".into(),
                    mark: String::new(),
                    short: "ViNT".into(),
                    lane: "berkeley".into(),
                    summary: String::new(),
                },
                GeneratedPaper {
                    key: "p9".into(),
                    mark: String::new(),
                    short: "Ghost".into(),
                    lane: "berkeley".into(),
                    summary: "無い論文".into(),
                },
            ],
            links: vec![
                GeneratedLink {
                    from: "p1".into(),
                    to: "p2".into(),
                    kind: "direct".into(),
                    note: "後継".into(),
                },
                GeneratedLink {
                    from: "p2".into(),
                    to: "p2".into(),
                    kind: "direct".into(),
                    note: String::new(),
                },
                GeneratedLink {
                    from: "p1".into(),
                    to: "p9".into(),
                    kind: "direct".into(),
                    note: String::new(),
                },
                GeneratedLink {
                    from: "p3".into(),
                    to: "p1".into(),
                    kind: "weird".into(),
                    note: String::new(),
                },
            ],
        }
    }

    #[test]
    fn year_and_month_come_from_the_arxiv_id() {
        assert_eq!(arxiv_year_month("2306.14846"), Some((2023, 6)));
        assert_eq!(arxiv_year_month("0704.0001"), Some((2007, 4)));
        assert_eq!(arxiv_year_month("cs/0701001"), Some((2007, 1)));
        assert_eq!(arxiv_year_month("hep-th/9901001"), Some((1999, 1)));
        assert_eq!(arxiv_year_month("2313.00001"), None, "13 月は無い");
        assert_eq!(arxiv_year_month("biorxiv:10.1101/2024.01.01.123"), None);
        assert_eq!(arxiv_year_month(""), None);
    }

    #[test]
    fn the_prompt_lists_papers_by_key_with_clipped_text_and_tree_parents() {
        let (system, user) = generation_prompt("視覚ナビ", &papers());
        assert!(system.contains("JSON"));
        assert!(system.contains("第") || system.contains("系統"));
        assert!(user.contains("「視覚ナビ」"));
        assert!(user.contains("p1: GNM: A General Navigation Model（2022 年）"));
        assert!(user.contains("p2: ViNT"));
        assert!(user.contains("ツリーの親: p1"), "{user}");
        // 概要は短く切る
        assert!(
            user.chars().count() < 3 * (TITLE_CHARS + SUMMARY_CHARS + 80) + 600,
            "{}",
            user.chars().count()
        );
        let many: Vec<SourcePaper> = (0..MAX_GENERATE_PAPERS + 5)
            .map(|i| src(&format!("2301.{i:05}"), "T", None))
            .collect();
        let (_, user) = generation_prompt("", &many);
        assert!(user.contains(&paper_key(MAX_GENERATE_PAPERS - 1)));
        assert!(!user.contains(&format!("{}:", paper_key(MAX_GENERATE_PAPERS))));
    }

    #[test]
    fn the_schema_pins_the_link_types() {
        let f = response_format();
        assert_eq!(f["type"], "json_schema");
        let s = f.to_string();
        assert!(s.contains("\"direct\"") && s.contains("\"inferred\"") && s.contains("\"reuse\""));
        assert!(s.contains("\"lanes\"") && s.contains("\"links\""));
    }

    #[test]
    fn the_chart_takes_facts_from_the_tree_and_only_shapes_from_the_llm() {
        let c = chart_from_generated("視覚ナビ", &papers(), generated()).unwrap();
        assert_eq!(c.title, "視覚ナビの系統図");
        assert_eq!(
            c.papers.len(),
            3,
            "ツリーの論文は全部入り、LLM が足した論文は入らない"
        );
        let gnm = &c.papers[0];
        assert_eq!(gnm.id, "2210.03370");
        assert_eq!(gnm.arxiv, "2210.03370");
        assert_eq!(gnm.title, "GNM: A General Navigation Model");
        assert_eq!((gnm.year, gnm.month), (Some(2022), Some(10)));
        assert_eq!(gnm.short, "GNM");
        assert_eq!(gnm.mark, "");
        assert_eq!(gnm.summary, "汎用のナビゲーションモデル");
        // 古い形の ID は使える ID にする（/ は使えない）
        assert_eq!(c.papers[2].id, "cs_0701001");
        assert_eq!(c.papers[2].arxiv, "cs/0701001");
        // LLM が系統を付けなかった論文は「その他」
        assert_eq!(c.papers[2].lane, DEFAULT_LANE);
        // 使えない系統の ID は作り直す
        assert!(c.lanes.iter().all(|l| !l.id.contains(' ')));
        // 関係は有効なものだけ（自分自身・無い論文は捨て、知らない種類は推定にする）
        assert_eq!(c.links.len(), 2, "{:?}", c.links);
        assert_eq!(
            (
                c.links[0].from.as_str(),
                c.links[0].to.as_str(),
                c.links[0].kind
            ),
            ("2210.03370", "2306.14846", LinkKind::Direct)
        );
        assert_eq!(c.links[1].kind, LinkKind::Inferred);
    }

    #[test]
    fn an_empty_answer_still_gives_a_chart_and_the_tree_parents_fill_in() {
        let c = chart_from_generated("視覚ナビ", &papers(), GeneratedLineage::default()).unwrap();
        assert_eq!(c.title, "視覚ナビ の系統図");
        assert_eq!(c.papers.len(), 3);
        // LLM が関係を返さなければ、ツリーの親子を推定の関係として使う
        assert_eq!(c.links.len(), 1);
        assert_eq!(c.links[0].kind, LinkKind::Inferred);
        assert!(chart_from_generated("x", &[], GeneratedLineage::default()).is_err());
        // ツリーの名前をそのまま題名にしてきたら、「の系統図」を付ける
        let echoed = GeneratedLineage {
            title: " マイツリー ".into(),
            ..Default::default()
        };
        let c = chart_from_generated("マイツリー", &papers(), echoed).unwrap();
        assert_eq!(c.title, "マイツリー の系統図");
    }

    #[test]
    fn papers_without_a_lane_can_be_read_back() {
        let papers = [SourcePaper {
            id: "2301.00001".into(),
            title: "A".into(),
            ..Default::default()
        }];
        let c = chart_from_generated("t", &papers, GeneratedLineage::default()).unwrap();
        assert_eq!(c.papers[0].lane, DEFAULT_LANE);
        // 読み取りはサーバー（使えない字の ID を断る）なので、書かないことを確かめる
        assert!(!to_xml(&c).contains(DEFAULT_LANE));
    }

    #[test]
    fn xml_round_trips_and_escapes_text() {
        let mut c = chart_from_generated("視覚ナビ", &papers(), generated()).unwrap();
        c.papers[0].summary = "A < B & \"C\"".into();
        let xml = to_xml(&c);
        assert!(xml.starts_with("<?xml"));
        assert!(xml.contains("A &lt; B &amp; &quot;C&quot;"));
        assert!(!xml.contains("<script"));
        // 書いたものを同じ形に読み戻せる（読み取りはサーバーの roxmltree なので、ここでは形だけ）
        assert_eq!(xml.matches("<paper ").count(), 3);
        assert_eq!(xml.matches("<link ").count(), 2);
        assert!(!xml.contains("evidence"));
        assert!(xml.contains("type=\"direct\""));
        assert!(xml.contains("<arxiv>cs/0701001</arxiv>"));
        let lanes: Vec<Lane> = c.lanes.clone();
        // 「その他」の行は書かない（読み取るときに足される）
        for l in lanes.into_iter().filter(|l| l.id != DEFAULT_LANE) {
            assert!(xml.contains(&format!("<lane id=\"{}\"", l.id)));
        }
        let _ = (
            LineagePaper::default(),
            LineageLink::default(),
            validate,
            escape_xml,
        );
    }
}
