//! 系統図（論文・モデルの系譜）: 系統（行）× 年（列）にモデルを並べ、後継・推定・流用の関係を線で結ぶ図。
//!
//! - 中身は XML で書く（サーバーが読んで確かめる。書き方は [`SPEC`]・[`TEMPLATE_XML`]）。生成 AI に書かせられる（#97 の取り込み）
//! - 図のノードには省略名（`short`。無ければ題名から作る）を出し、押すと正式な題名・概要が出る。祖先と子孫を強調する
//! - 配置（[`layout`]）・絞り込み・SVG への書き出しはここで行う（画面とテストで同じ計算を使う）

use std::collections::{HashMap, HashSet, VecDeque};

use serde::{Deserialize, Serialize};

pub use crate::lineage_marks::{
    LinkNames, MAX_MARK_CHARS, MAX_MARKS, Mark, MarkShape, hex, lane_color, link_name, mark_of,
    parse_color,
};

/// XML の大きさの上限（バイト）
pub const MAX_LINEAGE_XML_BYTES: usize = 512 * 1024;
/// 1 つの系統図のモデルの数の上限
pub const MAX_LINEAGE_PAPERS: usize = 600;
/// 1 つの系統図の関係の数の上限
pub const MAX_LINEAGE_LINKS: usize = 3_000;
/// 1 つの系統図の系統（行）の数の上限
pub const MAX_LINEAGE_LANES: usize = 60;
/// 1 人が持てる系統図の数の上限
pub const MAX_LINEAGE_CHARTS: usize = 50;
/// ID の長さの上限
pub const MAX_ID_CHARS: usize = 64;
/// 省略名の長さの上限
pub const MAX_SHORT_CHARS: usize = 40;
/// 題名・系統名の長さの上限
pub const MAX_TITLE_CHARS: usize = 300;
/// 概要・説明の長さの上限
pub const MAX_SUMMARY_CHARS: usize = 2_000;
/// URL の長さの上限
pub const MAX_URL_CHARS: usize = 2_000;
/// 省略名が無いとき、題名から作る省略名の長さ
pub const AUTO_SHORT_CHARS: usize = 16;
/// 確かめたときに返す誤りの数の上限
const MAX_ERRORS: usize = 20;
/// 系統を書かなかったモデルを入れる行の名前
pub const DEFAULT_LANE: &str = "その他";
/// 年が無いモデルの列の見出し
pub const UNKNOWN_YEAR_LABEL: &str = "年不明";

/// 関係の種類（線の描き方）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LinkKind {
    /// 直接の後継・基盤（実線）
    #[default]
    Direct,
    /// 推定（同グループ・設計の類似。破線）
    Inferred,
    /// データ・手法の流用（点線）
    Reuse,
}

impl LinkKind {
    pub const ALL: [LinkKind; 3] = [LinkKind::Direct, LinkKind::Inferred, LinkKind::Reuse];

    /// XML の値を読む（空は直接）。知らない値は None。
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_lowercase().as_str() {
            "" | "direct" | "直接" => Some(Self::Direct),
            "inferred" | "estimated" | "推定" => Some(Self::Inferred),
            "reuse" | "data" | "流用" => Some(Self::Reuse),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Direct => "直接の後継・基盤",
            Self::Inferred => "推定（同グループ・設計の類似）",
            Self::Reuse => "データ・手法の流用",
        }
    }
}

/// 系統（図の行）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lane {
    pub id: String,
    pub name: String,
    /// 枠の色（`#rrggbb`。空なら順に割り当てる）
    #[serde(default)]
    pub color: String,
}

/// 系統図のモデル（論文）1 つ。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineagePaper {
    pub id: String,
    /// 省略名（図に出す名前。空なら題名から作る）
    #[serde(default)]
    pub short: String,
    pub title: String,
    /// 系統の ID
    pub lane: String,
    #[serde(default)]
    pub year: Option<u16>,
    #[serde(default)]
    pub month: Option<u8>,
    /// 印の ID（空なら印なし）
    #[serde(default)]
    pub mark: String,
    /// arXiv の ID（あればこのアプリで開ける）
    #[serde(default)]
    pub arxiv: String,
    /// 論文・プロジェクトのページ（http・https）
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub authors: Vec<String>,
    #[serde(default)]
    pub summary: String,
}

/// 関係 1 本（from が元、to が後継・派生）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineageLink {
    pub from: String,
    pub to: String,
    #[serde(default)]
    pub kind: LinkKind,
    #[serde(default)]
    pub note: String,
}

/// 系統図の中身。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineageChart {
    pub title: String,
    #[serde(default)]
    pub description: String,
    pub lanes: Vec<Lane>,
    pub papers: Vec<LineagePaper>,
    pub links: Vec<LineageLink>,
    /// この図で使う印（言葉・色・形は図ごとに決める）
    #[serde(default)]
    pub marks: Vec<Mark>,
    /// 線の言葉（空なら既定）
    #[serde(default)]
    pub link_names: LinkNames,
}

/// 系統図の一覧の 1 件（`GET /api/lineage`）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineageInfo {
    pub id: i64,
    pub title: String,
    pub owner: String,
    pub mine: bool,
    /// メンバーに共有している
    pub shared: bool,
    /// 共有の範囲のグループ（空なら全員）
    #[serde(default)]
    pub groups: Vec<i64>,
    #[serde(default)]
    pub group_names: Vec<String>,
    pub papers: u32,
    pub updated_at: i64,
}

/// `GET /api/lineage` の応答（自分の系統図と、自分に共有された系統図）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineageList {
    pub charts: Vec<LineageInfo>,
}

/// `GET /api/lineage/{id}` の応答。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineageDetail {
    pub info: LineageInfo,
    pub chart: LineageChart,
    /// 元の XML（そのまま保存できる）
    pub xml: String,
}

/// `POST /api/lineage`（作る）と `POST /api/lineage/{id}`（変える。指定したものだけ）の body。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineagePut {
    #[serde(default)]
    pub xml: Option<String>,
    /// 画面で直した中身（印の言葉・色など。XML はサーバーが作り直す）
    #[serde(default)]
    pub chart: Option<LineageChart>,
    #[serde(default)]
    pub shared: Option<bool>,
    #[serde(default)]
    pub groups: Option<Vec<i64>>,
}

/// `POST /api/lineage` の応答。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineageCreated {
    pub id: i64,
    pub title: String,
}

/// ID に使える文字か（英数字と `_ - . :`）。
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.chars().count() <= MAX_ID_CHARS
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':'))
}

fn clean(s: &str) -> String {
    crate::normalize_whitespace(&s.replace(|c: char| c.is_control() && c != '\n', " "))
}

fn too_long(s: &str, max: usize) -> bool {
    s.chars().count() > max
}

/// 読んだ系統図を確かめて整える。誤りは利用者が直せるよう日本語で、最大 20 件返す。
///
/// - 系統を書かないモデルは「その他」に、宣言していない系統はその ID を名前にして足す
/// - 同じ関係は 1 本にまとめる。自分自身への関係・無いモデルへの関係は誤り
pub fn validate(chart: LineageChart) -> Result<LineageChart, Vec<String>> {
    let mut errors = Vec::new();
    let mut push = |e: String| {
        if errors.len() < MAX_ERRORS {
            errors.push(e);
        }
    };
    let title = clean(&chart.title);
    if title.is_empty() {
        push("系統図の題名（lineage の title）を書いてください".into());
    } else if too_long(&title, MAX_TITLE_CHARS) {
        push(format!("系統図の題名は {MAX_TITLE_CHARS} 文字までです"));
    }
    let description = clean(&chart.description);
    if too_long(&description, MAX_SUMMARY_CHARS) {
        push(format!("説明は {MAX_SUMMARY_CHARS} 文字までです"));
    }
    if chart.papers.is_empty() {
        push("モデル（paper）が 1 つもありません".into());
    }
    if chart.papers.len() > MAX_LINEAGE_PAPERS {
        push(format!("モデルは {MAX_LINEAGE_PAPERS} 個までです"));
    }
    if chart.links.len() > MAX_LINEAGE_LINKS {
        push(format!("関係は {MAX_LINEAGE_LINKS} 本までです"));
    }

    let mut lanes: Vec<Lane> = Vec::new();
    for l in chart.lanes {
        let id = l.id.trim().to_string();
        let name = clean(&l.name);
        // 「その他」は、系統を書かなかった論文のためにこちらで足した行
        if !valid_id(&id) && id != DEFAULT_LANE {
            push(format!(
                "系統の ID「{id}」は英数字と _ - . : で書いてください"
            ));
            continue;
        }
        if lanes.iter().any(|x| x.id == id) {
            push(format!("系統の ID「{id}」が重なっています"));
            continue;
        }
        if too_long(&name, MAX_TITLE_CHARS) {
            push(format!("系統「{id}」の名前が長すぎます"));
        }
        let name = if name.is_empty() { id.clone() } else { name };
        let color = crate::lineage_marks::clean_color(&l.color).unwrap_or_else(|e| {
            push(e);
            String::new()
        });
        lanes.push(Lane { id, name, color });
    }

    let mut marks = crate::lineage_marks::clean_marks(chart.marks, clean, &mut push);
    let mut link_names = LinkNames::default();
    for k in LinkKind::ALL {
        let name = clean(chart.link_names.get(k));
        if too_long(&name, MAX_MARK_CHARS) {
            push(format!("関係の言葉は {MAX_MARK_CHARS} 文字までです"));
        }
        *link_names.get_mut(k) = name;
    }

    let mut papers: Vec<LineagePaper> = Vec::new();
    for p in chart.papers {
        let id = p.id.trim().to_string();
        if !valid_id(&id) {
            push(format!(
                "モデルの ID「{id}」は英数字と _ - . : で書いてください"
            ));
            continue;
        }
        if papers.iter().any(|x| x.id == id) {
            push(format!("モデルの ID「{id}」が重なっています"));
            continue;
        }
        let short = clean(&p.short);
        let title = clean(&p.title);
        let title = if title.is_empty() {
            short.clone()
        } else {
            title
        };
        if title.is_empty() {
            push(format!(
                "モデル「{id}」に題名（title）か省略名（short）を書いてください"
            ));
        }
        if too_long(&short, MAX_SHORT_CHARS) {
            push(format!(
                "モデル「{id}」の省略名は {MAX_SHORT_CHARS} 文字までです"
            ));
        }
        if too_long(&title, MAX_TITLE_CHARS) {
            push(format!(
                "モデル「{id}」の題名は {MAX_TITLE_CHARS} 文字までです"
            ));
        }
        if let Some(y) = p.year
            && !(1900..=2100).contains(&y)
        {
            push(format!("モデル「{id}」の年（{y}）が正しくありません"));
        }
        if let Some(m) = p.month
            && !(1..=12).contains(&m)
        {
            push(format!(
                "モデル「{id}」の月（{m}）は 1〜12 で書いてください"
            ));
        }
        let arxiv = p.arxiv.trim().to_string();
        if !arxiv.is_empty() && !crate::is_arxiv_id(&arxiv) {
            push(format!(
                "モデル「{id}」の arXiv の ID「{arxiv}」が正しくありません"
            ));
        }
        let url = p.url.trim().to_string();
        if !url.is_empty()
            && (!(url.starts_with("https://") || url.starts_with("http://"))
                || too_long(&url, MAX_URL_CHARS)
                || url.chars().any(|c| c.is_whitespace() || c.is_control()))
        {
            push(format!(
                "モデル「{id}」の url は http・https のアドレスで書いてください"
            ));
        }
        let summary = clean(&p.summary);
        if too_long(&summary, MAX_SUMMARY_CHARS) {
            push(format!(
                "モデル「{id}」の概要は {MAX_SUMMARY_CHARS} 文字までです"
            ));
        }
        let mut lane = p.lane.trim().to_string();
        if lane.is_empty() {
            lane = DEFAULT_LANE.to_string();
        }
        if !lanes.iter().any(|l| l.id == lane) {
            if lanes.len() >= MAX_LINEAGE_LANES {
                push(format!("系統は {MAX_LINEAGE_LANES} 個までです"));
            } else {
                lanes.push(Lane {
                    id: lane.clone(),
                    name: lane.clone(),
                    ..Default::default()
                });
            }
        }
        let authors = p
            .authors
            .iter()
            .map(|a| clean(a))
            .filter(|a| !a.is_empty())
            .take(50)
            .collect();
        papers.push(LineagePaper {
            id,
            short,
            title,
            lane,
            year: p.year,
            month: p.month,
            mark: crate::lineage_marks::resolve_mark(&mut marks, clean(&p.mark)),
            arxiv,
            url,
            authors,
            summary,
        });
    }
    if lanes.len() > MAX_LINEAGE_LANES {
        push(format!("系統は {MAX_LINEAGE_LANES} 個までです"));
    }

    let mut links: Vec<LineageLink> = Vec::new();
    for l in chart.links {
        let (from, to) = (l.from.trim().to_string(), l.to.trim().to_string());
        let exists = |id: &str| papers.iter().any(|p| p.id == id);
        if !exists(&from) || !exists(&to) {
            push(format!(
                "関係「{from} → {to}」に、無いモデルの ID があります"
            ));
            continue;
        }
        if from == to {
            push(format!("関係「{from} → {to}」は自分自身を指しています"));
            continue;
        }
        if links
            .iter()
            .any(|x| x.from == from && x.to == to && x.kind == l.kind)
        {
            continue;
        }
        links.push(LineageLink {
            from,
            to,
            kind: l.kind,
            note: clean(&l.note),
        });
    }

    if errors.is_empty() {
        Ok(LineageChart {
            title,
            description,
            lanes,
            papers,
            links,
            marks,
            link_names,
        })
    } else {
        Err(errors)
    }
}

/// 図に出す名前: 省略名があればそれ、無ければ題名の「:」より前（短いとき）か、題名の頭。
pub fn display_name(p: &LineagePaper) -> String {
    if !p.short.is_empty() {
        return p.short.clone();
    }
    if let Some((head, _)) = p.title.split_once(':') {
        let head = head.trim();
        if !head.is_empty() && head.chars().count() <= AUTO_SHORT_CHARS {
            return head.to_string();
        }
    }
    crate::tree_image::clip_title(&p.title, AUTO_SHORT_CHARS)
}

/// どの関係も持たないモデル（系統関係が未特定。図では白抜き）。
pub fn unlinked(chart: &LineageChart) -> Vec<bool> {
    let linked: HashSet<&str> = chart
        .links
        .iter()
        .flat_map(|l| [l.from.as_str(), l.to.as_str()])
        .collect();
    chart
        .papers
        .iter()
        .map(|p| !linked.contains(p.id.as_str()))
        .collect()
}

/// 図の絞り込み。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageFilter {
    /// 系統（None ならすべて）
    pub lane: Option<String>,
    /// 印の ID（None ならすべて、空なら印の無いもの）
    pub mark: Option<String>,
    /// 推定の関係も出す
    pub show_inferred: bool,
    /// 系統関係が未特定のモデルも出す
    pub show_unlinked: bool,
}

impl Default for LineageFilter {
    fn default() -> Self {
        Self {
            lane: None,
            mark: None,
            show_inferred: true,
            show_unlinked: true,
        }
    }
}

/// 出すモデル。
pub fn visible(chart: &LineageChart, f: &LineageFilter) -> Vec<bool> {
    let lone = unlinked(chart);
    chart
        .papers
        .iter()
        .zip(lone)
        .map(|(p, lone)| {
            f.lane.as_ref().is_none_or(|l| *l == p.lane)
                && f.mark.as_ref().is_none_or(|m| *m == p.mark)
                && (f.show_unlinked || !lone)
        })
        .collect()
}

/// 出す関係（両端が出ていて、推定は出すときだけ）の番号。
pub fn visible_links(chart: &LineageChart, shown: &[bool], show_inferred: bool) -> Vec<usize> {
    let index = index_by_id(chart);
    chart
        .links
        .iter()
        .enumerate()
        .filter(|(_, l)| show_inferred || l.kind != LinkKind::Inferred)
        .filter(|(_, l)| {
            let on = |id: &str| index.get(id).is_some_and(|&i| shown.get(i) == Some(&true));
            on(&l.from) && on(&l.to)
        })
        .map(|(i, _)| i)
        .collect()
}

fn index_by_id(chart: &LineageChart) -> HashMap<&str, usize> {
    chart
        .papers
        .iter()
        .enumerate()
        .map(|(i, p)| (p.id.as_str(), i))
        .collect()
}

/// 選んだモデルの祖先（元モデル）と子孫（派生モデル）。選んだモデル自身は含まない。
pub fn relatives(
    chart: &LineageChart,
    selected: usize,
    show_inferred: bool,
) -> (Vec<bool>, Vec<bool>) {
    let n = chart.papers.len();
    let index = index_by_id(chart);
    let mut up: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut down: Vec<Vec<usize>> = vec![Vec::new(); n];
    for l in &chart.links {
        if !show_inferred && l.kind == LinkKind::Inferred {
            continue;
        }
        if let (Some(&a), Some(&b)) = (index.get(l.from.as_str()), index.get(l.to.as_str())) {
            down[a].push(b);
            up[b].push(a);
        }
    }
    let walk = |next: &Vec<Vec<usize>>| {
        let mut seen = vec![false; n];
        let mut queue: VecDeque<usize> = VecDeque::new();
        if selected < n {
            queue.push_back(selected);
        }
        while let Some(i) = queue.pop_front() {
            for &j in &next[i] {
                if j != selected && !seen[j] {
                    seen[j] = true;
                    queue.push_back(j);
                }
            }
        }
        seen
    };
    (walk(&up), walk(&down))
}

/// 名前（省略名・題名・ID・著者・arXiv の ID）で探す。語がすべて含まれるもの。
pub fn search(chart: &LineageChart, query: &str) -> Vec<usize> {
    if query.trim().is_empty() {
        return Vec::new();
    }
    chart
        .papers
        .iter()
        .enumerate()
        .filter(|(_, p)| {
            let short = display_name(p);
            let authors = p.authors.join(" ");
            crate::listing::matches_query(&[&short, &p.title, &p.id, &authors, &p.arxiv], query)
        })
        .map(|(i, _)| i)
        .collect()
}

/// 配置の大きさ（論理ピクセル）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayoutOptions {
    pub node_w: f32,
    pub node_h: f32,
    pub gap_x: f32,
    pub gap_y: f32,
    /// 左の系統名の幅
    pub lane_label_w: f32,
    /// 上の年の見出しの高さ
    pub header_h: f32,
    /// 1 つの枠（系統 × 年）に縦に並べる数（超えたら右に列を足す）
    pub max_rows: usize,
}

impl Default for LayoutOptions {
    fn default() -> Self {
        Self {
            node_w: 112.0,
            node_h: 24.0,
            gap_x: 14.0,
            gap_y: 7.0,
            lane_label_w: 150.0,
            header_h: 28.0,
            max_rows: 6,
        }
    }
}

impl LayoutOptions {
    /// 正式な題名を出すとき（ノードを広くする）
    pub fn wide() -> Self {
        Self {
            node_w: 240.0,
            ..Self::default()
        }
    }
}

/// ノードの置き場所。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NodeBox {
    /// `chart.papers` の番号
    pub index: usize,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl NodeBox {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x <= self.x + self.w && y >= self.y && y <= self.y + self.h
    }
}

/// 系統の帯（行）。
#[derive(Debug, Clone, PartialEq)]
pub struct LaneBand {
    pub name: String,
    pub y: f32,
    pub h: f32,
}

/// 年の列。
#[derive(Debug, Clone, PartialEq)]
pub struct YearColumn {
    pub label: String,
    pub x: f32,
    pub w: f32,
}

/// 図の配置。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LineageLayout {
    pub nodes: Vec<NodeBox>,
    pub lanes: Vec<LaneBand>,
    pub years: Vec<YearColumn>,
    pub width: f32,
    pub height: f32,
}

impl LineageLayout {
    /// `chart.papers` の番号から、置き場所を探す。
    pub fn node(&self, index: usize) -> Option<&NodeBox> {
        self.nodes.iter().find(|n| n.index == index)
    }

    /// 点の下のノード（`chart.papers` の番号）。
    pub fn hit(&self, x: f32, y: f32) -> Option<usize> {
        self.nodes
            .iter()
            .find(|n| n.contains(x, y))
            .map(|n| n.index)
    }
}

/// 出すモデルを、系統（行）× 年（列）の枠に並べる。枠の中は月・名前の順で、上から下、あふれたら右の列へ。
/// 年の無いモデルは右端の「年不明」の列に置く。モデルの無い系統の行は出さない。
pub fn layout(chart: &LineageChart, shown: &[bool], o: &LayoutOptions) -> LineageLayout {
    let rows_max = o.max_rows.max(1);
    let mut years: Vec<Option<u16>> = chart
        .papers
        .iter()
        .zip(shown)
        .filter(|(_, s)| **s)
        .map(|(p, _)| p.year)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    // 年の順。年不明（None）は最後
    years.sort_by_key(|y| (y.is_none(), *y));
    let lanes: Vec<&Lane> = chart
        .lanes
        .iter()
        .filter(|l| {
            chart
                .papers
                .iter()
                .zip(shown)
                .any(|(p, s)| *s && p.lane == l.id)
        })
        .collect();
    // 枠ごとのモデル（月・名前の順）
    let mut cells: HashMap<(usize, usize), Vec<usize>> = HashMap::new();
    for (i, p) in chart.papers.iter().enumerate() {
        if shown.get(i) != Some(&true) {
            continue;
        }
        let (Some(li), Some(ci)) = (
            lanes.iter().position(|l| l.id == p.lane),
            years.iter().position(|y| *y == p.year),
        ) else {
            continue;
        };
        cells.entry((li, ci)).or_default().push(i);
    }
    for v in cells.values_mut() {
        v.sort_by_key(|&i| {
            (
                chart.papers[i].month.unwrap_or(0),
                display_name(&chart.papers[i]),
            )
        });
    }
    let sub_cols = |n: usize| n.div_ceil(rows_max).max(1);
    let col_subs: Vec<usize> = (0..years.len())
        .map(|c| {
            (0..lanes.len())
                .map(|l| cells.get(&(l, c)).map_or(1, |v| sub_cols(v.len())))
                .max()
                .unwrap_or(1)
        })
        .collect();
    let lane_rows: Vec<usize> = (0..lanes.len())
        .map(|l| {
            (0..years.len())
                .map(|c| cells.get(&(l, c)).map_or(1, |v| v.len().min(rows_max)))
                .max()
                .unwrap_or(1)
        })
        .collect();
    let mut year_cols = Vec::new();
    let mut x = o.lane_label_w;
    for (c, y) in years.iter().enumerate() {
        let w = col_subs[c] as f32 * (o.node_w + o.gap_x) + o.gap_x;
        year_cols.push(YearColumn {
            label: y.map_or_else(|| UNKNOWN_YEAR_LABEL.to_string(), |y| y.to_string()),
            x,
            w,
        });
        x += w;
    }
    let width = x;
    let mut bands = Vec::new();
    let mut y = o.header_h;
    for (l, lane) in lanes.iter().enumerate() {
        let h = lane_rows[l] as f32 * (o.node_h + o.gap_y) + o.gap_y;
        bands.push(LaneBand {
            name: lane.name.clone(),
            y,
            h,
        });
        y += h;
    }
    let height = y;
    let mut nodes = Vec::new();
    let mut keys: Vec<_> = cells.keys().copied().collect();
    keys.sort_unstable();
    for (l, c) in keys {
        for (k, &i) in cells[&(l, c)].iter().enumerate() {
            let (sub, row) = (k / rows_max, k % rows_max);
            nodes.push(NodeBox {
                index: i,
                x: year_cols[c].x + o.gap_x + sub as f32 * (o.node_w + o.gap_x),
                y: bands[l].y + o.gap_y + row as f32 * (o.node_h + o.gap_y),
                w: o.node_w,
                h: o.node_h,
            });
        }
    }
    LineageLayout {
        nodes,
        lanes: bands,
        years: year_cols,
        width,
        height,
    }
}

/// 関係の線の 3 次ベジェ曲線の 4 点（始点・制御点 2 つ・終点）。
/// 後の列へは右端から左端へ、同じ列・前の列へは縦（下か上）に出す。
pub fn edge_curve(a: &NodeBox, b: &NodeBox) -> [(f32, f32); 4] {
    if b.x >= a.x + a.w {
        let (x1, y1) = (a.x + a.w, a.y + a.h / 2.0);
        let (x2, y2) = (b.x, b.y + b.h / 2.0);
        let dx = ((x2 - x1) / 2.0).max(18.0);
        [(x1, y1), (x1 + dx, y1), (x2 - dx, y2), (x2, y2)]
    } else if b.y >= a.y {
        let (x1, y1) = (a.x + a.w / 2.0, a.y + a.h);
        let (x2, y2) = (b.x + b.w / 2.0, b.y);
        let dy = ((y2 - y1) / 2.0).max(12.0);
        [(x1, y1), (x1, y1 + dy), (x2, y2 - dy), (x2, y2)]
    } else {
        let (x1, y1) = (a.x + a.w / 2.0, a.y);
        let (x2, y2) = (b.x + b.w / 2.0, b.y + b.h);
        let dy = ((y1 - y2) / 2.0).max(12.0);
        [(x1, y1), (x1, y1 - dy), (x2, y2 + dy), (x2, y2)]
    }
}

/// XML・SVG の文字を逃がす。
/// 曲線の `t`（0〜1）の点。
fn curve_point(c: &[(f32, f32); 4], t: f32) -> (f32, f32) {
    let u = 1.0 - t;
    let w = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
    let sum = |f: fn(&(f32, f32)) -> f32| c.iter().zip(w).map(|(p, w)| f(p) * w).sum::<f32>();
    (sum(|p| p.0), sum(|p| p.1))
}

/// 関係の線。ふつうの線がほかの箱の後ろを通るときは、上か下へよける
/// （箱の後ろを通ると、その箱から出ている線に見える）。
pub fn edge_path(lay: &LineageLayout, a: &NodeBox, b: &NodeBox) -> [(f32, f32); 4] {
    const MARGIN: f32 = 1.5;
    let hits = |c: &[(f32, f32); 4]| {
        let points: Vec<(f32, f32)> = (1..48).map(|i| curve_point(c, i as f32 / 48.0)).collect();
        lay.nodes
            .iter()
            .filter(|n| {
                let ends = n.index == a.index || n.index == b.index;
                let inside = |(x, y): &(f32, f32)| {
                    *x > n.x - MARGIN
                        && *x < n.x + n.w + MARGIN
                        && *y > n.y - MARGIN
                        && *y < n.y + n.h + MARGIN
                };
                !ends && points.iter().any(inside)
            })
            .count()
    };
    let direct = edge_curve(a, b);
    let mut best = (hits(&direct), direct);
    let (ax, bx) = (a.x + a.w / 2.0, b.x + b.w / 2.0);
    let mut others = Vec::new();
    // 箱の上か下から出て、相手の横へ入る
    if b.x >= a.x + a.w {
        let y2 = b.y + b.h / 2.0;
        let y1 = if b.y >= a.y { a.y + a.h } else { a.y };
        others.push([(ax, y1), (ax, y2), (ax + (b.x - ax) * 0.3, y2), (b.x, y2)]);
    }
    for k in [1.0, 1.8, 2.8, 4.0] {
        let up = a.y.min(b.y) - k * a.h;
        let down = (a.y + a.h).max(b.y + b.h) + k * a.h;
        others.push([(ax, a.y), (ax, up), (bx, up), (bx, b.y)]);
        others.push([(ax, a.y + a.h), (ax, down), (bx, down), (bx, b.y + b.h)]);
    }
    for c in others {
        if best.0 == 0 {
            break;
        }
        let n = hits(&c);
        if n < best.0 {
            best = (n, c);
        }
    }
    best.1
}

pub fn escape_xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if c.is_control() && c != '\n' && c != '\t' => {}
            c => out.push(c),
        }
    }
    out
}

/// 選んだモデルと、その祖先・子孫（強調する）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Highlight {
    pub selected: Option<usize>,
    pub ancestors: Vec<bool>,
    pub descendants: Vec<bool>,
}

impl Highlight {
    pub fn new(chart: &LineageChart, selected: Option<usize>, show_inferred: bool) -> Self {
        match selected {
            Some(s) if s < chart.papers.len() => {
                let (ancestors, descendants) = relatives(chart, s, show_inferred);
                Self {
                    selected: Some(s),
                    ancestors,
                    descendants,
                }
            }
            _ => Self::default(),
        }
    }

    /// 強調の外（薄くする）か。何も選んでいなければ false
    pub fn dimmed(&self, i: usize) -> bool {
        self.selected.is_some_and(|s| {
            s != i
                && !self.ancestors.get(i).copied().unwrap_or(false)
                && !self.descendants.get(i).copied().unwrap_or(false)
        })
    }
}

/// 系統の色（行ごとに順に回す。SVG と画面で同じ）。
pub fn lane_rgb(lane_index: usize) -> (u8, u8, u8) {
    const COLORS: [(u8, u8, u8); 8] = [
        (38, 110, 100),
        (40, 90, 160),
        (150, 60, 50),
        (110, 70, 160),
        (160, 110, 30),
        (60, 120, 60),
        (170, 60, 120),
        (80, 80, 80),
    ];
    COLORS[lane_index % COLORS.len()]
}

/// 今の図を SVG にする（保存用。明るい配色）。
pub fn to_svg(
    chart: &LineageChart,
    lay: &LineageLayout,
    links: &[usize],
    hl: &Highlight,
    full_titles: bool,
) -> String {
    let lone = unlinked(chart);
    let index = index_by_id(chart);
    let lane_of = |i: usize| {
        chart
            .lanes
            .iter()
            .position(|l| l.id == chart.papers[i].lane)
            .unwrap_or(0)
    };
    let mut s = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\" font-family=\"sans-serif\">\n<title>{t}</title>\n<rect width=\"{w}\" height=\"{h}\" fill=\"#ffffff\"/>\n",
        w = lay.width.ceil(),
        h = lay.height.ceil(),
        t = escape_xml(&chart.title),
    );
    for (k, band) in lay.lanes.iter().enumerate() {
        if k % 2 == 1 {
            s.push_str(&format!(
                "<rect x=\"0\" y=\"{}\" width=\"{}\" height=\"{}\" fill=\"#f4f6f8\"/>\n",
                band.y, lay.width, band.h
            ));
        }
        s.push_str(&format!(
            "<text x=\"6\" y=\"{}\" font-size=\"11\" fill=\"#334\">{}</text>\n",
            band.y + 16.0,
            escape_xml(&band.name)
        ));
    }
    for col in &lay.years {
        s.push_str(&format!(
            "<line x1=\"{x}\" y1=\"0\" x2=\"{x}\" y2=\"{h}\" stroke=\"#dde\"/>\n<text x=\"{tx}\" y=\"18\" font-size=\"12\" fill=\"#445\" text-anchor=\"middle\">{l}</text>\n",
            x = col.x,
            h = lay.height,
            tx = col.x + col.w / 2.0,
            l = escape_xml(&col.label),
        ));
    }
    for &li in links {
        let l = &chart.links[li];
        let (Some(&a), Some(&b)) = (index.get(l.from.as_str()), index.get(l.to.as_str())) else {
            continue;
        };
        let (Some(na), Some(nb)) = (lay.node(a), lay.node(b)) else {
            continue;
        };
        let [p0, p1, p2, p3] = edge_path(lay, na, nb);
        let dash = match l.kind {
            LinkKind::Direct => "",
            LinkKind::Inferred => " stroke-dasharray=\"6 4\"",
            LinkKind::Reuse => " stroke-dasharray=\"2 3\"",
        };
        let opacity = if hl.dimmed(a) || hl.dimmed(b) {
            0.15
        } else {
            0.8
        };
        s.push_str(&format!(
            "<path d=\"M{} {} C{} {} {} {} {} {}\" fill=\"none\" stroke=\"#556\" stroke-width=\"1.2\" opacity=\"{opacity}\"{dash}/>\n",
            p0.0, p0.1, p1.0, p1.1, p2.0, p2.1, p3.0, p3.1
        ));
    }
    for n in &lay.nodes {
        let p = &chart.papers[n.index];
        let color = hex(lane_color(chart, lane_of(n.index)));
        let opacity = if hl.dimmed(n.index) { 0.25 } else { 1.0 };
        let dash = if lone.get(n.index) == Some(&true) {
            " stroke-dasharray=\"4 3\""
        } else {
            ""
        };
        let width = if hl.selected == Some(n.index) {
            3.0
        } else {
            1.6
        };
        let name = if full_titles {
            p.title.clone()
        } else {
            display_name(p)
        };
        let max = ((n.w / 7.0) as usize).max(4);
        s.push_str(&format!(
            "<g opacity=\"{opacity}\"><title>{full}</title><rect x=\"{x}\" y=\"{y}\" width=\"{w}\" height=\"{h}\" rx=\"5\" fill=\"#ffffff\" stroke=\"{color}\" stroke-width=\"{width}\"{dash}/><text x=\"{tx}\" y=\"{ty}\" font-size=\"10\" fill=\"#223\" text-anchor=\"middle\">{label}</text>{mark}</g>\n",
            full = escape_xml(&p.title),
            x = n.x,
            y = n.y,
            w = n.w,
            h = n.h,
            tx = n.x + n.w / 2.0,
            ty = n.y + n.h / 2.0 + 3.5,
            label = escape_xml(&crate::tree_image::clip_title(&name, max)),
            mark = mark_of(chart, p).map_or_else(String::new, |m| svg_mark(m, n.x + n.w, n.y)),
        ));
    }
    s.push_str("</svg>\n");
    s
}

/// 印を SVG にする（言葉は、重ねると出る説明に入れる）。
fn svg_mark(m: &Mark, x: f32, y: f32) -> String {
    let title = escape_xml(&m.name);
    let corners = m.shape.corners(x, y, 4.0);
    if corners.is_empty() {
        return format!(
            "<circle cx=\"{x}\" cy=\"{y}\" r=\"4\" fill=\"{}\"><title>{title}</title></circle>",
            m.color
        );
    }
    let points: Vec<String> = corners.iter().map(|(a, b)| format!("{a},{b}")).collect();
    format!(
        "<polygon points=\"{}\" fill=\"{}\"><title>{title}</title></polygon>",
        points.join(" "),
        m.color
    )
}

/// XML の書き方（画面の説明と、生成 AI へのプロンプトで同じものを使う）。
pub const SPEC: &str = r##"系統図の XML の書き方（Yomu の Sheaf の「グラフ」で読めます）:
- 根は <lineage title="系統図の題名">。<description> に説明を書けます
- <marks> の <mark id="英数字の ID" name="印の言葉" color="#2e8b57" shape="circle|square|triangle|diamond"/> が、論文に付ける印。
  言葉は調べるテーマに合わせて決めます（例: 量産ずみ・試作・計算だけ）。要らなければ書きません
- <lanes> の <lane id="英数字の ID" name="系統の名前" color="#28608f"/> が図の行（系統）。上から書いた順に並びます。color は省けます
- <papers> の <paper id="英数字の ID" short="省略名" lane="系統の ID" year="2024" month="6" mark="印の ID"> がモデル（論文）1 つ
  - short は図に出す短い名前（例: ViNT）。省略すると題名から作ります
  - mark は <marks> に書いた印の ID。確かめられないものには付けません
  - 子要素: <title>正式な題名</title>、<arxiv>2306.14846</arxiv>（arXiv の ID。あればアプリで開けます）、
    <url>https://…</url>、<authors>著者1; 著者2</authors>、<summary>概要（日本語で 2〜3 文）</summary>
- <links> の <link from="元の ID" to="後継・派生の ID" type="direct|inferred|reuse" note="根拠"/> が関係
  - direct: 直接の後継・基盤（実線）、inferred: 推定（同じグループ・設計が似ている。破線）、reuse: データ・手法の流用（点線）
  - 線の言葉を変えるときは <links direct="…" inferred="…" reuse="…"> と書きます
  - どの関係も無いモデルは「系統関係が未特定」として白抜きで出ます
- 文字の & < > は &amp; &lt; &gt; と書いてください。DTD（<!DOCTYPE>）は使えません"##;

/// XML のひな形。
pub const TEMPLATE_XML: &str = r##"<?xml version="1.0" encoding="UTF-8"?>
<lineage title="視覚ナビゲーション基盤モデルの系統図">
  <description>視覚ナビゲーションの基盤モデルの系譜</description>
  <marks>
    <mark id="real" name="実機で動作確認" color="#2e8b57" shape="circle"/>
    <mark id="sim" name="シミュレーションだけ" color="#d97706" shape="triangle"/>
  </marks>
  <lanes>
    <lane id="berkeley" name="Berkeley 視覚ナビ系"/>
    <lane id="other" name="その他の方式"/>
  </lanes>
  <papers>
    <paper id="gnm" short="GNM" lane="berkeley" year="2022" month="10" mark="real">
      <title>GNM: A General Navigation Model to Drive Any Robot</title>
      <arxiv>2210.03370</arxiv>
      <summary>複数のロボットのデータで学習した、汎用の視覚ナビゲーションモデル。</summary>
    </paper>
    <paper id="vint" short="ViNT" lane="berkeley" year="2023" month="6" mark="real">
      <title>ViNT: A Foundation Model for Visual Navigation</title>
      <arxiv>2306.14846</arxiv>
      <summary>GNM を発展させた Transformer の視覚ナビゲーション基盤モデル。</summary>
    </paper>
  </papers>
  <links>
    <link from="gnm" to="vint" type="direct" note="同じグループの後継"/>
  </links>
</lineage>
"##;

#[cfg(test)]
mod tests {
    use super::*;

    fn paper(id: &str, short: &str, lane: &str, year: Option<u16>) -> LineagePaper {
        LineagePaper {
            id: id.into(),
            short: short.into(),
            title: format!("{short}: A Model"),
            lane: lane.into(),
            year,
            ..Default::default()
        }
    }

    fn link(from: &str, to: &str, kind: LinkKind) -> LineageLink {
        LineageLink {
            from: from.into(),
            to: to.into(),
            kind,
            note: String::new(),
        }
    }

    fn sample() -> LineageChart {
        LineageChart {
            title: "系統図".into(),
            description: String::new(),
            lanes: vec![
                Lane {
                    id: "a".into(),
                    name: "A 系".into(),
                    ..Default::default()
                },
                Lane {
                    id: "b".into(),
                    name: "B 系".into(),
                    ..Default::default()
                },
            ],
            papers: vec![
                paper("gnm", "GNM", "a", Some(2022)),
                paper("vint", "ViNT", "a", Some(2023)),
                paper("nomad", "NoMaD", "a", Some(2023)),
                paper("navid", "NaVid", "b", Some(2024)),
                paper("lone", "Lone", "b", None),
            ],
            links: vec![
                link("gnm", "vint", LinkKind::Direct),
                link("vint", "nomad", LinkKind::Direct),
                link("vint", "navid", LinkKind::Inferred),
            ],
            ..Default::default()
        }
    }

    #[test]
    fn a_valid_chart_passes_and_is_normalized() {
        let mut c = sample();
        c.papers[0].short = "  GNM  ".into();
        c.papers[1].lane = String::new();
        c.papers[2].lane = "new_lane".into();
        c.links.push(link("gnm", "vint", LinkKind::Direct));
        let v = validate(c).unwrap();
        assert_eq!(v.papers[0].short, "GNM");
        // 系統を書かなければ「その他」、宣言していない系統は足す
        assert_eq!(v.papers[1].lane, DEFAULT_LANE);
        assert!(v.lanes.iter().any(|l| l.id == DEFAULT_LANE));
        assert!(
            v.lanes
                .iter()
                .any(|l| l.id == "new_lane" && l.name == "new_lane")
        );
        // 同じ関係は 1 本に
        assert_eq!(v.links.len(), 3);
    }

    #[test]
    fn broken_charts_list_every_problem_in_japanese() {
        let mut c = sample();
        c.title = " ".into();
        c.papers.push(paper("gnm", "GNM2", "a", Some(2022)));
        c.papers.push(paper("bad id!", "X", "a", Some(2022)));
        c.papers[0].year = Some(1800);
        c.papers[0].month = Some(13);
        c.papers[1].arxiv = "not-an-id".into();
        c.papers[2].url = "javascript:alert(1)".into();
        c.links.push(link("gnm", "missing", LinkKind::Direct));
        c.links.push(link("vint", "vint", LinkKind::Direct));
        let errors = validate(c).unwrap_err();
        let all = errors.join("\n");
        for needle in [
            "題名",
            "「gnm」が重なっています",
            "「bad id!」",
            "年（1800）",
            "月（13）",
            "arXiv",
            "url",
            "無いモデル",
            "自分自身",
        ] {
            assert!(all.contains(needle), "{needle} が無い: {all}");
        }
    }

    #[test]
    fn limits_are_enforced_and_errors_are_capped() {
        let mut c = sample();
        c.papers = (0..MAX_LINEAGE_PAPERS + 1)
            .map(|i| paper(&format!("p{i}"), "P", "a", Some(2020)))
            .collect();
        c.links.clear();
        let errors = validate(c).unwrap_err();
        assert!(errors[0].contains("600"));
        let mut c = sample();
        c.papers = (0..40)
            .map(|i| paper(&format!("p{i}"), "P", "a", Some(1)))
            .collect();
        c.links.clear();
        assert_eq!(validate(c).unwrap_err().len(), MAX_ERRORS);
        assert!(
            validate(LineageChart {
                title: "t".into(),
                ..Default::default()
            })
            .is_err()
        );
    }

    #[test]
    fn display_name_uses_short_then_the_title_head() {
        let mut p = paper("x", "", "a", None);
        p.title = "ViNT: A Foundation Model for Visual Navigation".into();
        assert_eq!(display_name(&p), "ViNT");
        p.short = "ViNT-2".into();
        assert_eq!(display_name(&p), "ViNT-2");
        p.short.clear();
        p.title = "Learning to Navigate with Very Long Titles".into();
        let name = display_name(&p);
        assert!(name.chars().count() <= AUTO_SHORT_CHARS + 1, "{name}");
        assert!(name.starts_with("Learning"));
    }

    #[test]
    fn unlinked_and_filters() {
        let c = sample();
        assert_eq!(unlinked(&c), vec![false, false, false, false, true]);
        let all = visible(&c, &LineageFilter::default());
        assert_eq!(all, vec![true; 5]);
        let f = LineageFilter {
            show_unlinked: false,
            ..Default::default()
        };
        assert_eq!(visible(&c, &f), vec![true, true, true, true, false]);
        let f = LineageFilter {
            lane: Some("b".into()),
            ..Default::default()
        };
        assert_eq!(visible(&c, &f), vec![false, false, false, true, true]);
        let mut c2 = c.clone();
        c2.papers[1].mark = "real".into();
        let f = LineageFilter {
            mark: Some("real".into()),
            ..Default::default()
        };
        assert_eq!(visible(&c2, &f), vec![false, true, false, false, false]);
        // 推定の関係は出すときだけ。片端が隠れた関係は出さない
        let shown = vec![true; 5];
        assert_eq!(visible_links(&c, &shown, true), vec![0, 1, 2]);
        assert_eq!(visible_links(&c, &shown, false), vec![0, 1]);
        let shown = vec![true, true, false, true, true];
        assert_eq!(visible_links(&c, &shown, true), vec![0, 2]);
    }

    #[test]
    fn relatives_follow_links_both_ways() {
        let c = sample();
        let (up, down) = relatives(&c, 1, true);
        assert_eq!(up, vec![true, false, false, false, false]);
        assert_eq!(down, vec![false, false, true, true, false]);
        let (_, down) = relatives(&c, 0, false);
        // 推定を出さないときは推定の先へは広げない
        assert_eq!(down, vec![false, true, true, false, false]);
        let hl = Highlight::new(&c, Some(2), true);
        assert!(!hl.dimmed(0) && !hl.dimmed(1) && !hl.dimmed(2));
        assert!(hl.dimmed(3) && hl.dimmed(4));
        assert!(!Highlight::new(&c, None, true).dimmed(3));
    }

    #[test]
    fn search_matches_short_title_and_authors() {
        let mut c = sample();
        c.papers[3].authors = vec!["Jiazhao Zhang".into()];
        assert_eq!(search(&c, "vint"), vec![1]);
        assert_eq!(search(&c, "zhang"), vec![3]);
        assert_eq!(search(&c, "a model navid"), vec![3]);
        assert!(search(&c, "  ").is_empty());
    }

    #[test]
    fn layout_puts_lanes_in_rows_and_years_in_columns() {
        let c = sample();
        let o = LayoutOptions::default();
        let lay = layout(&c, &[true; 5], &o);
        assert_eq!(
            lay.years
                .iter()
                .map(|y| y.label.as_str())
                .collect::<Vec<_>>(),
            vec!["2022", "2023", "2024", UNKNOWN_YEAR_LABEL]
        );
        assert_eq!(lay.lanes.len(), 2);
        assert_eq!(lay.nodes.len(), 5);
        let n = |i| *lay.node(i).unwrap();
        // 年が進むほど右、系統が違えば別の行
        assert!(n(0).x < n(1).x && n(1).x < n(3).x);
        assert!(n(3).y > n(0).y);
        // 同じ枠（A 系の 2023）は縦に並ぶ（月が同じなら名前の順: NoMaD が ViNT の上）
        assert_eq!(n(1).x, n(2).x);
        assert!(n(2).y < n(1).y);
        // ノードは重ならず、図の中に収まる
        for a in &lay.nodes {
            assert!(a.x + a.w <= lay.width && a.y + a.h <= lay.height);
            for b in &lay.nodes {
                if a.index != b.index {
                    let apart = a.x + a.w <= b.x
                        || b.x + b.w <= a.x
                        || a.y + a.h <= b.y
                        || b.y + b.h <= a.y;
                    assert!(apart, "{a:?} と {b:?} が重なる");
                }
            }
        }
        assert_eq!(lay.hit(n(3).x + 1.0, n(3).y + 1.0), Some(3));
        assert_eq!(lay.hit(0.0, 0.0), None);
    }

    #[test]
    fn crowded_cells_wrap_into_more_columns_and_hidden_lanes_disappear() {
        let mut c = sample();
        c.papers = (0..8)
            .map(|i| paper(&format!("p{i}"), &format!("P{i}"), "a", Some(2024)))
            .chain([paper("q", "Q", "b", Some(2024))])
            .collect();
        c.links.clear();
        let o = LayoutOptions {
            max_rows: 3,
            ..Default::default()
        };
        let lay = layout(&c, &[true; 9], &o);
        let xs: HashSet<i32> = lay.nodes[..8].iter().map(|n| n.x as i32).collect();
        assert_eq!(xs.len(), 3, "8 個を 3 段で並べると 3 列");
        let shown: Vec<bool> = (0..9).map(|i| i < 8).collect();
        assert_eq!(layout(&c, &shown, &o).lanes.len(), 1);
        assert_eq!(layout(&c, &[false; 9], &o).nodes.len(), 0);
    }

    #[test]
    fn edges_leave_the_right_side_for_later_columns() {
        let a = NodeBox {
            index: 0,
            x: 0.0,
            y: 0.0,
            w: 100.0,
            h: 20.0,
        };
        let b = NodeBox { x: 200.0, ..a };
        let [p0, _, _, p3] = edge_curve(&a, &b);
        assert_eq!(p0, (100.0, 10.0));
        assert_eq!(p3, (200.0, 10.0));
        let below = NodeBox { y: 50.0, ..a };
        let [p0, _, _, p3] = edge_curve(&a, &below);
        assert_eq!(p0, (50.0, 20.0));
        assert_eq!(p3, (50.0, 50.0));
        let [p0, _, _, p3] = edge_curve(&below, &a);
        assert_eq!(p0, (50.0, 50.0));
        assert_eq!(p3, (50.0, 20.0));
    }

    #[test]
    fn svg_escapes_text_and_draws_every_node_and_link() {
        let mut c = sample();
        c.title = "<script>&".into();
        c.papers[0].short = "A<B".into();
        let shown = vec![true; 5];
        let lay = layout(&c, &shown, &LayoutOptions::default());
        let links = visible_links(&c, &shown, true);
        let svg = to_svg(&c, &lay, &links, &Highlight::default(), false);
        assert!(svg.starts_with("<svg") && svg.trim_end().ends_with("</svg>"));
        assert!(!svg.contains("<script>"));
        assert!(svg.contains("&lt;script&gt;&amp;"));
        assert!(svg.contains("A&lt;B"));
        assert_eq!(svg.matches("<path").count(), 3);
        assert_eq!(svg.matches("<rect x=").count(), 5 + 1);
        // 推定は破線、未特定は破線の枠
        assert!(svg.contains("stroke-dasharray=\"6 4\""));
        assert!(svg.contains("stroke-dasharray=\"4 3\""));
    }

    #[test]
    fn kinds_parse_from_xml_words() {
        assert_eq!(LinkKind::parse("inferred"), Some(LinkKind::Inferred));
        assert_eq!(LinkKind::parse("reuse"), Some(LinkKind::Reuse));
        assert_eq!(LinkKind::parse("?"), None);
    }

    /// 線の上の点（端を除く）。
    fn on_curve(c: [(f32, f32); 4]) -> Vec<(f32, f32)> {
        (1..40).map(|i| curve_point(&c, i as f32 / 40.0)).collect()
    }

    #[test]
    fn a_link_does_not_run_behind_a_box_in_between() {
        let node = |index: usize, x: f32, y: f32| NodeBox {
            index,
            x,
            y,
            w: 100.0,
            h: 20.0,
        };
        // a と b のあいだに m がある。同じ行・1 つ下の行・上の行
        for by in [40.0, 100.0, 0.0] {
            let lay = LineageLayout {
                nodes: vec![node(0, 0.0, 40.0), node(1, 130.0, 40.0), node(2, 260.0, by)],
                width: 400.0,
                height: 160.0,
                ..Default::default()
            };
            let c = edge_path(&lay, &lay.nodes[0], &lay.nodes[2]);
            for (x, y) in on_curve(c) {
                assert!(!lay.nodes[1].contains(x, y), "{by}: ({x}, {y})");
            }
        }
        // 邪魔が無ければ、これまでと同じ線
        let lay = LineageLayout {
            nodes: vec![node(0, 0.0, 0.0), node(1, 130.0, 40.0)],
            ..Default::default()
        };
        assert_eq!(
            edge_path(&lay, &lay.nodes[0], &lay.nodes[1]),
            edge_curve(&lay.nodes[0], &lay.nodes[1])
        );
    }
}
