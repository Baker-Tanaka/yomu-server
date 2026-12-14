//! 論文ライブラリの「引用グラフ」: 論文の参考文献（`GET /api/library/citations`）の型と、
//! 中心の論文から引用をたどったグラフの組み立て・配置。
//!
//! グラフは中心の論文を真ん中に置き、引用している論文をその周りに円く並べる。
//! 引用している論文の「引用を生成」を押すと、その論文の参考文献を取り出して、さらに外側へ広げる。
//! 同じ arXiv の論文は 1 つの点にまとめ、2 本目からの線は「ほかの論文からも引用されている」ことを表す。

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::normalize_whitespace;

/// 1 つの論文から取り出す参考文献の上限
pub const MAX_CITATIONS: usize = 300;
/// 参考文献 1 件の文字列の上限（文字数）
pub const MAX_CITATION_TEXT_CHARS: usize = 500;
/// グラフに出す点の上限（これを超えた分は出さない）
pub const MAX_GRAPH_NODES: usize = 1_500;

/// 参考文献の 1 件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CitedPaper {
    /// 論文の中の番号・略記（`[12]`、`Vaswani et al. (2017)` など。無ければ空）
    #[serde(default)]
    pub label: String,
    /// 題名（書式から確かに分かったときだけ）
    #[serde(default)]
    pub title: Option<String>,
    /// 版なしの arXiv ID（参考文献に書かれていたときだけ）
    #[serde(default)]
    pub arxiv_id: Option<String>,
    /// 参考文献の文字列（著者・題名・掲載先）
    #[serde(default)]
    pub text: String,
}

/// `GET /api/library/citations` のクエリ。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CitationsQuery {
    pub paper_id: String,
}

/// `GET /api/library/citations` の応答。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CitationsResponse {
    /// 版なしの arXiv ID
    pub paper_id: String,
    pub title: String,
    pub citations: Vec<CitedPaper>,
}

/// グラフの 1 点（論文）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphNode {
    /// 点を区別するキー（arXiv の論文は版なしの ID、ID の分からない参考文献は `<引用元のキー>#<番号>`）
    pub key: String,
    pub arxiv_id: Option<String>,
    /// 表示する題名（題名が分からなければ参考文献の文字列の頭）
    pub title: String,
    pub label: String,
    pub text: String,
    /// 中心からの段数（中心は 0）
    pub depth: usize,
}

/// 中心の論文から引用をたどったグラフ。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CitationGraph {
    pub nodes: Vec<GraphNode>,
    /// 引用の線（引用している論文 → 引用されている論文）。点をまとめた分の線も含む
    pub edges: Vec<(usize, usize)>,
    /// 配置に使う木（各点の、最初に見つけた引用先）
    pub children: Vec<Vec<usize>>,
    /// 点の上限で出さなかった参考文献があるか
    pub truncated: bool,
}

/// 表示用の題名の長さの上限（文字数）
const MAX_NODE_TITLE_CHARS: usize = 160;

/// 中心の論文 `root_id` から、参考文献を取り出し済みの論文（`expanded`）をたどってグラフを作る。
/// `root_title` は中心の論文の参考文献をまだ取り出していないときの題名。
pub fn build_graph(
    root_id: &str,
    root_title: &str,
    expanded: &HashMap<String, CitationsResponse>,
) -> CitationGraph {
    let root_title = expanded
        .get(root_id)
        .map(|r| r.title.as_str())
        .filter(|t| !t.is_empty())
        .unwrap_or(root_title);
    let mut g = CitationGraph {
        nodes: vec![GraphNode {
            key: root_id.to_string(),
            arxiv_id: Some(root_id.to_string()),
            title: if root_title.is_empty() {
                root_id.to_string()
            } else {
                root_title.to_string()
            },
            label: String::new(),
            text: String::new(),
            depth: 0,
        }],
        edges: Vec::new(),
        children: vec![Vec::new()],
        truncated: false,
    };
    let mut index: HashMap<String, usize> = HashMap::from([(root_id.to_string(), 0)]);
    let mut seen_edges: HashSet<(usize, usize)> = HashSet::new();
    // 幅優先でたどる（中心に近い論文の参考文献から並べる）
    let mut cursor = 0;
    while cursor < g.nodes.len() {
        let from = cursor;
        cursor += 1;
        let Some(cites) = g.nodes[from]
            .arxiv_id
            .as_deref()
            .and_then(|id| expanded.get(id))
        else {
            continue;
        };
        let from_key = g.nodes[from].key.clone();
        let depth = g.nodes[from].depth + 1;
        for (i, c) in cites.citations.iter().enumerate() {
            let key = c
                .arxiv_id
                .clone()
                .unwrap_or_else(|| format!("{from_key}#{i}"));
            if let Some(&to) = index.get(&key) {
                if to != from && seen_edges.insert((from, to)) {
                    g.edges.push((from, to));
                }
                continue;
            }
            if g.nodes.len() >= MAX_GRAPH_NODES {
                g.truncated = true;
                continue;
            }
            let to = g.nodes.len();
            g.nodes.push(GraphNode {
                key: key.clone(),
                arxiv_id: c.arxiv_id.clone(),
                title: node_title(c),
                label: c.label.clone(),
                text: c.text.clone(),
                depth,
            });
            g.children.push(Vec::new());
            g.children[from].push(to);
            g.edges.push((from, to));
            seen_edges.insert((from, to));
            index.insert(key, to);
        }
    }
    g
}

pub(crate) fn node_title(c: &CitedPaper) -> String {
    let t = c
        .title
        .as_deref()
        .filter(|t| !t.is_empty())
        .unwrap_or(&c.text);
    let t = if t.is_empty() {
        c.arxiv_id.as_deref().unwrap_or(&c.label)
    } else {
        t
    };
    t.chars().take(MAX_NODE_TITLE_CHARS).collect()
}

/// 配置の目安（論理ピクセル）
/// 隣り合う点の間隔の最小
const NODE_SPACING: f32 = 34.0;
/// 中心から 1 段目の円の半径の最小
const FIRST_RING: f32 = 170.0;
/// 段と段の間隔の最小
const RING_STEP: f32 = 150.0;
/// 段と段の間隔の最大（点の多い段でも、外へ広がりすぎないように）
const MAX_RING_STEP: f32 = 1_800.0;

/// 木（`children`、0 が中心）を、中心から外へ同心円に並べる（放射状の木の配置）。
///
/// 各点には、その下の末端の数に比例した角度の範囲を割り当て、子はその範囲の中に並べる。
/// 引用を広げた論文の下の点は、その論文の外側の扇の中に出る。
/// 各段の半径は、その段でいちばん狭い点の間隔が `NODE_SPACING` 以上になるように決める。
/// 戻り値は各点の (x, y)。中心は (0, 0)。
pub fn radial_layout(children: &[Vec<usize>]) -> Vec<(f32, f32)> {
    let n = children.len();
    let mut pos = vec![(0.0_f32, 0.0_f32); n];
    if n <= 1 {
        return pos;
    }
    // 木の順（親が先）と深さ
    let mut order = Vec::with_capacity(n);
    let mut depth = vec![usize::MAX; n];
    depth[0] = 0;
    order.push(0);
    let mut i = 0;
    while i < order.len() {
        let v = order[i];
        i += 1;
        for &c in &children[v] {
            if c < n && depth[c] == usize::MAX {
                depth[c] = depth[v] + 1;
                order.push(c);
            }
        }
    }
    // 末端の数（その下の点が広がる幅）
    let mut weight = vec![1.0_f32; n];
    for &v in order.iter().rev() {
        let w: f32 = children[v]
            .iter()
            .filter(|&&c| c < n && depth[c] == depth[v] + 1)
            .map(|&c| weight[c])
            .sum();
        if w > 0.0 {
            weight[v] = w;
        }
    }
    // 角度の範囲
    let tau = std::f32::consts::TAU;
    let mut span = vec![(0.0_f32, tau); n];
    for &v in &order {
        let kids: Vec<usize> = children[v]
            .iter()
            .copied()
            .filter(|&c| c < n && depth[c] == depth[v] + 1)
            .collect();
        let total: f32 = kids.iter().map(|&c| weight[c]).sum();
        if total <= 0.0 {
            continue;
        }
        let (a0, a1) = span[v];
        let mut a = a0;
        for c in kids {
            let w = (a1 - a0) * weight[c] / total;
            span[c] = (a, a + w);
            a += w;
        }
    }
    // 段ごとの半径
    let max_depth = order.iter().map(|&v| depth[v]).max().unwrap_or(0);
    let mut narrowest = vec![tau; max_depth + 1];
    for &v in &order {
        let (a0, a1) = span[v];
        let d = depth[v];
        narrowest[d] = narrowest[d].min((a1 - a0).max(1e-4));
    }
    let mut radius = vec![0.0_f32; max_depth + 1];
    for d in 1..=max_depth {
        let min = if d == 1 {
            FIRST_RING
        } else {
            radius[d - 1] + RING_STEP
        };
        let need = NODE_SPACING / narrowest[d];
        radius[d] = need.clamp(min, radius[d - 1] + MAX_RING_STEP.max(min - radius[d - 1]));
    }
    for &v in order.iter().skip(1) {
        let (a0, a1) = span[v];
        // 上（12 時）から時計回りに並べる
        let a = (a0 + a1) / 2.0 - std::f32::consts::FRAC_PI_2;
        let r = radius[depth[v]];
        pos[v] = (r * a.cos(), r * a.sin());
    }
    pos
}

/// 引用を広げたあとの初めの配置。`kept` にある点（キー → 位置）はその位置のまま、
/// 新しい点は木の親の外側に、少しずつ角度をずらして置く（力学モデルで落ち着かせる前の位置）。
/// `keys` は点ごとのキー（`children` と同じ番号）。
pub fn seed_layout(
    children: &[Vec<usize>],
    keys: &[&str],
    kept: &HashMap<&str, (f32, f32)>,
) -> Vec<(f32, f32)> {
    let n = children.len();
    let fallback = radial_layout(children);
    let mut pos: Vec<Option<(f32, f32)>> = (0..n)
        .map(|i| keys.get(i).and_then(|k| kept.get(k)).copied())
        .collect();
    if n > 0 {
        pos[0] = Some((0.0, 0.0));
    }
    // 木の順（親が先）に、置いていない子を親の外側へ
    let golden = std::f32::consts::PI * (3.0 - 5.0_f32.sqrt());
    let mut order = vec![0];
    let mut seen = vec![false; n];
    if n > 0 {
        seen[0] = true;
    }
    let mut i = 0;
    while i < order.len() {
        let v = order[i];
        i += 1;
        let (px, py) = pos[v].unwrap_or(fallback[v]);
        let base = if px == 0.0 && py == 0.0 {
            0.0
        } else {
            py.atan2(px)
        };
        let mut k = 0;
        for &c in &children[v] {
            if c >= n || seen[c] {
                continue;
            }
            seen[c] = true;
            order.push(c);
            if pos[c].is_none() {
                let a = base + (k as f32 - 0.5) * golden * 0.35;
                let r = 50.0 + 6.0 * (k as f32).sqrt();
                pos[c] = Some((px + r * a.cos(), py + r * a.sin()));
                k += 1;
            }
        }
    }
    pos.into_iter()
        .zip(fallback)
        .map(|(p, f)| p.unwrap_or(f))
        .collect()
}

/// 力学モデルの配置で、点どうしが押し合う距離の上限（これより離れた点は互いに押さない）
const FORCE_CUTOFF: f32 = 220.0;
/// 点どうしの押し合う強さ
const FORCE_CHARGE: f32 = 900.0;
/// 線でつながった点の、落ち着く距離
const FORCE_LINK: f32 = 70.0;
/// 中心へ引き寄せる強さ（ばらばらの塊が遠くへ流れないように）
const FORCE_GRAVITY: f32 = 0.012;
/// 1 回ごとの速度の減り方
const FORCE_VELOCITY_KEEP: f32 = 0.6;
/// 1 回ごとの「温度」の下がり方（約 300 回で止まる）
const FORCE_ALPHA_DECAY: f32 = 0.0228;
/// この温度を下回ったら止まる
const FORCE_ALPHA_MIN: f32 = 0.001;

/// 力学モデルの配置（Obsidian のグラフビューのように、線でつながった点は寄り、点どうしは離れる）。
///
/// 毎フレーム [`ForceLayout::step`] を数回呼び、動きながら落ち着いていく様子を見せる。
/// 「温度」（`alpha`）が下がると止まり、点を動かしたときは [`ForceLayout::reheat`] でまた動かす。
/// 中心の点（0 番）は原点に固定する。
#[derive(Debug, Clone, PartialEq)]
pub struct ForceLayout {
    pub pos: Vec<(f32, f32)>,
    vel: Vec<(f32, f32)>,
    edges: Vec<(usize, usize)>,
    /// 点ごとの線の数（線の強さを、線の多い点ほど弱くする）
    degree: Vec<usize>,
    pinned: Vec<bool>,
    alpha: f32,
}

impl ForceLayout {
    /// `pos` を初めの位置にする。`edges` の範囲外の番号は無視する。
    pub fn new(pos: Vec<(f32, f32)>, edges: &[(usize, usize)]) -> Self {
        let n = pos.len();
        let edges: Vec<(usize, usize)> = edges
            .iter()
            .copied()
            .filter(|&(a, b)| a < n && b < n && a != b)
            .collect();
        let mut degree = vec![0; n];
        for &(a, b) in &edges {
            degree[a] += 1;
            degree[b] += 1;
        }
        let mut pinned = vec![false; n];
        let mut pos = pos;
        if n > 0 {
            pinned[0] = true;
            pos[0] = (0.0, 0.0);
        }
        Self {
            vel: vec![(0.0, 0.0); n],
            pos,
            edges,
            degree,
            pinned,
            alpha: 1.0,
        }
    }

    /// 点ごとの線の数。
    pub fn degree(&self, i: usize) -> usize {
        self.degree.get(i).copied().unwrap_or(0)
    }

    /// 落ち着いて止まったか。
    pub fn settled(&self) -> bool {
        self.alpha < FORCE_ALPHA_MIN
    }

    /// また動かす（`alpha` は 0〜1。大きいほど大きく動く）。
    pub fn reheat(&mut self, alpha: f32) {
        self.alpha = self.alpha.max(alpha.clamp(0.0, 1.0));
    }

    /// 点を固定する・外す（指で持っている点）。中心は外さない。
    pub fn set_pinned(&mut self, i: usize, pinned: bool) {
        if i > 0 && i < self.pinned.len() {
            self.pinned[i] = pinned;
            self.vel[i] = (0.0, 0.0);
        }
    }

    /// 点を動かす（指で持っている点）。中心は動かさない。
    pub fn set_pos(&mut self, i: usize, p: (f32, f32)) {
        if i > 0 && i < self.pos.len() && p.0.is_finite() && p.1.is_finite() {
            self.pos[i] = p;
        }
    }

    /// 原点からいちばん遠い点までの距離。
    pub fn extent(&self) -> f32 {
        self.pos
            .iter()
            .map(|&(x, y)| (x * x + y * y).sqrt())
            .fold(0.0_f32, f32::max)
    }

    /// 1 回動かす。止まっていれば何もしない。
    pub fn step(&mut self) {
        if self.settled() {
            return;
        }
        let n = self.pos.len();
        let alpha = self.alpha;
        // 押し合い: 近くの点だけを、格子で探す
        let cell = |p: (f32, f32)| {
            (
                (p.0 / FORCE_CUTOFF).floor() as i32,
                (p.1 / FORCE_CUTOFF).floor() as i32,
            )
        };
        let mut grid: std::collections::HashMap<(i32, i32), Vec<usize>> =
            std::collections::HashMap::new();
        for (i, &p) in self.pos.iter().enumerate() {
            grid.entry(cell(p)).or_default().push(i);
        }
        let cutoff2 = FORCE_CUTOFF * FORCE_CUTOFF;
        for i in 0..n {
            let p = self.pos[i];
            let (cx, cy) = cell(p);
            let (mut fx, mut fy) = (0.0_f32, 0.0_f32);
            for gx in cx - 1..=cx + 1 {
                for gy in cy - 1..=cy + 1 {
                    let Some(list) = grid.get(&(gx, gy)) else {
                        continue;
                    };
                    for &j in list {
                        if j == i {
                            continue;
                        }
                        let q = self.pos[j];
                        let (mut dx, mut dy) = (p.0 - q.0, p.1 - q.1);
                        let mut d2 = dx * dx + dy * dy;
                        if d2 >= cutoff2 {
                            continue;
                        }
                        if d2 < 1e-6 {
                            // 同じ位置の点は、番号で決まる向きに少しずらす
                            let a = (i * 7 + j * 13) as f32;
                            (dx, dy) = (a.cos(), a.sin());
                            d2 = 1.0;
                        }
                        let d2 = d2.max(1.0);
                        fx += dx * FORCE_CHARGE / d2;
                        fy += dy * FORCE_CHARGE / d2;
                    }
                }
            }
            self.vel[i].0 += fx * alpha;
            self.vel[i].1 += fy * alpha;
        }
        // 線: 決まった長さに近づける
        for &(a, b) in &self.edges {
            let (pa, pb) = (self.pos[a], self.pos[b]);
            let (dx, dy) = (
                pb.0 + self.vel[b].0 - pa.0 - self.vel[a].0,
                pb.1 + self.vel[b].1 - pa.1 - self.vel[a].1,
            );
            let d = (dx * dx + dy * dy).sqrt().max(1e-3);
            let strength = 1.0 / self.degree[a].min(self.degree[b]).max(1) as f32;
            let l = (d - FORCE_LINK) / d * alpha * strength;
            let (mx, my) = (dx * l, dy * l);
            // 線の少ない側を大きく動かす
            let (da, db) = (self.degree[a] as f32, self.degree[b] as f32);
            let bias = da / (da + db).max(1.0);
            self.vel[b].0 -= mx * bias;
            self.vel[b].1 -= my * bias;
            self.vel[a].0 += mx * (1.0 - bias);
            self.vel[a].1 += my * (1.0 - bias);
        }
        for i in 0..n {
            if self.pinned[i] {
                self.vel[i] = (0.0, 0.0);
                continue;
            }
            let (x, y) = self.pos[i];
            let v = &mut self.vel[i];
            v.0 = (v.0 - x * FORCE_GRAVITY * alpha) * FORCE_VELOCITY_KEEP;
            v.1 = (v.1 - y * FORCE_GRAVITY * alpha) * FORCE_VELOCITY_KEEP;
            let (nx, ny) = (x + v.0, y + v.1);
            if nx.is_finite() && ny.is_finite() {
                self.pos[i] = (nx, ny);
            } else {
                *v = (0.0, 0.0);
            }
        }
        self.alpha -= self.alpha * FORCE_ALPHA_DECAY;
    }
}

/// 2 つの題名が同じ論文を指すか（大文字小文字・記号・空白の違いは無視する）。
/// 参考文献の題名で arXiv を検索したとき、結果が同じ論文かを確かめるのに使う。
pub fn same_title(a: &str, b: &str) -> bool {
    let norm = |s: &str| -> String {
        normalize_whitespace(s)
            .chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    };
    let (a, b) = (norm(a), norm(b));
    a.chars().count() >= 8 && a == b
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cite(id: Option<&str>, title: &str) -> CitedPaper {
        CitedPaper {
            label: String::new(),
            title: Some(title.into()),
            arxiv_id: id.map(Into::into),
            text: format!("A. Author. {title}. 2020."),
        }
    }

    fn resp(id: &str, cites: Vec<CitedPaper>) -> CitationsResponse {
        CitationsResponse {
            paper_id: id.into(),
            title: format!("Paper {id}"),
            citations: cites,
        }
    }

    #[test]
    fn graph_before_expanding_has_only_the_root() {
        let g = build_graph("2509.19480", "OmniVLA", &HashMap::new());
        assert_eq!(g.nodes.len(), 1);
        assert_eq!(g.nodes[0].title, "OmniVLA");
        assert!(g.edges.is_empty());
    }

    #[test]
    fn graph_expands_and_merges_shared_citations() {
        let mut ex = HashMap::new();
        ex.insert(
            "1111.00001".to_string(),
            resp(
                "1111.00001",
                vec![
                    cite(Some("2222.00002"), "Paper B title"),
                    cite(None, "A book without arXiv id"),
                    cite(Some("3333.00003"), "Paper C title"),
                ],
            ),
        );
        ex.insert(
            "2222.00002".to_string(),
            resp(
                "2222.00002",
                vec![
                    // C は中心からも引用されている → 同じ点にまとめて線だけ足す
                    cite(Some("3333.00003"), "Paper C title"),
                    cite(Some("4444.00004"), "Paper D title"),
                    // 中心を引用し返している
                    cite(Some("1111.00001"), "Root"),
                ],
            ),
        );
        let g = build_graph("1111.00001", "", &ex);
        let keys: Vec<&str> = g.nodes.iter().map(|n| n.key.as_str()).collect();
        assert_eq!(
            keys,
            vec![
                "1111.00001",
                "2222.00002",
                "1111.00001#1",
                "3333.00003",
                "4444.00004"
            ]
        );
        assert_eq!(g.nodes[0].title, "Paper 1111.00001");
        assert_eq!(g.nodes[4].depth, 2);
        assert_eq!(g.children[0], vec![1, 2, 3]);
        assert_eq!(g.children[1], vec![4]);
        assert!(g.edges.contains(&(1, 3)));
        assert!(g.edges.contains(&(1, 0)));
        assert_eq!(g.edges.len(), 6);
        assert!(!g.truncated);
    }

    #[test]
    fn graph_stops_at_the_node_limit() {
        let many: Vec<CitedPaper> = (0..MAX_GRAPH_NODES + 10)
            .map(|i| cite(None, &format!("Title number {i}")))
            .collect();
        let ex = HashMap::from([("1111.00001".to_string(), resp("1111.00001", many))]);
        let g = build_graph("1111.00001", "", &ex);
        assert_eq!(g.nodes.len(), MAX_GRAPH_NODES);
        assert!(g.truncated);
    }

    #[test]
    fn layout_puts_rings_around_the_center() {
        // 0 → 1..=4、1 → 5..=7
        let children = vec![
            vec![1, 2, 3, 4],
            vec![5, 6, 7],
            vec![],
            vec![],
            vec![],
            vec![],
            vec![],
            vec![],
        ];
        let pos = radial_layout(&children);
        assert_eq!(pos[0], (0.0, 0.0));
        let r = |i: usize| (pos[i].0.powi(2) + pos[i].1.powi(2)).sqrt();
        for i in 1..=4 {
            assert!((r(i) - r(1)).abs() < 0.01, "1 段目は同じ円の上");
            assert!(r(i) >= FIRST_RING - 0.01);
        }
        for i in 5..=7 {
            assert!(r(i) >= r(1) + RING_STEP - 0.01, "2 段目は外側");
            // 親（1）の近くに出る
            let d = ((pos[i].0 - pos[1].0).powi(2) + (pos[i].1 - pos[1].1).powi(2)).sqrt();
            assert!(d < r(i));
        }
        assert!(pos.iter().all(|(x, y)| x.is_finite() && y.is_finite()));
    }

    #[test]
    fn layout_spreads_many_nodes() {
        let n = 200;
        let mut children = vec![(1..n).collect::<Vec<_>>()];
        children.extend((1..n).map(|_| Vec::new()));
        let pos = radial_layout(&children);
        // 隣どうしが重ならない
        let d = ((pos[1].0 - pos[2].0).powi(2) + (pos[1].1 - pos[2].1).powi(2)).sqrt();
        assert!(d >= NODE_SPACING * 0.9, "{d}");
        assert_eq!(radial_layout(&[vec![]]), vec![(0.0, 0.0)]);
    }

    fn dist(a: (f32, f32), b: (f32, f32)) -> f32 {
        ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
    }

    fn settle(f: &mut ForceLayout) -> usize {
        let mut ticks = 0;
        while !f.settled() {
            f.step();
            ticks += 1;
            assert!(ticks < 2_000, "止まらない");
        }
        ticks
    }

    #[test]
    fn force_layout_settles_and_keeps_nodes_apart() {
        // 0 → 1..=60、1 → 61..=90、2 と 61 を結ぶ線
        let mut children = vec![(1..=60).collect::<Vec<_>>(), (61..=90).collect()];
        children.extend((2..=90).map(|_| Vec::new()));
        let mut edges: Vec<(usize, usize)> = children
            .iter()
            .enumerate()
            .flat_map(|(a, k)| k.iter().map(move |&b| (a, b)))
            .collect();
        edges.push((2, 61));
        let mut f = ForceLayout::new(radial_layout(&children), &edges);
        assert_eq!(f.degree(0), 60);
        assert_eq!(f.degree(61), 2);
        let ticks = settle(&mut f);
        assert!(ticks < 400, "{ticks}");
        assert_eq!(f.pos[0], (0.0, 0.0), "中心は動かない");
        assert!(f.pos.iter().all(|(x, y)| x.is_finite() && y.is_finite()));
        // 重ならない
        for i in 0..f.pos.len() {
            for j in i + 1..f.pos.len() {
                assert!(dist(f.pos[i], f.pos[j]) > 8.0, "{i} {j}");
            }
        }
        // 1 の子は、中心より 1 の近くにまとまる
        let near: usize = (61..=90)
            .filter(|&c| dist(f.pos[c], f.pos[1]) < dist(f.pos[c], f.pos[0]))
            .count();
        assert!(near >= 25, "{near}");
        // 止まったあとは動かない
        let before = f.pos.clone();
        f.step();
        assert_eq!(f.pos, before);
    }

    #[test]
    fn force_layout_handles_pins_and_odd_input() {
        // 同じ位置の点、範囲外の線
        let mut f = ForceLayout::new(vec![(5.0, 5.0), (1.0, 1.0), (1.0, 1.0)], &[(0, 1), (0, 9)]);
        assert_eq!(f.pos[0], (0.0, 0.0));
        f.set_pinned(1, true);
        f.set_pos(1, (40.0, 0.0));
        f.set_pos(0, (40.0, 0.0));
        f.set_pos(2, (f32::NAN, 0.0));
        settle(&mut f);
        assert_eq!(f.pos[0], (0.0, 0.0));
        assert_eq!(f.pos[1], (40.0, 0.0), "固定した点は動かない");
        assert!(dist(f.pos[2], f.pos[1]) > 1.0);
        f.reheat(0.5);
        assert!(!f.settled());
        let empty = ForceLayout::new(Vec::new(), &[]);
        assert_eq!(empty.extent(), 0.0);
    }

    #[test]
    fn seed_keeps_old_positions_and_places_new_near_parent() {
        // 0 → 1, 2、1 → 3, 4（1 と 2 は前からある点）
        let children = vec![vec![1, 2], vec![3, 4], vec![], vec![], vec![]];
        let keys = ["r", "a", "b", "c", "d"];
        let kept = HashMap::from([
            ("a", (300.0, 0.0)),
            ("b", (-100.0, 50.0)),
            ("r", (9.0, 9.0)),
        ]);
        let pos = seed_layout(&children, &keys, &kept);
        assert_eq!(pos[0], (0.0, 0.0), "中心は原点");
        assert_eq!(pos[1], (300.0, 0.0));
        assert_eq!(pos[2], (-100.0, 50.0));
        for c in [3, 4] {
            assert!(dist(pos[c], pos[1]) < 100.0, "親の近く");
            assert!(pos[c].0 > 300.0, "親の外側");
        }
        assert_ne!(pos[3], pos[4]);
        // 何も残っていなくても、すべての点が別々の位置に置かれる
        let fresh = seed_layout(&children, &keys, &HashMap::new());
        assert_eq!(fresh.len(), 5);
        for i in 0..5 {
            assert!(fresh[i].0.is_finite() && fresh[i].1.is_finite());
            for j in i + 1..5 {
                assert!(dist(fresh[i], fresh[j]) > 1.0, "{i} {j}");
            }
        }
        // キーが足りない・木から外れた点も位置を持つ
        assert_eq!(seed_layout(&[vec![], vec![]], &["r"], &kept).len(), 2);
    }

    #[test]
    fn titles_match_loosely() {
        assert!(same_title(
            "Attention is All you Need",
            "Attention Is All You Need."
        ));
        assert!(same_title(
            "BERT: Pre-training of deep",
            "BERT Pre-Training of Deep"
        ));
        assert!(!same_title(
            "Attention is all you need",
            "Attention is not all"
        ));
        assert!(!same_title("abc", "ABC"));
    }
}
