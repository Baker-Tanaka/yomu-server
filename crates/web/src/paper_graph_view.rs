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

use eframe::egui::{self, Color32, RichText, Vec2};
use paper_reader_shared::citations::{
    CitationsResponse, ForceLayout, radial_layout, same_title, seed_layout,
};
use paper_reader_shared::library::{AutoSuggestion, LibraryNode, arxiv_base_id};
use paper_reader_shared::paper_graph::{PaperGraph, build_paper_graph};
use paper_reader_shared::{SearchSort, title_search_query};

use crate::library_view::Action;
use crate::state::SharedRef;
use crate::theme::{self, Palette};

mod canvas;
mod detail;
mod draw;
mod input;
mod scene;
pub use canvas::canvas;
pub use detail::{details, save_png};

const MIN_ZOOM: f32 = 0.08;
const MAX_ZOOM: f32 = 4.0;
/// 点の横に出す題名の長さ（文字数）
const LABEL_CHARS: usize = 26;
/// 右下の操作ボタン（＋ − ⤢）の 1 つの大きさと、ボタン 1 回の拡大率
const CONTROL_SIZE: f32 = 28.0;
const CONTROL_ZOOM_STEP: f32 = 1.3;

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
