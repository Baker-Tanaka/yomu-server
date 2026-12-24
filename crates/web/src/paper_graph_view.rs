//! 論文ライブラリの「\u{EB58} 論文グラフ」（#81）: 論文ツリー（保存した親子）と引用グラフと自動サーチ論文を、1 枚のグラフにまとめる。
//!
//! - 線は 3 種類: 保存した親子（太い緑）・引用（細い灰）・自動サーチ（点線）。組み立ては shared の `paper_graph`
//! - 点は 4 種類: 保存した論文（緑の輪）・加えた論文（読んでいる論文など）・自動サーチ論文（白抜き）・参考文献にだけ出る論文
//! - 配置は力学モデル（つながった点は寄り、点どうしは離れる）で、動きながら落ち着く。見えないハブ（0 番）を原点に置く
//! - 点に触れるとつながる点を浮かび上がらせ、ほかを薄くする。「◎ 選ぶ」（#78）で選んだ論文の枝のほかも薄くする
//! - 点をタップして選ぶと、下にその論文のカード（読む・選ぶ・自動サーチ・親を変える・外す・調査・引用を広げる）を出す
//! - ホイール・ピンチで指の位置を中心に拡大縮小し、空いた所のドラッグで動かす。右下の ＋ − ⛶ でも操作できる
//! - 「🖼 PNG で保存」で今の配置を画像にする（#78）
//! - 点を押すとその点を選び、ほかを灰色にする。Shift／⌘＋クリックか「☑ 複数選ぶ」で何本でも選べ、
//!   「🖼 選んだ論文を PNG」で選んだ点とそのあいだの線だけを画像にする（#90）
//!
//! 参考文献は本文の HTML から取り出すだけで、LLM は使わない。引用の広がりと加えた論文はこの画面の中だけで持ち、保存しない。

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};

use eframe::egui::{self, Align2, Color32, FontId, Pos2, RichText, Sense, Stroke, Vec2};
use paper_reader_shared::citations::{
    CitationsResponse, ForceLayout, radial_layout, same_title, seed_layout,
};
use paper_reader_shared::library::{AutoSuggestion, LibraryNode, arxiv_base_id};
use paper_reader_shared::paper_graph::{
    EdgeKind, NodeKind, PaperGraph, build_paper_graph, toggle_pick,
};
use paper_reader_shared::{SearchSort, title_search_query};

use crate::library_view::Action;
use crate::state::SharedRef;
use crate::theme::{self, Palette};

mod detail;
mod draw;
pub use detail::{details, save_png};
use draw::{LabelCandidate, dashed, draw_labels, faded, fit_view, node_style, zoom_controls};

/// 点を選べる距離（画面の px）
const HIT_RADIUS: f32 = 14.0;
const MIN_ZOOM: f32 = 0.08;
const MAX_ZOOM: f32 = 4.0;
/// 拡大するにつれて、この範囲ですべての点の題名を浮かび上がらせる
const LABEL_FADE_FROM: f32 = 0.7;
const LABEL_ZOOM: f32 = 1.1;
/// 1 フレームで進める配置の計算の回数（点が多いときは 1 回）
const TICKS_PER_FRAME: usize = 3;
const TICKS_MANY_NODES: usize = 400;
/// 点の横に出す題名の長さ（文字数）
const LABEL_CHARS: usize = 26;
/// 右下の操作ボタン（＋ − ⤢）の 1 つの大きさと、ボタン 1 回の拡大率
const CONTROL_SIZE: f32 = 28.0;
const CONTROL_ZOOM_STEP: f32 = 1.3;
/// 「◎ 選ぶ」で枝の外を薄くする強さ（0〜1）
const FOCUS_DIM: f32 = 0.8;
/// 選んだ点（#90）のほかを灰色にするときの薄さ（0〜1）
const PICK_DIM: f32 = 0.7;

#[derive(Default)]
pub struct GraphState {
    /// ツリーに無くても出す論文（版なしの arXiv ID, 題名）。読んでいる論文・引用から加えた論文
    seeds: Vec<(String, String)>,
    /// 参考文献を取り出した論文
    expanded: HashMap<String, CitationsResponse>,
    loading: HashSet<String>,
    /// 論文ごと・点ごとの失敗（キーは arXiv ID か点のキー）
    errors: HashMap<String, String>,
    /// 題名で arXiv を探している点
    resolving: HashSet<String>,
    /// 選んでいる点のキー（下のカードに出す。いちばん最後に押した点）
    selected: Option<String>,
    /// 選んだ点のキー（#90。ほかを灰色にし、PNG にできる）。押した順
    picks: Vec<String>,
    /// 押すたびに選ぶ点を足す（Shift／⌘ を押さなくても複数選べる。スマホ向け）
    multi: bool,
    /// 組み立てたグラフと配置（`rev` か論文ツリーが変わったら作り直す）
    built: Option<Built>,
    rev: u64,
    pan: Vec2,
    zoom: f32,
    /// 全体が収まるように表示を合わせ続ける（配置が動いているあいだも追う。利用者が動かしたらやめる）
    fit: bool,
    /// 指で動かしている点
    dragging: Option<usize>,
    /// 読んでいる論文を加えるかを一度決めたか
    initialized: bool,
}

struct Built {
    rev: u64,
    /// 論文ツリーと自動サーチ論文の指紋（変わったら作り直す）
    sig: u64,
    graph: PaperGraph,
    /// 力学モデルの配置（描くたびに少しずつ落ち着かせる）
    layout: ForceLayout,
    /// 点ごとのつながっている点（ホバー・選択で周りを浮かび上がらせる）
    neighbors: Vec<Vec<usize>>,
}

/// 論文ツリーと自動サーチ論文の指紋。
fn fingerprint(tree: &[LibraryNode], suggestions: &[AutoSuggestion]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for n in tree {
        (&n.paper_id, &n.parent_id, &n.title).hash(&mut h);
    }
    for sg in suggestions {
        (&sg.parent_id, &sg.item.id, &sg.item.title).hash(&mut h);
    }
    h.finish()
}

impl GraphState {
    fn ensure_built(&mut self, tree: &[LibraryNode], suggestions: &[AutoSuggestion]) {
        let sig = fingerprint(tree, suggestions);
        if self
            .built
            .as_ref()
            .is_some_and(|b| b.rev == self.rev && b.sig == sig)
        {
            return;
        }
        let graph = build_paper_graph(tree, suggestions, &self.seeds, &self.expanded);
        let pos = seed_positions(&graph, self.built.as_ref());
        let layout = ForceLayout::new(pos, &graph.layout_edges());
        let neighbors = graph.neighbors();
        self.dragging = None;
        self.built = Some(Built {
            rev: self.rev,
            sig,
            graph,
            layout,
            neighbors,
        });
    }

    /// 見ている範囲（全体を合わせる・指で動かす）を初めに戻す。
    fn reset_view(&mut self) {
        self.pan = Vec2::ZERO;
        self.fit = true;
        self.dragging = None;
    }

    fn changed(&mut self) {
        self.rev += 1;
    }

    /// ツリーを切り替えたとき: 選んだ点・加えた論文・広げた引用を捨てて、作り直す（#100）。
    pub(crate) fn reset(&mut self) {
        self.seeds.clear();
        self.expanded.clear();
        self.selected = None;
        self.picks.clear();
        self.built = None;
        self.fit = true;
        self.initialized = true;
        self.changed();
    }
}

/// 論文をグラフに出して選ぶ（ツリーに無ければ加える）。`expand_citations` なら参考文献も広げる。
pub fn show_paper(
    this: &SharedRef,
    ctx: &egui::Context,
    id: &str,
    title: &str,
    expand_citations: bool,
) {
    let Some(id) = arxiv_base_id(id).map(str::to_string) else {
        return;
    };
    {
        let mut s = this.borrow_mut();
        let in_tree = s.library.nodes.iter().any(|n| n.paper_id == id);
        let g = &mut s.library.graph;
        g.initialized = true;
        if !in_tree && !g.seeds.iter().any(|(sid, _)| *sid == id) {
            g.seeds.push((id.clone(), title.to_string()));
            g.changed();
        }
        g.selected = Some(id.clone());
        g.picks = vec![id.clone()];
        g.fit = true;
    }
    if expand_citations {
        expand(this, ctx, &id);
    }
    ctx.request_repaint();
}

/// 最初に開いたとき: 読んでいる arXiv の論文がツリーに無ければ加える（ツリーが空なら引用も広げる）。
fn init(this: &SharedRef, ctx: &egui::Context) {
    let (current, empty) = {
        let s = this.borrow();
        if s.library.graph.initialized || s.library.loading {
            return;
        }
        let current = s
            .paper_ref()
            .and_then(|(id, title)| arxiv_base_id(&id).map(|b| (b.to_string(), title)));
        (current, s.library.nodes.is_empty())
    };
    match current {
        Some((id, title)) => show_paper(this, ctx, &id, &title, empty),
        None => this.borrow_mut().library.graph.initialized = true,
    }
}

/// 加えた論文をグラフから外す（論文ツリーの論文は「外す」で）。
fn remove_seed(this: &SharedRef, id: &str) {
    let mut s = this.borrow_mut();
    let g = &mut s.library.graph;
    g.seeds.retain(|(sid, _)| sid != id);
    g.expanded.remove(id);
    if g.selected.as_deref() == Some(id) {
        g.selected = None;
    }
    g.picks.retain(|k| k != id);
    g.changed();
}

/// 論文を読み込み、参考文献をグラフに広げる。
fn expand(this: &SharedRef, ctx: &egui::Context, id: &str) {
    let id = id.to_string();
    {
        let mut s = this.borrow_mut();
        let g = &mut s.library.graph;
        if g.expanded.contains_key(&id) || !g.loading.insert(id.clone()) {
            return;
        }
        g.errors.remove(&id);
    }
    ctx.request_repaint();
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::fetch_citations(&id).await;
        {
            let mut s = this.borrow_mut();
            let g = &mut s.library.graph;
            g.loading.remove(&id);
            match result {
                Ok(r) if r.citations.is_empty() => {
                    g.errors.insert(
                        id.clone(),
                        "参考文献を見つけられませんでした（HTML 版に参考文献の一覧が無い論文です）"
                            .into(),
                    );
                }
                Ok(r) => {
                    g.expanded.insert(id.clone(), r);
                    g.changed();
                }
                Err(e) => {
                    g.errors.insert(id.clone(), e);
                }
            }
        }
        ctx.request_repaint();
    });
}

/// 広げた引用を畳む（取り出した結果は捨てる。もう一度開くときはサーバーのキャッシュから読む）。
fn collapse(this: &SharedRef, id: &str) {
    let mut s = this.borrow_mut();
    let g = &mut s.library.graph;
    if g.expanded.remove(id).is_some() {
        g.changed();
    }
}

/// arXiv ID の分からない参考文献を、題名で arXiv から探してつなぐ。
fn resolve(this: &SharedRef, ctx: &egui::Context, key: String, title: String) {
    // 点のキーは `<引用元の arXiv ID>#<番号>`
    let Some((parent, index)) = key
        .rsplit_once('#')
        .and_then(|(p, i)| Some((p.to_string(), i.parse::<usize>().ok()?)))
    else {
        return;
    };
    {
        let mut s = this.borrow_mut();
        let g = &mut s.library.graph;
        if !g.resolving.insert(key.clone()) {
            return;
        }
        g.errors.remove(&key);
    }
    ctx.request_repaint();
    let this = this.clone();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::fetch_search(
            &title_search_query(&title),
            0,
            SearchSort::Relevance,
            paper_reader_shared::SearchSource::Arxiv,
        )
        .await;
        {
            let mut s = this.borrow_mut();
            let g = &mut s.library.graph;
            g.resolving.remove(&key);
            match result {
                Ok(r) => match r.items.iter().find(|it| same_title(&it.title, &title)) {
                    Some(item) => {
                        let id = arxiv_base_id(&item.id).unwrap_or(&item.id).to_string();
                        if let Some(c) = g
                            .expanded
                            .get_mut(&parent)
                            .and_then(|r| r.citations.get_mut(index))
                        {
                            c.arxiv_id = Some(id.clone());
                            c.title = Some(item.title.clone());
                            g.selected = Some(id);
                            g.changed();
                        }
                    }
                    None => {
                        g.errors
                            .insert(key, "arXiv で同じ題名の論文が見つかりませんでした".into());
                    }
                },
                Err(e) => {
                    g.errors.insert(key, e);
                }
            }
        }
        ctx.request_repaint();
    });
}

/// 配置の初めの位置。前のグラフにあった点はその位置のまま、新しい点はその親の近くから動き出す。
fn seed_positions(graph: &PaperGraph, old: Option<&Built>) -> Vec<(f32, f32)> {
    let Some(old) = old else {
        return radial_layout(&graph.children);
    };
    let kept: HashMap<&str, (f32, f32)> = old
        .graph
        .nodes
        .iter()
        .zip(&old.layout.pos)
        .map(|(n, &p)| (n.key.as_str(), p))
        .collect();
    let keys: Vec<&str> = graph.nodes.iter().map(|n| n.key.as_str()).collect();
    seed_layout(&graph.children, &keys, &kept)
}

/// 「◎ 選ぶ」（#78）で選んだ論文の枝（ツリーの祖先・子孫と、グラフでつながる点）。選んでいなければ None。
fn focus_set(tree: &[LibraryNode], focus: Option<&str>, built: &Built) -> Option<HashSet<usize>> {
    let f = focus.filter(|f| tree.iter().any(|n| n.paper_id == *f))?;
    let branch = paper_reader_shared::tree_image::branch_of(tree, f);
    let mut set: HashSet<usize> = branch
        .iter()
        .filter_map(|k| built.graph.index_of(k))
        .collect();
    if let Some(i) = built.graph.index_of(f) {
        set.extend(built.neighbors[i].iter().copied());
    }
    Some(set)
}

// ───────────── 画面 ─────────────

/// グラフの上の行: 保存・コピー・全体を表示・読んでいる論文を加える、と「◎ 選ぶ」の帯と凡例。
pub fn header(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, actions: &mut Vec<Action>) {
    let ctx = ui.ctx().clone();
    init(this, &ctx);
    crate::tree_bar::bar(this, ui, p);
    let mut add_current: Option<(String, String)> = None;
    let mut fit = false;
    let mut multi = this.borrow().library.graph.multi;
    let mut clear_picks = false;
    {
        let s = this.borrow();
        let l = &s.library;
        ui.horizontal_wrapped(|ui| {
            if let Some((id, title)) = s
                .paper_ref()
                .and_then(|(id, t)| arxiv_base_id(&id).map(|b| (b.to_string(), t)))
                && !l.nodes.iter().any(|n| n.paper_id == id)
                && !l.graph.seeds.iter().any(|(sid, _)| *sid == id)
                && theme::subtle_button(ui, "＋ 読んでいる論文を出す")
                    .on_hover_text("読んでいる論文をグラフに出して選びます（保存はしません）")
                    .clicked()
            {
                add_current = Some((id, title));
            }
            if theme::subtle_button(ui, "全体を表示")
                .on_hover_text("グラフ全体が収まるように表示します")
                .clicked()
            {
                fit = true;
            }
            if !l.nodes.is_empty()
                && theme::subtle_button(ui, "\u{E2E2} コピー（Markdown）")
                    .on_hover_text(
                        "保存した論文の親子を、題名に arXiv のリンクを付けた入れ子のリストにしてコピーします",
                    )
                    .clicked()
            {
                actions.push(Action::CopyTree);
            }
            if theme::subtle_button(ui, "\u{E2CA} PNG で保存")
                .on_hover_text(
                    "今のグラフを画像（PNG）にして保存します。点を選んでいれば、ほかを薄くした図になります",
                )
                .clicked()
            {
                actions.push(Action::SaveGraphPng);
            }
            let picks = l
                .graph
                .built
                .as_ref()
                .map_or(0, |b| l.graph.picks.iter().filter(|k| b.graph.index_of(k).is_some()).count());
            if picks > 0
                && theme::subtle_button(ui, &format!("\u{E2CA} 選んだ {picks} 本を PNG"))
                    .on_hover_text("選んだ論文と、そのあいだの線だけを画像（PNG）にして保存します")
                    .clicked()
            {
                actions.push(Action::SavePickedPng);
            }
            if let Some((ok, m)) = &s.share_message {
                ui.label(
                    RichText::new(m)
                        .size(crate::theme::caption())
                        .color(if *ok { p.ok } else { p.error }),
                );
            }
        });
        if let Some(f) = l
            .focus
            .as_deref()
            .and_then(|f| l.nodes.iter().find(|n| n.paper_id == f))
        {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!(
                        "◎ 「{}」とその親・子・つながる論文のほかを薄くしています",
                        paper_reader_shared::tree_image::clip_title(&f.title, 40)
                    ))
                    .size(crate::theme::caption())
                    .color(p.accent),
                );
                if theme::subtle_button(ui, "✕ やめる").clicked() {
                    actions.push(Action::Focus(None));
                }
            });
        }
        pick_bar(ui, p, &l.graph, &mut multi, &mut clear_picks);
        legend(ui, p);
    }
    if let Some((id, title)) = add_current {
        show_paper(this, &ctx, &id, &title, false);
    }
    {
        let mut s = this.borrow_mut();
        let g = &mut s.library.graph;
        if fit {
            g.fit = true;
        }
        g.multi = multi;
        if clear_picks {
            g.picks.clear();
            g.selected = None;
        }
    }
}

/// 複数選び（#90）の切り替えと、選んでいる数・やめる。
fn pick_bar(ui: &mut egui::Ui, p: &Palette, g: &GraphState, multi: &mut bool, clear: &mut bool) {
    let count = g.built.as_ref().map_or(0, |b| {
        g.picks
            .iter()
            .filter(|k| b.graph.index_of(k).is_some())
            .count()
    });
    ui.horizontal_wrapped(|ui| {
        ui.toggle_value(
            multi,
            RichText::new("\u{E186} 複数選ぶ").size(crate::theme::caption()),
        )
        .on_hover_text(
            "オンにすると、点を押すたびに選ぶ論文を足します（もう一度押すと外します）。\
                 オフでも Shift／⌘＋クリックで足せます",
        );
        if count > 0 {
            ui.label(
                RichText::new(format!("{count} 本を選んでいます（ほかは灰色）"))
                    .size(crate::theme::caption())
                    .color(p.accent),
            );
            if theme::subtle_button(ui, "✕ 選ぶのをやめる").clicked() {
                *clear = true;
            }
        }
    });
}

/// 線と点の見方（凡例）。
fn legend(ui: &mut egui::Ui, p: &Palette) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        // 項目の中では折り返さず、項目の間で折り返す（「保存した論 文」のように切れないように）
        let item = |ui: &mut egui::Ui, mark: &str, color: Color32, text: &str| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                ui.label(
                    RichText::new(mark)
                        .size(crate::theme::caption())
                        .strong()
                        .color(color),
                );
                ui.add(
                    egui::Label::new(
                        RichText::new(text)
                            .size(crate::theme::caption())
                            .color(p.weak),
                    )
                    .wrap_mode(egui::TextWrapMode::Extend),
                );
            });
        };
        item(ui, "━", p.ok, "保存した親子");
        item(ui, "─", p.weak, "引用");
        item(ui, "┄", p.accent, "自動サーチ");
        item(ui, "◯", p.ok, "保存した論文");
    });
    // スマホはグラフを広く見せるため、操作の説明を省く（点を選ぶと下にカードが出る）
    if crate::dom::is_mobile() {
        return;
    }
    ui.label(
        RichText::new(
            "点を選ぶと、下にその論文の操作が出ます（「\u{EB58} 引用を広げる」で参考文献を外側に）。\
             点はつかんで動かせ、何もないところのドラッグで移動、ピンチ・Ctrl（⌘）＋ホイールか図の右下のボタンで拡大縮小。",
        )
        .size(crate::theme::caption())
        .color(p.weak),
    );
}

/// グラフを描き、移動・拡大縮小・選択を受け付ける。`wheel_zoom` が false なら、ホイールはページのスクロールに使う。
pub fn canvas(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, height: f32, wheel_zoom: bool) {
    let size = Vec2::new(ui.available_width(), height);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect(
        rect,
        egui::CornerRadius::same(12),
        p.card,
        Stroke::new(1.0, p.card_stroke),
        egui::StrokeKind::Inside,
    );

    let mut s = this.borrow_mut();
    let lib = &mut s.library;
    let (tree, suggestions, focus_id) = (&lib.nodes, &lib.suggestions, lib.focus.as_deref());
    let g = &mut lib.graph;
    g.ensure_built(tree, suggestions);
    let Some(built) = g.built.as_mut() else {
        return;
    };
    if built.graph.nodes.len() <= 1 {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            "まだ論文がありません。論文を読んで「＋ 読んでいる論文を出す」か、\n検索結果の「＋ 論文グラフに追加」で加えてください",
            FontId::proportional(crate::theme::body()),
            p.weak,
        );
        return;
    }
    let focus_nodes = focus_set(tree, focus_id, built);
    // 配置を少し進める（落ち着くまで描き直す）
    let ticks = if built.graph.nodes.len() > TICKS_MANY_NODES {
        1
    } else {
        TICKS_PER_FRAME
    };
    for _ in 0..ticks {
        built.layout.step();
    }
    let moving = !built.layout.settled();

    // 全体（見えないハブを除いた点の範囲）が収まるように合わせる（配置が動いているあいだは滑らかに追う）
    let (fit_zoom, fit_pan) = fit_view(rect, &built.layout.pos);
    if g.zoom <= 0.0 {
        g.zoom = fit_zoom;
        g.fit = true;
    }
    let mut easing = false;
    if g.fit {
        let dz = fit_zoom - g.zoom;
        let dp = fit_pan - g.pan;
        if dz.abs() > 1e-3 || dp.length() > 0.5 {
            g.zoom += dz * 0.25;
            g.pan += dp * 0.25;
            easing = true;
        } else {
            g.zoom = fit_zoom;
            g.pan = fit_pan;
        }
    }

    // 画面とグラフの座標（当たり判定は、前のフレームで見えていた位置で）
    let to_screen = |pan: Vec2, zoom: f32, pos: &[(f32, f32)]| -> Vec<Pos2> {
        let origin = rect.center() + pan;
        pos.iter()
            .map(|&(x, y)| origin + Vec2::new(x, y) * zoom)
            .collect()
    };
    let origin = rect.center() + g.pan;
    let zoom = g.zoom;
    let hit = to_screen(g.pan, zoom, &built.layout.pos);
    // 0 番（ハブ）は見えないので選ばない
    let nearest = |at: Pos2| -> Option<usize> {
        hit.iter()
            .enumerate()
            .skip(1)
            .map(|(i, s)| (i, s.distance(at)))
            .filter(|(_, d)| *d <= HIT_RADIUS)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    };

    // 点をつかんで動かす。点の無いところをドラッグしたら全体を動かす
    if response.drag_started() {
        g.dragging = response.interact_pointer_pos().and_then(nearest);
        if let Some(i) = g.dragging {
            built.layout.set_pinned(i, true);
            g.selected = Some(built.graph.nodes[i].key.clone());
            // 動かしている点に合わせて表示が縮まないように
            g.fit = false;
        }
    }
    if response.dragged() {
        match (g.dragging, response.interact_pointer_pos()) {
            (Some(i), Some(at)) => {
                let w = (at - origin) / zoom;
                built.layout.set_pos(i, (w.x, w.y));
                built.layout.reheat(0.3);
            }
            _ => {
                g.pan += response.drag_delta();
                g.fit = false;
            }
        }
    }
    if response.drag_stopped()
        && let Some(i) = g.dragging.take()
    {
        built.layout.set_pinned(i, false);
        built.layout.reheat(0.1);
    }
    // 拡大縮小（指の位置を中心に）
    if let Some(pointer) = response.hover_pos() {
        let (pinch, scroll) = ui.input(|i| (i.zoom_delta(), i.smooth_scroll_delta.y));
        let scroll = if wheel_zoom { scroll } else { 0.0 };
        let factor = pinch * (scroll / 400.0).exp();
        if (factor - 1.0).abs() > 1e-4 {
            let new_zoom = (g.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
            let world = (pointer - rect.center() - g.pan) / g.zoom;
            g.pan = pointer - rect.center() - world * new_zoom;
            g.zoom = new_zoom;
            g.fit = false;
        }
    }
    // 描くのは、このフレームの操作を反映した位置で
    let zoom = g.zoom;
    let screen = to_screen(g.pan, zoom, &built.layout.pos);

    let graph = &built.graph;
    let visible = rect.expand(40.0);
    let hovered = if g.dragging.is_some() {
        g.dragging
    } else {
        response.hover_pos().and_then(nearest)
    };
    if response.clicked() {
        // Shift／⌘＋クリックか「☑ 複数選ぶ」なら足す・外す。ふつうは選び直す（何もないところなら選ぶのをやめる）
        let additive = g.multi || ui.input(|i| i.modifiers.shift || i.modifiers.command);
        match response.interact_pointer_pos().and_then(nearest) {
            Some(i) => {
                let key = graph.nodes[i].key.clone();
                g.picks = if additive {
                    toggle_pick(&g.picks, &key)
                } else {
                    vec![key.clone()]
                };
                g.selected = Some(key);
            }
            None if !additive => {
                g.selected = None;
                g.picks.clear();
            }
            None => {}
        }
    }
    let selected = g.selected.as_ref().and_then(|k| graph.index_of(k));
    let picked: HashSet<usize> = g.picks.iter().filter_map(|k| graph.index_of(k)).collect();

    // ホバー（無ければ選んだ点）とつながる点を浮かび上がらせる。
    // ほかを薄くするのは触れている（ホバー・ドラッグ）あいだと、「◎ 選ぶ」で選んでいるとき
    let focus = hovered.or(selected);
    let mut lit = vec![false; graph.nodes.len()];
    if let Some(f) = focus {
        lit[f] = true;
        for &n in &built.neighbors[f] {
            lit[n] = true;
        }
    }
    let hover_dim = ui.ctx().animate_value_with_time(
        response.id.with("dim"),
        if hovered.is_some() { 1.0 } else { 0.0 },
        0.18,
    );
    // 選んだ点のほか（触れている点のまわりは除く）を灰色にする（#90）
    let grayed = |i: usize| -> bool {
        !picked.is_empty() && !picked.contains(&i) && !(lit[i] && hovered.is_some())
    };
    let dim_of = |i: usize| -> f32 {
        if lit[i] && hovered.is_some() {
            return 0.0;
        }
        let branch = match &focus_nodes {
            Some(set) if !set.contains(&i) => FOCUS_DIM,
            _ => 0.0,
        };
        let pick = if grayed(i) { PICK_DIM } else { 0.0 };
        let hover = if lit[i] { 0.0 } else { hover_dim };
        branch.max(pick).max(hover)
    };
    let label_fade = ((zoom - LABEL_FADE_FROM) / (LABEL_ZOOM - LABEL_FADE_FROM)).clamp(0.0, 1.0);

    // 線: 種類ごとに。浮かび上がらせた点の線はアクセント色で上に
    let mut hot = Vec::new();
    for &(a, b, kind) in &graph.edges {
        if kind == EdgeKind::Hub {
            continue;
        }
        let (pa, pb) = (screen[a], screen[b]);
        if !visible.contains(pa) && !visible.contains(pb) {
            continue;
        }
        let gray = grayed(a) || grayed(b);
        if !gray && focus.is_some_and(|f| f == a || f == b) {
            hot.push((pa, pb, kind));
            continue;
        }
        let fade = dim_of(a).max(dim_of(b));
        if gray {
            let stroke = Stroke::new(1.0, faded(p.weak.gamma_multiply(0.5), fade));
            if kind == EdgeKind::Suggest {
                dashed(&painter, pa, pb, stroke);
            } else {
                painter.line_segment([pa, pb], stroke);
            }
            continue;
        }
        match kind {
            EdgeKind::Tree => {
                painter.line_segment(
                    [pa, pb],
                    Stroke::new(2.2, faded(p.ok.gamma_multiply(0.85), fade)),
                );
            }
            EdgeKind::Cite => {
                painter.line_segment(
                    [pa, pb],
                    Stroke::new(0.9, faded(p.weak.gamma_multiply(0.45), fade)),
                );
            }
            EdgeKind::Suggest => {
                dashed(
                    &painter,
                    pa,
                    pb,
                    Stroke::new(1.2, faded(p.accent.gamma_multiply(0.6), fade)),
                );
            }
            EdgeKind::Hub => {}
        }
    }
    for (pa, pb, kind) in hot {
        let stroke = Stroke::new(
            if kind == EdgeKind::Tree { 2.6 } else { 1.6 },
            p.accent.gamma_multiply(0.9),
        );
        if kind == EdgeKind::Suggest {
            dashed(&painter, pa, pb, stroke);
        } else {
            painter.line_segment([pa, pb], stroke);
        }
    }

    // 点と題名（浮かび上がらせる点は最後に描いて上に出す。題名は点をすべて描いてから、重ならないように置く）
    let mut labels: Vec<LabelCandidate> = Vec::new();
    let mut order: Vec<usize> = (1..graph.nodes.len()).collect();
    order.sort_by_key(|&i| (lit[i], Some(i) == focus));
    for i in order {
        let node = &graph.nodes[i];
        let at = screen[i];
        if !visible.contains(at) {
            continue;
        }
        let id = node.arxiv_id.as_deref();
        let expanded = id.is_some_and(|id| g.expanded.contains_key(id));
        let loading = id.is_some_and(|id| g.loading.contains(id));
        let (r, mut color) = node_style(
            p,
            &node.kind,
            expanded,
            id.is_some(),
            built.layout.degree(i),
        );
        let fade = dim_of(i);
        if grayed(i) {
            color = p.weak;
        }
        if lit[i] && focus.is_some() && Some(i) == focus {
            color = p.accent;
            painter.circle_filled(at, r + 6.0, p.accent.gamma_multiply(0.18));
        }
        match node.kind {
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
        if node.kind == NodeKind::Tree {
            let ring = if grayed(i) { p.weak } else { p.ok };
            painter.circle_stroke(at, r + 2.0, Stroke::new(1.8, faded(ring, fade)));
        }
        if picked.contains(&i) && selected != Some(i) {
            painter.circle_stroke(at, r + 4.5, Stroke::new(1.6, p.accent));
        }
        if loading {
            let t = ui.input(|inp| inp.time) as f32;
            let pulse = 3.0 + 2.0 * (t * 4.0).sin().abs();
            painter.circle_stroke(
                at,
                r + pulse,
                Stroke::new(1.5, p.accent.gamma_multiply(0.6)),
            );
        }
        if selected == Some(i) {
            painter.circle_stroke(at, r + 4.5, Stroke::new(2.0, p.strong));
        }
        // 題名: 保存した論文・加えた論文・広げた点・浮かび上がらせた点はいつも、ほかは拡大につれて浮かび上がる
        let main = matches!(node.kind, NodeKind::Tree | NodeKind::Seed);
        let always = main || expanded || lit[i] || picked.contains(&i);
        let alpha = if always {
            1.0 - fade
        } else {
            label_fade * (1.0 - fade.max(hover_dim))
        };
        if alpha > 0.02 {
            let mut label: String = node.title.chars().take(LABEL_CHARS).collect();
            if node.title.chars().count() > LABEL_CHARS {
                label.push('…');
            }
            if loading {
                label.push_str("（読み込み中）");
            }
            let strong = main || Some(i) == focus || selected == Some(i);
            // 大事な順: 触れている点 > 選んだ点 > 保存・加えた論文 > 広げた点 > つながる点 > つながりの多い点
            let priority = (
                Some(i) == focus,
                selected == Some(i),
                main,
                expanded,
                lit[i],
                built.layout.degree(i),
            );
            labels.push(LabelCandidate {
                priority,
                at: at + Vec2::new(0.0, r + 4.0),
                text: label,
                size: if main { 12.5 } else { 11.0 },
                color: (if strong { p.strong } else { p.text }).gamma_multiply(alpha),
                backdrop: alpha,
            });
        }
    }
    draw_labels(&painter, p, labels);
    if moving || easing || !g.loading.is_empty() {
        ui.ctx().request_repaint();
    }
    if graph.truncated {
        painter.text(
            rect.left_bottom() + Vec2::new(10.0, -8.0),
            Align2::LEFT_BOTTOM,
            "点が多すぎるため、一部の引用を省いています（引用を畳むと出ます）",
            FontId::proportional(crate::theme::caption()),
            p.weak,
        );
    }
    let count = graph.nodes.len() - 1;
    painter.text(
        rect.right_top() + Vec2::new(-10.0, 8.0),
        Align2::RIGHT_TOP,
        format!("{count} 本"),
        FontId::proportional(crate::theme::caption()),
        p.weak,
    );
    let hover_title = hovered.map(|i| graph.nodes[i].title.clone());
    if zoom_controls(ui, rect, p, g) {
        g.reset_view();
    }
    drop(s);
    if let Some(title) = hover_title {
        response.on_hover_text_at_pointer(title);
    }
}
