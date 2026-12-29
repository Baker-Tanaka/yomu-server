//! 系統図の印: 図ごとに、言葉・色・形を自由に決める（#129）。
//!
//! - 印（[`Mark`]）は図が持ち、論文は印の ID を 1 つ持つか、何も持たない
//! - 前の版の `evidence`（real・sim・unknown）は、読むときに同じ意味の印へ移す（unknown は印なし）
//! - 色は `#rrggbb` だけ（SVG・XML にそのまま書くため）

use serde::{Deserialize, Serialize};

use crate::lineage::{LineageChart, LineagePaper, LinkKind};

/// 1 つの系統図の印の数の上限
pub const MAX_MARKS: usize = 12;
/// 印・関係の言葉の長さの上限
pub const MAX_MARK_CHARS: usize = 40;

/// 色を書かなかった印に、順に割り当てる色（選ぶときの見本にも使う）
pub const MARK_COLORS: [(u8, u8, u8); 10] = [
    (46, 139, 87),
    (217, 119, 6),
    (37, 99, 190),
    (190, 50, 70),
    (125, 80, 170),
    (20, 130, 140),
    (160, 110, 30),
    (200, 70, 140),
    (90, 105, 125),
    (110, 130, 30),
];

/// 印の形（色だけに頼らずに見分けられるように）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MarkShape {
    #[default]
    Circle,
    Square,
    Triangle,
    Diamond,
}

impl MarkShape {
    pub const ALL: [MarkShape; 4] = [Self::Circle, Self::Square, Self::Triangle, Self::Diamond];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Circle => "circle",
            Self::Square => "square",
            Self::Triangle => "triangle",
            Self::Diamond => "diamond",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim().to_lowercase();
        if s.is_empty() {
            return Some(Self::default());
        }
        Self::ALL.into_iter().find(|x| x.as_str() == s)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Circle => "丸",
            Self::Square => "四角",
            Self::Triangle => "三角",
            Self::Diamond => "ひし形",
        }
    }

    /// 中心 (x, y)・大きさ r の角の位置（丸は空）。画面と SVG で同じ形にする。
    pub fn corners(self, x: f32, y: f32, r: f32) -> Vec<(f32, f32)> {
        match self {
            Self::Circle => Vec::new(),
            Self::Square => {
                let r = r * 0.9;
                vec![
                    (x - r, y - r),
                    (x + r, y - r),
                    (x + r, y + r),
                    (x - r, y + r),
                ]
            }
            Self::Triangle => {
                let r = r * 1.2;
                vec![(x, y - r), (x + r, y + r * 0.8), (x - r, y + r * 0.8)]
            }
            Self::Diamond => {
                let r = r * 1.25;
                vec![(x, y - r), (x + r, y), (x, y + r), (x - r, y)]
            }
        }
    }
}

/// 論文に付ける印 1 種類。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mark {
    pub id: String,
    pub name: String,
    /// `#rrggbb`（空なら順に割り当てる）
    #[serde(default)]
    pub color: String,
    #[serde(default)]
    pub shape: MarkShape,
}

/// 関係の線の言葉（空なら既定の言葉）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LinkNames {
    pub direct: String,
    pub inferred: String,
    pub reuse: String,
}

impl LinkNames {
    pub fn get(&self, kind: LinkKind) -> &str {
        match kind {
            LinkKind::Direct => &self.direct,
            LinkKind::Inferred => &self.inferred,
            LinkKind::Reuse => &self.reuse,
        }
    }

    pub fn get_mut(&mut self, kind: LinkKind) -> &mut String {
        match kind {
            LinkKind::Direct => &mut self.direct,
            LinkKind::Inferred => &mut self.inferred,
            LinkKind::Reuse => &mut self.reuse,
        }
    }
}

/// `#rrggbb` を読む（ほかの書き方は None）。
pub fn parse_color(s: &str) -> Option<(u8, u8, u8)> {
    let h = s.strip_prefix('#')?;
    if h.len() != 6 || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let at = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
    Some((at(0)?, at(2)?, at(4)?))
}

pub fn hex((r, g, b): (u8, u8, u8)) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// 色を整える（空はそのまま）。読めなければ、直し方の文。
pub(crate) fn clean_color(s: &str) -> Result<String, String> {
    let s = s.trim();
    if s.is_empty() {
        return Ok(String::new());
    }
    parse_color(s)
        .map(hex)
        .ok_or_else(|| format!("色「{s}」は #2e8b57 のように書いてください"))
}

/// まだ使っていない色（全部使っていれば、順に回す）。
pub fn next_color(marks: &[Mark]) -> String {
    MARK_COLORS
        .iter()
        .map(|c| hex(*c))
        .find(|c| marks.iter().all(|m| m.color != *c))
        .unwrap_or_else(|| hex(MARK_COLORS[marks.len() % MARK_COLORS.len()]))
}

/// 印を確かめて整える。誤りは `push` に渡す。
pub(crate) fn clean_marks(
    marks: Vec<Mark>,
    clean: impl Fn(&str) -> String,
    push: &mut impl FnMut(String),
) -> Vec<Mark> {
    if marks.len() > MAX_MARKS {
        push(format!("印は {MAX_MARKS} 種類までです"));
    }
    let mut out: Vec<Mark> = Vec::new();
    for m in marks {
        let (id, name) = (clean(&m.id), clean(&m.name));
        if id.is_empty() || id.chars().count() > crate::lineage::MAX_ID_CHARS {
            push("印の ID（mark の id）を短く書いてください".into());
            continue;
        }
        if out.iter().any(|x| x.id == id) {
            push(format!("印の ID「{id}」が重なっています"));
            continue;
        }
        if name.is_empty() {
            push("印の言葉を入れてください".into());
        } else if name.chars().count() > MAX_MARK_CHARS {
            push(format!("印の言葉は {MAX_MARK_CHARS} 文字までです"));
        }
        let color = clean_color(&m.color).unwrap_or_else(|e| {
            push(e);
            String::new()
        });
        out.push(Mark {
            id,
            name,
            color,
            shape: m.shape,
        });
    }
    for i in 0..out.len() {
        if out[i].color.is_empty() {
            out[i].color = next_color(&out);
        }
    }
    out
}

/// 論文の印の ID を決める。宣言していない言葉は、前の版の言葉なら移し、ほかは新しい印として足す。
pub(crate) fn resolve_mark(marks: &mut Vec<Mark>, word: String) -> String {
    if word.is_empty() || marks.iter().any(|m| m.id == word) {
        return word;
    }
    let (id, name) = match word.to_lowercase().as_str() {
        "unknown" | "未確認" => return String::new(),
        "real" | "実機" => ("real".to_string(), "実機で動作確認".to_string()),
        "sim" | "simulation" | "offline" | "シミュ" => {
            ("sim".to_string(), "シミュ・オフラインのみ".to_string())
        }
        _ => (
            word.chars().take(crate::lineage::MAX_ID_CHARS).collect(),
            word.chars().take(MAX_MARK_CHARS).collect(),
        ),
    };
    if marks.iter().any(|m| m.id == id) {
        return id;
    }
    if marks.len() >= MAX_MARKS {
        return String::new();
    }
    marks.push(Mark {
        id: id.clone(),
        name,
        color: next_color(marks),
        shape: MarkShape::default(),
    });
    id
}

/// この論文の印。
pub fn mark_of<'a>(chart: &'a LineageChart, p: &LineagePaper) -> Option<&'a Mark> {
    chart.marks.iter().find(|m| m.id == p.mark)
}

/// 印を 1 種類なくす（付いていた論文は、印なしになる）。
pub fn without_mark(chart: &LineageChart, id: &str) -> LineageChart {
    let mut c = chart.clone();
    c.marks.retain(|m| m.id != id);
    for p in c.papers.iter_mut().filter(|p| p.mark == id) {
        p.mark.clear();
    }
    c
}

/// 新しい印に使える ID。
pub fn new_mark_id(chart: &LineageChart) -> String {
    (1..)
        .map(|n| format!("m{n}"))
        .find(|id| chart.marks.iter().all(|m| m.id != *id))
        .unwrap_or_default()
}

/// 系統の色（選んでいなければ、行ごとに順に回す）。
pub fn lane_color(chart: &LineageChart, i: usize) -> (u8, u8, u8) {
    chart
        .lanes
        .get(i)
        .and_then(|l| parse_color(&l.color))
        .unwrap_or_else(|| crate::lineage::lane_rgb(i))
}

/// 関係の線の言葉。
pub fn link_name(chart: &LineageChart, kind: LinkKind) -> &str {
    match chart.link_names.get(kind) {
        "" => kind.label(),
        s => s,
    }
}

#[cfg(test)]
#[path = "lineage_marks_tests.rs"]
mod tests;
