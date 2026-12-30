//! 論文グラフ（#81）の線・点・題名を描く。強調（濃さ・灰色）の計算は shared の `paper_graph::Emphasis`。

use eframe::egui::{self, Color32, Pos2, Stroke, Vec2};
use paper_reader_shared::citations::ForceLayout;
use paper_reader_shared::paper_graph::{EdgeKind, EdgeTone, Emphasis, NodeKind, PNode, PaperGraph};

use super::draw::{LabelCandidate, dashed, draw_labels, faded, node_style};
use super::{GraphState, LABEL_CHARS};
use crate::theme::Palette;

/// 1 フレームに描くもの。
pub(super) struct Scene<'a> {
    pub(super) painter: &'a egui::Painter,
    pub(super) p: &'a Palette,
    pub(super) g: &'a GraphState,
    pub(super) graph: &'a PaperGraph,
    pub(super) layout: &'a ForceLayout,
    /// 点の画面の位置
    pub(super) screen: &'a [Pos2],
    /// この外の点と線は描かない
    pub(super) visible: egui::Rect,
    pub(super) emphasis: Emphasis,
    /// 拡大率に応じた、ふつうの点の題名の濃さ
    pub(super) label_fade: f32,
}

/// 描く 1 点の見た目。
struct Dot<'a> {
    i: usize,
    node: &'a PNode,
    at: Pos2,
    r: f32,
    color: Color32,
    /// 薄くする強さ（0〜1）
    fade: f32,
    /// 引用を広げた点か
    expanded: bool,
    /// 引用を読み込み中か
    loading: bool,
}

impl Scene<'_> {
    /// 線を種類ごとに描く。浮かび上がらせた点の線はアクセント色で上に。
    pub(super) fn edges(&self) {
        let mut hot = Vec::new();
        for &(a, b, kind) in &self.graph.edges {
            if kind == EdgeKind::Hub {
                continue;
            }
            let (pa, pb) = (self.screen[a], self.screen[b]);
            if !self.visible.contains(pa) && !self.visible.contains(pb) {
                continue;
            }
            match self.emphasis.edge_tone(a, b) {
                EdgeTone::Hot => hot.push((pa, pb, kind)),
                tone => self.edge(pa, pb, kind, tone),
            }
        }
        for (pa, pb, kind) in hot {
            self.edge(pa, pb, kind, EdgeTone::Hot);
        }
    }

    fn edge(&self, pa: Pos2, pb: Pos2, kind: EdgeKind, tone: EdgeTone) {
        let stroke = edge_stroke(self.p, kind, tone);
        if kind == EdgeKind::Suggest {
            dashed(self.painter, pa, pb, stroke);
        } else {
            self.painter.line_segment([pa, pb], stroke);
        }
    }

    /// 点と題名を描く（浮かび上がらせる点は最後に描いて上に出す。題名は点をすべて描いてから、重ならないように置く）。
    pub(super) fn nodes(&self) {
        let mut labels: Vec<LabelCandidate> = Vec::new();
        let mut order: Vec<usize> = (1..self.graph.nodes.len()).collect();
        order.sort_by_key(|&i| (self.emphasis.lit[i], self.emphasis.is_focus(i)));
        for i in order {
            if !self.visible.contains(self.screen[i]) {
                continue;
            }
            let dot = self.dot(i);
            self.dot_body(&dot);
            self.dot_rings(&dot);
            labels.extend(self.label(&dot));
        }
        // 題名が、ほかの点に重ならないようにする
        let dots: Vec<(Pos2, f32)> = (1..self.graph.nodes.len())
            .filter(|&i| self.visible.contains(self.screen[i]))
            .map(|i| {
                let d = self.dot(i);
                (d.at, d.r)
            })
            .collect();
        draw_labels(self.painter, self.p, labels, &dots);
    }

    /// 点の見た目を決める。
    fn dot(&self, i: usize) -> Dot<'_> {
        let node = &self.graph.nodes[i];
        let id = node.arxiv_id.as_deref();
        let expanded = id.is_some_and(|id| self.g.expanded.contains_key(id));
        let (r, base) = node_style(
            self.p,
            &node.kind,
            expanded,
            id.is_some(),
            self.layout.degree(i),
        );
        let color = if self.emphasis.is_focus(i) {
            self.p.accent
        } else if self.emphasis.grayed(i) {
            self.p.weak
        } else {
            base
        };
        Dot {
            i,
            node,
            at: self.screen[i],
            r,
            color,
            fade: self.emphasis.dim(i),
            expanded,
            loading: id.is_some_and(|id| self.g.loading.contains(id)),
        }
    }

    /// 点の本体（種類ごとの形）。
    fn dot_body(&self, dot: &Dot) {
        let (painter, p) = (self.painter, self.p);
        let &Dot {
            at, r, color, fade, ..
        } = dot;
        if self.emphasis.is_focus(dot.i) {
            painter.circle_filled(at, r + 6.0, p.accent.gamma_multiply(0.18));
        }
        match dot.node.kind {
            NodeKind::Suggestion { .. } => {
                painter.circle_filled(at, r, faded(p.card, fade));
                painter.circle_stroke(at, r, Stroke::new(1.6, faded(color, fade)));
            }
            NodeKind::Seed => {
                painter.circle_filled(at, r, faded(color, fade));
                painter.circle_stroke(
                    at,
                    r + 2.5,
                    Stroke::new(1.2, faded(p.strong.gamma_multiply(0.6), fade)),
                );
            }
            _ => {
                painter.circle_filled(at, r, faded(color, fade));
            }
        }
    }

    /// 点のまわりの輪（保存した論文・選んだ点・読み込み中・最後に選んだ点）。
    fn dot_rings(&self, dot: &Dot) {
        let (painter, p) = (self.painter, self.p);
        let &Dot { i, at, r, fade, .. } = dot;
        let selected = self.emphasis.selected == Some(i);
        if dot.node.kind == NodeKind::Tree {
            let ring = if self.emphasis.grayed(i) {
                p.weak
            } else {
                p.ok
            };
            painter.circle_stroke(at, r + 2.0, Stroke::new(1.8, faded(ring, fade)));
        }
        if self.emphasis.picked.contains(&i) && !selected {
            painter.circle_stroke(at, r + 4.5, Stroke::new(1.6, p.accent));
        }
        if dot.loading {
            let t = painter.ctx().input(|inp| inp.time) as f32;
            let pulse = 3.0 + 2.0 * (t * 4.0).sin().abs();
            painter.circle_stroke(
                at,
                r + pulse,
                Stroke::new(1.5, p.accent.gamma_multiply(0.6)),
            );
        }
        if selected {
            painter.circle_stroke(at, r + 4.5, Stroke::new(2.0, p.strong));
        }
    }

    /// 点の題名（見えないほど薄ければ None）。
    fn label(&self, dot: &Dot) -> Option<LabelCandidate> {
        let (p, e, i) = (self.p, &self.emphasis, dot.i);
        let main = matches!(dot.node.kind, NodeKind::Tree | NodeKind::Seed);
        let alpha = e.label_alpha(i, main || dot.expanded, dot.fade, self.label_fade);
        if alpha <= 0.02 {
            return None;
        }
        let (focused, selected) = (e.is_focus(i), e.selected == Some(i));
        let strong = main || focused || selected;
        Some(LabelCandidate {
            // 大事な順: 触れている点 > 選んだ点 > 保存・加えた論文 > 広げた点 > つながる点 > つながりの多い点
            priority: (
                focused,
                selected,
                main,
                dot.expanded,
                e.lit[i],
                self.layout.degree(i),
            ),
            at: dot.at + Vec2::new(0.0, dot.r + 4.0),
            text: label_text(&dot.node.title, dot.loading),
            size: if main { 12.5 } else { 11.0 },
            color: (if strong { p.strong } else { p.text }).gamma_multiply(alpha),
            backdrop: alpha,
        })
    }
}

/// 線の太さと色。
fn edge_stroke(p: &Palette, kind: EdgeKind, tone: EdgeTone) -> Stroke {
    match (tone, kind) {
        (EdgeTone::Hot, EdgeKind::Tree) => Stroke::new(2.6, p.accent.gamma_multiply(0.9)),
        (EdgeTone::Hot, _) => Stroke::new(1.6, p.accent.gamma_multiply(0.9)),
        (EdgeTone::Gray(fade), _) => Stroke::new(1.0, faded(p.weak.gamma_multiply(0.5), fade)),
        (EdgeTone::Plain(fade), EdgeKind::Tree) => {
            Stroke::new(2.2, faded(p.ok.gamma_multiply(0.85), fade))
        }
        (EdgeTone::Plain(fade), EdgeKind::Cite) => {
            Stroke::new(0.9, faded(p.weak.gamma_multiply(0.45), fade))
        }
        (EdgeTone::Plain(fade), EdgeKind::Suggest) => {
            Stroke::new(1.2, faded(p.accent.gamma_multiply(0.6), fade))
        }
        // ハブとの線は描かない
        (EdgeTone::Plain(_), EdgeKind::Hub) => Stroke::NONE,
    }
}

/// 点の横に出す題名（長ければ切る）。
fn label_text(title: &str, loading: bool) -> String {
    let mut label: String = title.chars().take(LABEL_CHARS).collect();
    if title.chars().count() > LABEL_CHARS {
        label.push('…');
    }
    if loading {
        label.push_str("（読み込み中）");
    }
    label
}
