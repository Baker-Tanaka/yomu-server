//! 論文グラフの「🌳 系統図」: 系統（行）× 年（列）にモデルを並べ、後継・推定・流用の関係を線で結んだ図。
//!
//! - 中身は XML（書き方は shared の lineage::SPEC）。ファイルを読み込むか貼り付けて作り、生成 AI からの取り込み（#97）でも入る
//! - ノードには省略名を出し（「題名を全部出す」で正式な題名）、押すと祖先・子孫を強調して、概要と「📖 読む」を出す
//! - 絞り込み（系統・印・推定の関係・未特定のモデル）、モデル検索、SVG・XML での保存、メンバーへの共有（読むだけ）
//! - 配置の計算は shared の lineage::layout（テスト済み）。絞り込みが変わったときだけ計算し直す

use std::cell::RefCell;

use eframe::egui::{self, Color32, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use paper_reader_shared::lineage::{
    Highlight, LayoutOptions, LineageChart, LineageDetail, LineageFilter, LineageInfo,
    LineageLayout, LineagePut, LinkKind, display_name, edge_path, lane_color, layout, mark_of,
    search, unlinked, visible, visible_links,
};

use crate::library_view::Action;
use crate::state::SharedRef;
use crate::theme::{self, Palette};

const MIN_ZOOM: f32 = 0.4;
const MAX_ZOOM: f32 = 2.5;
/// 「全体を表示」で残す余白（スクロールの棒の分）
const FIT_MARGIN: f32 = 20.0;
const ZOOM_STEP: f32 = 1.2;
/// 検索で見つけたモデルを出す数
const SEARCH_HITS: usize = 12;

/// 計算しておいた配置（絞り込み・題名の出し方が同じあいだ使う）。
struct Cached {
    key: String,
    shown: Vec<bool>,
    links: Vec<usize>,
    lay: LineageLayout,
}

struct State {
    active: bool,
    list: Option<Vec<LineageInfo>>,
    list_loading: bool,
    /// 読んでいる間に、もう一度読むよう頼まれた
    list_again: bool,
    current: Option<i64>,
    detail: Option<LineageDetail>,
    detail_loading: bool,
    error: Option<String>,
    message: Option<(bool, String)>,
    filter: LineageFilter,
    query: String,
    full_titles: bool,
    zoom: f32,
    /// 図の枠の大きさ（「全体を表示」で使う）
    view: Vec2,
    selected: Option<usize>,
    /// 選んだモデルへ図を動かす（検索・関係のチップから選んだとき）
    scroll_to_selected: bool,
    paste: String,
    busy: bool,
    /// ローカル LLM で作っているところ（#110）
    generating: bool,
    share_on: bool,
    share_only: bool,
    share_ids: Vec<i64>,
    cached: Option<Cached>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            active: false,
            list: None,
            list_loading: false,
            list_again: false,
            current: None,
            detail: None,
            detail_loading: false,
            error: None,
            message: None,
            filter: LineageFilter::default(),
            query: String::new(),
            full_titles: false,
            zoom: 1.0,
            view: Vec2::ZERO,
            selected: None,
            scroll_to_selected: false,
            paste: String::new(),
            busy: false,
            generating: false,
            share_on: false,
            share_only: false,
            share_ids: Vec::new(),
            cached: None,
        }
    }
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

pub fn is_active() -> bool {
    with(|s| s.active)
}

pub fn set_active(on: bool) {
    with(|s| s.active = on);
}

/// 論文グラフの上の切り替え（🕸 論文グラフ ／ 🌳 系統図）。
pub fn mode_switch(ui: &mut egui::Ui) {
    let mut active = is_active();
    if theme::segmented(
        ui,
        &mut active,
        &[(false, "\u{EB58} 論文グラフ"), (true, "\u{E67C} 系統図")],
    ) {
        set_active(active);
        if active {
            refresh_list(ui.ctx());
        }
    }
}

/// 系統図の一覧を読み直す。
pub fn refresh_list(ctx: &egui::Context) {
    // 読んでいる途中なら、終わってからもう一度読む（途中で増えた分を落とさない）
    let busy = with(|s| {
        s.list_again = s.list_loading;
        std::mem::replace(&mut s.list_loading, true)
    });
    if busy {
        return;
    }
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::fetch_lineage_list().await;
        with(|s| {
            s.list_loading = false;
            match result {
                Ok(r) => {
                    // 選んでいた系統図が消えた・見られなくなったら外す
                    if s.current
                        .is_some_and(|c| !r.charts.iter().any(|x| x.id == c))
                    {
                        s.current = None;
                        s.detail = None;
                        s.cached = None;
                    }
                    s.list = Some(r.charts);
                }
                Err(e) => {
                    s.error = Some(e);
                    s.list.get_or_insert_with(Vec::new);
                }
            }
        });
        if with(|s| std::mem::take(&mut s.list_again)) {
            refresh_list(&ctx);
        }
        ctx.request_repaint();
    });
}

/// 読んだ一覧（まだなら読みに行き、空を返す）。
pub fn cached_list(ctx: &egui::Context) -> Vec<LineageInfo> {
    let (list, loading) = with(|s| (s.list.clone(), s.list_loading));
    if list.is_none() && !loading {
        refresh_list(ctx);
    }
    list.unwrap_or_default()
}

/// 系統図を開く（論文グラフの系統図の表示にする）。
pub fn open_chart(ctx: &egui::Context, id: i64) {
    with(|s| {
        s.active = true;
        s.current = Some(id);
        s.detail = None;
        s.cached = None;
        s.selected = None;
        s.query.clear();
        s.filter = LineageFilter::default();
        s.detail_loading = true;
        s.error = None;
    });
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::fetch_lineage(id).await;
        with(|s| {
            s.detail_loading = false;
            if s.current != Some(id) {
                return;
            }
            match result {
                Ok(d) => {
                    s.share_on = d.info.shared;
                    s.share_only = !d.info.groups.is_empty();
                    s.share_ids = d.info.groups.clone();
                    s.detail = Some(d);
                }
                Err(e) => s.error = Some(e),
            }
        });
        ctx.request_repaint();
    });
}

/// 「🌳 系統図」の画面（論文グラフの中）。
pub fn page(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, actions: &mut Vec<Action>) {
    let ctx = ui.ctx().clone();
    let list = cached_list(&ctx);
    if with(|s| s.current.is_none())
        && let Some(first) = list.first()
    {
        open_chart(&ctx, first.id);
    }
    let detail = with(|s| s.detail.clone()).filter(|d| !d.chart.papers.is_empty());
    let mobile = crate::dom::is_mobile();
    let Some(d) = detail.filter(|_| !mobile) else {
        // スマホは操作の行が何段にも折り返すので、図を先に置いてページごとスクロールする（#116）
        let height = paper_reader_shared::chrome::mobile_graph_height(ui.available_height());
        egui::ScrollArea::vertical()
            .id_salt("lineage_mobile")
            .auto_shrink([false, false])
            .show(ui, |ui| stacked(this, ui, p, actions, &list, height));
        return;
    };
    crate::graph_page::show(
        ui,
        "lineage",
        actions,
        &mut |ui, _| {
            chooser(this, ui, p, &list);
            messages(ui, p);
            toolbar(ui, p, &d);
        },
        &mut |ui, height, _| canvas(ui, p, &d.chart, height),
        &mut |ui, actions| {
            status_line(ui, p, &d.chart);
            ui.add_space(6.0);
            selected_card(ui, p, &d.chart, actions);
            if d.info.mine {
                ui.add_space(8.0);
                share_box(ui, p, &d.info);
            }
            ui.add_space(24.0);
        },
    );
}

/// 誤りと、操作の結果。
fn messages(ui: &mut egui::Ui, p: &Palette) {
    if let Some(e) = with(|s| s.error.clone()) {
        crate::app::notice(ui, p, &e);
    }
    if let Some((ok, m)) = with(|s| s.message.clone()) {
        ui.label(RichText::new(m).size(crate::theme::caption()).color(if ok {
            p.ok
        } else {
            p.error
        }));
    }
}

/// スマホの並べ方（図 → 選んだモデル → 操作）と、図がまだ無いときの画面。
fn stacked(
    this: &SharedRef,
    ui: &mut egui::Ui,
    p: &Palette,
    actions: &mut Vec<Action>,
    list: &[LineageInfo],
    height: f32,
) {
    let detail = with(|s| s.detail.clone());
    if let Some(d) = &detail
        && !d.chart.papers.is_empty()
    {
        canvas(ui, p, &d.chart, height);
        ui.add_space(6.0);
        selected_card(ui, p, &d.chart, actions);
        ui.add_space(6.0);
    }
    chooser(this, ui, p, list);
    messages(ui, p);
    let Some(detail) = detail else {
        if with(|s| s.detail_loading) {
            ui.spinner();
        } else if list.is_empty() {
            empty_help(ui, p);
        }
        return;
    };
    if detail.chart.papers.is_empty() {
        crate::app::notice(
            ui,
            p,
            "この系統図の XML を読めませんでした。XML を直して置き換えてください",
        );
        return;
    }
    toolbar(ui, p, &detail);
    status_line(ui, p, &detail.chart);
    if detail.info.mine {
        ui.add_space(8.0);
        share_box(ui, p, &detail.info);
    }
    ui.add_space(24.0);
}

fn empty_help(ui: &mut egui::Ui, p: &Palette) {
    ui.label(
        RichText::new(
            "まだ系統図はありません。上の「\u{E6A2} ローカル LLM で今のツリーから作る」「\u{E256} XML を読み込む」「\u{E198} XML を貼り付けて作る」で作るか、Sheaf の「AI に頼む」で AI エージェントに作らせます。",
        )
        .color(p.text),
    );
}

/// 系統図を選ぶ・作る・書き方。
fn chooser(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, list: &[LineageInfo]) {
    let ctx = ui.ctx().clone();
    let current = with(|s| s.current);
    ui.horizontal_wrapped(|ui| {
        let label = current
            .and_then(|c| list.iter().find(|x| x.id == c))
            .map_or_else(|| "系統図を選ぶ".to_string(), info_label);
        egui::ComboBox::from_id_salt("lineage_pick")
            .selected_text(label)
            .width(260.0)
            .show_ui(ui, |ui| {
                for c in list {
                    if ui
                        .selectable_label(current == Some(c.id), info_label(c))
                        .clicked()
                    {
                        open_chart(&ctx, c.id);
                    }
                }
            });
        if theme::subtle_button(ui, "\u{E256} XML を読み込む")
            .on_hover_text("系統図の XML ファイルを選んで、新しい系統図にします")
            .clicked()
            && let Err(e) = pick_xml(&ctx)
        {
            with(|s| s.message = Some((false, e)));
        }
        // #110: 論文グラフのツリーから、ローカル LLM で作る（LLM の枠は解説と共通。数分かかることがある）
        let (tree_id, tree_name, count) = {
            let s = this.borrow();
            let l = &s.library;
            let name = l
                .trees
                .iter()
                .find(|t| t.id == l.tree_id)
                .map_or_else(
                    || paper_reader_shared::library::DEFAULT_TREE_NAME.to_string(),
                    |t| t.name.clone(),
                );
            (l.tree_id, name, l.nodes.len())
        };
        let generating = with(|s| s.generating);
        if count > 0
            && theme::subtle_button(ui, "\u{E6A2} ローカル LLM で今のツリーから作る")
                .on_hover_text(format!(
                    "論文グラフのツリー「{tree_name}」の論文（{count} 本）から、この Mac の LLM が系統・省略名・関係を考えて系統図を作ります。\
                     年月は arXiv の ID から決めます。数分かかることがあります"
                ))
                .clicked()
            && !generating
        {
            generate(&ctx, tree_id);
        }
        if generating {
            ui.spinner();
            ui.label(
                RichText::new("LLM が系統図を考えています（数分かかることがあります）")
                    .size(crate::theme::caption())
                    .color(p.weak),
            );
        }
    });
    let mine = current
        .and_then(|c| list.iter().find(|x| x.id == c))
        .is_some_and(|c| c.mine);
    egui::CollapsingHeader::new(RichText::new("\u{E198} XML を貼り付けて作る").color(p.accent))
        .id_salt("lineage_paste")
        .show(ui, |ui| {
            ui.label(
                RichText::new(
                    "XML の書き方とひな形は、右上の「LLM 連携」の「ファイルで取り込む」にあります",
                )
                .size(crate::theme::caption())
                .color(p.weak),
            );
            let mut text = with(|s| s.paste.clone());
            ui.add(
                crate::text_field::TextField::multiline(&mut text)
                    .code_editor()
                    .desired_rows(8)
                    .desired_width(f32::INFINITY)
                    .hint_text("ここに系統図の XML を貼り付けます"),
            );
            let busy = with(|s| s.busy);
            ui.horizontal_wrapped(|ui| {
                if theme::primary_button(
                    ui,
                    "＋ 新しい系統図にする",
                    !busy && !text.trim().is_empty(),
                )
                .clicked()
                {
                    create(&ctx, text.clone());
                }
                if mine
                    && let Some(id) = current
                    && ui
                        .add_enabled(
                            !busy && !text.trim().is_empty(),
                            egui::Button::new("今の系統図を置き換える"),
                        )
                        .on_hover_text("いま選んでいる系統図の中身を、この XML にします")
                        .clicked()
                {
                    replace(&ctx, id, text.clone());
                }
                if busy {
                    ui.spinner();
                }
            });
            with(|s| s.paste = text);
        });
}

fn info_label(c: &LineageInfo) -> String {
    let mut s = format!("\u{E67C} {}（{} 件）", c.title, c.papers);
    if !c.mine {
        s = format!("{s}・{} さん", c.owner);
    } else if c.shared {
        s = format!("{s}・共有中");
    }
    s
}

fn create(ctx: &egui::Context, xml: String) {
    with(|s| {
        s.busy = true;
        s.message = None;
    });
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::create_lineage(xml).await;
        with(|s| s.busy = false);
        match result {
            Ok(made) => {
                with(|s| {
                    s.paste.clear();
                    s.message = Some((true, format!("「{}」を作りました", made.title)));
                });
                refresh_list(&ctx);
                open_chart(&ctx, made.id);
            }
            Err(e) => with(|s| s.message = Some((false, e))),
        }
        ctx.request_repaint();
    });
}

/// 論文グラフのツリーから、ローカル LLM で系統図を作る（#110）。
fn generate(ctx: &egui::Context, tree_id: i64) {
    with(|s| {
        s.generating = true;
        s.message = None;
    });
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::generate_lineage(tree_id).await;
        with(|s| s.generating = false);
        match result {
            Ok(made) => {
                with(|s| {
                    s.message = Some((
                        true,
                        format!(
                            "「{}」を作りました（LLM の推定です。関係・系統を確かめ、必要なら XML で保存して直してください）",
                            made.title
                        ),
                    ));
                });
                refresh_list(&ctx);
                open_chart(&ctx, made.id);
            }
            Err(e) => with(|s| s.message = Some((false, e))),
        }
        ctx.request_repaint();
    });
}

fn replace(ctx: &egui::Context, id: i64, xml: String) {
    with(|s| s.busy = true);
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let put = LineagePut {
            xml: Some(xml),
            ..Default::default()
        };
        let result = crate::api::update_lineage(id, &put).await;
        with(|s| {
            s.busy = false;
            s.message = Some(match &result {
                Ok(()) => (true, "系統図を置き換えました".into()),
                Err(e) => (false, e.clone()),
            });
            if result.is_ok() {
                s.paste.clear();
            }
        });
        if result.is_ok() {
            refresh_list(&ctx);
            open_chart(&ctx, id);
        }
        ctx.request_repaint();
    });
}

/// XML ファイルを選ばせて、新しい系統図にする。
fn pick_xml(ctx: &egui::Context) -> Result<(), String> {
    use wasm_bindgen::JsCast;
    use wasm_bindgen::closure::Closure;
    let doc = web_sys::window()
        .and_then(|w| w.document())
        .ok_or("document がありません")?;
    let body = doc.body().ok_or("body がありません")?;
    let input: web_sys::HtmlInputElement = doc
        .create_element("input")
        .map_err(|_| "入力欄を作れません")?
        .dyn_into()
        .map_err(|_| "入力欄を作れません")?;
    input.set_type("file");
    input.set_accept(".xml,application/xml,text/xml");
    let _ = input.style().set_property("display", "none");
    body.append_child(&input)
        .map_err(|_| "入力欄を置けません")?;
    let on_change = {
        let input = input.clone();
        let ctx = ctx.clone();
        Closure::once_into_js(move || {
            let file = input.files().and_then(|l| l.get(0));
            input.remove();
            let Some(file) = file else {
                return;
            };
            if file.size() > paper_reader_shared::lineage::MAX_LINEAGE_XML_BYTES as f64 {
                with(|s| s.message = Some((false, "XML が大きすぎます（512 KB まで）".into())));
                ctx.request_repaint();
                return;
            }
            wasm_bindgen_futures::spawn_local(async move {
                match wasm_bindgen_futures::JsFuture::from(file.text()).await {
                    Ok(v) => create(&ctx, v.as_string().unwrap_or_default()),
                    Err(_) => {
                        with(|s| s.message = Some((false, "ファイルを読めません".into())));
                        ctx.request_repaint();
                    }
                }
            });
        })
    };
    let on_cancel = {
        let input = input.clone();
        Closure::once_into_js(move || input.remove())
    };
    input
        .add_event_listener_with_callback("change", on_change.unchecked_ref())
        .map_err(|_| "ファイルの選択を待てません")?;
    input
        .add_event_listener_with_callback("cancel", on_cancel.unchecked_ref())
        .map_err(|_| "ファイルの選択を待てません")?;
    input.click();
    Ok(())
}

/// 絞り込み・検索・保存・拡大。
fn toolbar(ui: &mut egui::Ui, p: &Palette, d: &LineageDetail) {
    let chart = &d.chart;
    let (mut filter, mut query, mut full, zoom) =
        with(|s| (s.filter.clone(), s.query.clone(), s.full_titles, s.zoom));
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("モデル検索")
                .size(crate::theme::caption())
                .color(p.weak),
        );
        ui.add(
            crate::text_field::TextField::singleline(&mut query)
                .hint_text("例: ViNT")
                .desired_width(140.0),
        );
        ui.label(
            RichText::new("系統")
                .size(crate::theme::caption())
                .color(p.weak),
        );
        let lane_label = filter
            .lane
            .as_ref()
            .and_then(|id| chart.lanes.iter().find(|l| &l.id == id))
            .map_or("すべて".to_string(), |l| l.name.clone());
        egui::ComboBox::from_id_salt("lineage_lane")
            .selected_text(lane_label)
            .width(170.0)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut filter.lane, None, "すべて");
                for l in &chart.lanes {
                    ui.selectable_value(&mut filter.lane, Some(l.id.clone()), &l.name);
                }
            });
        if chart.marks.is_empty() {
            filter.mark = None;
            return;
        }
        ui.label(
            RichText::new("印")
                .size(crate::theme::caption())
                .color(p.weak),
        );
        let mark_label = match filter.mark.as_deref() {
            None => "すべて",
            Some("") => "印なし",
            Some(id) => chart
                .marks
                .iter()
                .find(|m| m.id == id)
                .map_or("すべて", |m| m.name.as_str()),
        };
        egui::ComboBox::from_id_salt("lineage_mark")
            .selected_text(mark_label)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut filter.mark, None, "すべて");
                for m in &chart.marks {
                    ui.selectable_value(&mut filter.mark, Some(m.id.clone()), &m.name);
                }
                ui.selectable_value(&mut filter.mark, Some(String::new()), "印なし");
            });
    });
    ui.horizontal_wrapped(|ui| {
        ui.checkbox(&mut filter.show_inferred, "推定の関係も表示");
        ui.checkbox(&mut filter.show_unlinked, "系統関係が未特定のモデルも表示");
        ui.checkbox(&mut full, "題名を全部出す")
            .on_hover_text("ノードに省略名ではなく正式な題名を出します（ノードが広くなります）");
        if with(|s| s.selected.is_some()) && theme::subtle_button(ui, "選択を解除").clicked() {
            with(|s| s.selected = None);
        }
        if theme::subtle_button(ui, "－")
            .on_hover_text("縮小")
            .clicked()
        {
            with(|s| s.zoom = (zoom / ZOOM_STEP).max(MIN_ZOOM));
        }
        ui.label(
            RichText::new(format!("{:.0}%", zoom * 100.0))
                .size(crate::theme::caption())
                .color(p.weak),
        );
        if theme::subtle_button(ui, "＋")
            .on_hover_text("拡大")
            .clicked()
        {
            with(|s| s.zoom = (zoom * ZOOM_STEP).min(MAX_ZOOM));
        }
        if theme::subtle_button(ui, "全体を表示")
            .on_hover_text("系統図の全体が枠に収まる大きさにします（大きな図は、読める大きさまで）")
            .clicked()
        {
            let (_, _, lay) = cached_layout(chart, d.info.id);
            with(|s| {
                s.zoom = paper_reader_shared::chrome::fit_zoom(
                    (s.view.x - FIT_MARGIN, s.view.y - FIT_MARGIN),
                    (lay.width, lay.height),
                    MIN_ZOOM,
                );
            });
        }
        if theme::subtle_button(ui, "\u{E2CA} SVG で保存")
            .on_hover_text("今の表示（絞り込み・選択を含む）を SVG の画像にして保存します")
            .clicked()
        {
            save_svg(d);
        }
        if theme::subtle_button(ui, "\u{E23A} XML で保存")
            .on_hover_text("この系統図の XML を保存します（直して読み込み直せます）")
            .clicked()
        {
            let name = format!("{}.xml", safe_file_name(&d.info.title));
            let msg = download_text(&name, "application/xml", &d.xml);
            with(|s| s.message = Some(msg));
        }
        if d.info.mine
            && theme::confirm_delete_button(
                ui,
                ("lineage_delete", d.info.id),
                "削除",
                "この系統図を削除します（元に戻せません）",
                true,
            )
        {
            delete(ui.ctx(), d.info.id);
        }
    });
    if let Some(next) = crate::lineage_marks_view::legend(ui, p, d.info.id, chart, d.info.mine) {
        save_chart(ui.ctx(), d.info.id, next);
    }
    // 検索で見つけたモデル（押すと選んで図を動かす）
    let hits = search(chart, &query);
    if !query.trim().is_empty() {
        ui.horizontal_wrapped(|ui| {
            if hits.is_empty() {
                ui.label(
                    RichText::new("見つかりません")
                        .size(crate::theme::caption())
                        .color(p.weak),
                );
            }
            for &i in hits.iter().take(SEARCH_HITS) {
                if theme::subtle_button(ui, &display_name(&chart.papers[i])).clicked() {
                    select(i, &mut filter, chart);
                }
            }
            if hits.len() > SEARCH_HITS {
                ui.label(
                    RichText::new(format!("ほか {} 件", hits.len() - SEARCH_HITS))
                        .size(crate::theme::caption())
                        .color(p.weak),
                );
            }
        });
    }
    with(|s| {
        if s.filter != filter || s.full_titles != full {
            s.cached = None;
        }
        s.filter = filter;
        s.query = query;
        s.full_titles = full;
    });
}

/// モデルを選び、隠れていれば見えるように絞り込みを外して、図をそこへ動かす。
fn select(i: usize, filter: &mut LineageFilter, chart: &LineageChart) {
    let shown = visible(chart, filter);
    if shown.get(i) != Some(&true) {
        *filter = LineageFilter::default();
    }
    with(|s| {
        s.selected = Some(i);
        s.scroll_to_selected = true;
    });
}

/// 画面で直した図を保存する。
fn save_chart(ctx: &egui::Context, id: i64, chart: LineageChart) {
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let put = LineagePut {
            chart: Some(chart),
            ..Default::default()
        };
        match crate::api::update_lineage(id, &put).await {
            Ok(()) => {
                crate::lineage_marks_view::close_editor();
                let fresh = crate::api::fetch_lineage(id).await;
                with(|s| {
                    // 選んでいる論文と表示の位置はそのままにして、中身だけを入れ替える
                    if let (Ok(d), Some(cur)) = (fresh, s.current)
                        && cur == id
                    {
                        s.detail = Some(d);
                        s.cached = None;
                    }
                });
            }
            Err(e) => with(|s| s.message = Some((false, e))),
        }
        ctx.request_repaint();
    });
}

pub fn safe_file_name(title: &str) -> String {
    let name: String = title
        .chars()
        .map(|c| {
            if c.is_control() || "\\/:*?\"<>|".contains(c) {
                '_'
            } else {
                c
            }
        })
        .take(60)
        .collect();
    if name.trim().is_empty() {
        "lineage".into()
    } else {
        name
    }
}

/// 文字（SVG・XML・Markdown）をファイルとして保存させる。
pub fn download_text(file_name: &str, mime: &str, text: &str) -> (bool, String) {
    download_bytes(file_name, &format!("{mime};charset=utf-8"), text.as_bytes())
}

/// ファイルとして保存させる。うまくいったかと、知らせる文を返す。
pub fn download_bytes(file_name: &str, mime: &str, bytes: &[u8]) -> (bool, String) {
    use wasm_bindgen::JsCast;
    let run = || -> Option<()> {
        let doc = web_sys::window()?.document()?;
        let parts = js_sys::Array::of1(&js_sys::Uint8Array::from(bytes));
        let options = web_sys::BlobPropertyBag::new();
        options.set_type(mime);
        let blob = web_sys::Blob::new_with_u8_array_sequence_and_options(&parts, &options).ok()?;
        let url = web_sys::Url::create_object_url_with_blob(&blob).ok()?;
        let a: web_sys::HtmlElement = doc.create_element("a").ok()?.dyn_into().ok()?;
        a.set_attribute("href", &url).ok()?;
        a.set_attribute("download", file_name).ok()?;
        doc.body()?.append_child(&a).ok()?;
        a.click();
        a.remove();
        // 保存が始まる前に消さない
        wasm_bindgen_futures::spawn_local(async move {
            crate::doc_text::sleep(30_000).await;
            let _ = web_sys::Url::revoke_object_url(&url);
        });
        Some(())
    };
    match run() {
        Some(()) => (true, format!("{file_name} を保存しました")),
        None => (false, "保存できませんでした".into()),
    }
}

fn save_svg(d: &LineageDetail) {
    let (filter, full, selected) = with(|s| (s.filter.clone(), s.full_titles, s.selected));
    let chart = &d.chart;
    let shown = visible(chart, &filter);
    let opts = if full {
        LayoutOptions::wide()
    } else {
        LayoutOptions::default()
    };
    let lay = layout(chart, &shown, &opts);
    let links = visible_links(chart, &shown, filter.show_inferred);
    let hl = Highlight::new(chart, selected, filter.show_inferred);
    let svg = paper_reader_shared::lineage::to_svg(chart, &lay, &links, &hl, full);
    let name = format!(
        "{}-{}.svg",
        safe_file_name(&d.info.title),
        crate::tree_png::today()
    );
    let msg = download_text(&name, "image/svg+xml", &svg);
    with(|s| s.message = Some(msg));
}

fn delete(ctx: &egui::Context, id: i64) {
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::delete_lineage(id).await;
        with(|s| match result {
            Ok(()) => {
                s.current = None;
                s.detail = None;
                s.cached = None;
                s.selected = None;
                s.message = Some((true, "系統図を削除しました".into()));
            }
            Err(e) => s.message = Some((false, e)),
        });
        refresh_list(&ctx);
        ctx.request_repaint();
    });
}

/// 配置（絞り込みが変わったときだけ計算し直す）。
fn cached_layout(chart: &LineageChart, id: i64) -> (Vec<bool>, Vec<usize>, LineageLayout) {
    with(|s| {
        let key = format!("{id}|{:?}|{}", s.filter, s.full_titles);
        if let Some(c) = s.cached.as_ref().filter(|c| c.key == key) {
            return (c.shown.clone(), c.links.clone(), c.lay.clone());
        }
        {
            let shown = visible(chart, &s.filter);
            let opts = if s.full_titles {
                LayoutOptions::wide()
            } else {
                LayoutOptions::default()
            };
            let lay = layout(chart, &shown, &opts);
            let links = visible_links(chart, &shown, s.filter.show_inferred);
            s.cached = Some(Cached {
                key,
                shown: shown.clone(),
                links: links.clone(),
                lay: lay.clone(),
            });
            (shown, links, lay)
        }
    })
}

/// 図（横・縦にスクロールできる）。
fn canvas(ui: &mut egui::Ui, p: &Palette, chart: &LineageChart, height: f32) {
    let id = with(|s| s.current.unwrap_or(0));
    let (_, links, lay) = cached_layout(chart, id);
    let (zoom, selected, full, show_inferred, scroll_to) = with(|s| {
        let scroll = s.scroll_to_selected;
        s.scroll_to_selected = false;
        (
            s.zoom,
            s.selected,
            s.full_titles,
            s.filter.show_inferred,
            scroll,
        )
    });
    with(|s| s.view = Vec2::new(ui.available_width(), height));
    let hl = Highlight::new(chart, selected, show_inferred);
    let lone = unlinked(chart);
    let dark = ui.visuals().dark_mode;
    egui::Frame::new()
        .stroke(Stroke::new(1.0, p.card_stroke))
        .corner_radius(8)
        .show(ui, |ui| {
            egui::ScrollArea::both()
                .id_salt(("lineage_canvas", id))
                .max_height(height)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    let size = Vec2::new(lay.width * zoom + 8.0, lay.height * zoom + 8.0);
                    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
                    let o = rect.min;
                    let at = |x: f32, y: f32| Pos2::new(o.x + x * zoom, o.y + y * zoom);
                    let painter = ui.painter_at(rect);
                    let band = if dark {
                        Color32::from_white_alpha(8)
                    } else {
                        Color32::from_black_alpha(10)
                    };
                    for (k, b) in lay.lanes.iter().enumerate() {
                        if k % 2 == 1 {
                            painter.rect_filled(
                                Rect::from_min_max(at(0.0, b.y), at(lay.width, b.y + b.h)),
                                0.0,
                                band,
                            );
                        }
                        painter.text(
                            at(6.0, b.y + 6.0),
                            egui::Align2::LEFT_TOP,
                            paper_reader_shared::tree_image::clip_title(&b.name, 14),
                            egui::FontId::proportional((11.5 * zoom).clamp(9.0, 16.0)),
                            p.text,
                        );
                    }
                    for c in &lay.years {
                        painter.line_segment(
                            [at(c.x, 0.0), at(c.x, lay.height)],
                            Stroke::new(1.0, p.card_stroke),
                        );
                        painter.text(
                            at(c.x + c.w / 2.0, 8.0),
                            egui::Align2::CENTER_TOP,
                            &c.label,
                            egui::FontId::proportional((12.5 * zoom).clamp(9.0, 18.0)),
                            p.strong,
                        );
                    }
                    draw_links(&painter, chart, &lay, &links, &hl, &at, zoom, p);
                    for n in &lay.nodes {
                        let paper = &chart.papers[n.index];
                        let r = Rect::from_min_max(at(n.x, n.y), at(n.x + n.w, n.y + n.h));
                        let lane = chart
                            .lanes
                            .iter()
                            .position(|l| l.id == paper.lane)
                            .unwrap_or(0);
                        let dim = hl.dimmed(n.index);
                        let alpha = |c: Color32| if dim { c.gamma_multiply(0.25) } else { c };
                        let color = alpha(theme::shared_rgb(lane_color(chart, lane)));
                        painter.rect_filled(r, 5.0 * zoom, alpha(p.card));
                        let width = if selected == Some(n.index) { 3.0 } else { 1.6 };
                        if lone.get(n.index) == Some(&true) {
                            let pts = [
                                r.left_top(),
                                r.right_top(),
                                r.right_bottom(),
                                r.left_bottom(),
                                r.left_top(),
                            ];
                            painter.extend(egui::Shape::dashed_line(
                                &pts,
                                Stroke::new(width, color),
                                4.0,
                                3.0,
                            ));
                        } else {
                            painter.rect_stroke(
                                r,
                                5.0 * zoom,
                                Stroke::new(width, color),
                                egui::StrokeKind::Inside,
                            );
                        }
                        let name = if full {
                            paper.title.clone()
                        } else {
                            display_name(paper)
                        };
                        let font = (10.5 * zoom).clamp(8.0, 15.0);
                        let max = ((r.width() / (font * 0.62)) as usize).max(3);
                        painter.text(
                            r.center(),
                            egui::Align2::CENTER_CENTER,
                            paper_reader_shared::tree_image::clip_title(&name, max),
                            egui::FontId::proportional(font),
                            alpha(p.strong),
                        );
                        if let Some(m) = mark_of(chart, paper) {
                            let size = (4.0 * zoom).clamp(3.0, 6.0);
                            crate::lineage_marks_view::paint(
                                &painter,
                                r.right_top(),
                                size,
                                m,
                                alpha,
                            );
                        }
                    }
                    if scroll_to && let Some(n) = selected.and_then(|i| lay.node(i)) {
                        let r = Rect::from_min_max(at(n.x, n.y), at(n.x + n.w, n.y + n.h));
                        ui.scroll_to_rect(r.expand(40.0), Some(egui::Align::Center));
                    }
                    let to_chart = |pos: Pos2| ((pos.x - o.x) / zoom, (pos.y - o.y) / zoom);
                    let hovered = resp.hover_pos().and_then(|pos| {
                        let (x, y) = to_chart(pos);
                        lay.hit(x, y)
                    });
                    if resp.clicked() {
                        let hit = resp.interact_pointer_pos().and_then(|pos| {
                            let (x, y) = to_chart(pos);
                            lay.hit(x, y)
                        });
                        with(|s| s.selected = if hit == selected { None } else { hit });
                    }
                    if let Some(i) = hovered {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        let paper = &chart.papers[i];
                        let year = paper.year.map_or_else(String::new, |y| format!("（{y}）"));
                        resp.on_hover_text(format!(
                            "{}{year}\n{}",
                            paper.title,
                            mark_of(chart, paper).map_or("", |m| m.name.as_str())
                        ));
                    }
                });
        });
}

#[allow(clippy::too_many_arguments)]
fn draw_links(
    painter: &egui::Painter,
    chart: &LineageChart,
    lay: &LineageLayout,
    links: &[usize],
    hl: &Highlight,
    at: &dyn Fn(f32, f32) -> Pos2,
    zoom: f32,
    p: &Palette,
) {
    let index = |id: &str| chart.papers.iter().position(|x| x.id == id);
    for &li in links {
        let l = &chart.links[li];
        let (Some(a), Some(b)) = (index(&l.from), index(&l.to)) else {
            continue;
        };
        let (Some(na), Some(nb)) = (lay.node(a), lay.node(b)) else {
            continue;
        };
        let pts = edge_path(lay, na, nb).map(|(x, y)| at(x, y));
        let strong = hl.selected.is_some() && !hl.dimmed(a) && !hl.dimmed(b);
        let color = if hl.dimmed(a) || hl.dimmed(b) {
            p.weak.gamma_multiply(0.2)
        } else if strong {
            p.accent
        } else {
            p.weak
        };
        let stroke = Stroke::new(if strong { 2.0 } else { 1.2 }, color);
        let curve = egui::epaint::CubicBezierShape::from_points_stroke(
            pts,
            false,
            Color32::TRANSPARENT,
            stroke,
        );
        match l.kind {
            LinkKind::Direct => {
                painter.add(curve);
            }
            LinkKind::Inferred | LinkKind::Reuse => {
                let flat = curve.flatten(Some(0.5));
                let (dash, gap) = if l.kind == LinkKind::Inferred {
                    (6.0, 4.0)
                } else {
                    (2.0, 3.0)
                };
                painter.extend(egui::Shape::dashed_line(
                    &flat,
                    stroke,
                    dash * zoom.max(0.6),
                    gap * zoom.max(0.6),
                ));
            }
        }
        // 矢印の先（後継の側）
        let tip = pts[3];
        let dir = (pts[3] - pts[2]).normalized();
        if dir.is_finite() {
            let side = Vec2::new(-dir.y, dir.x) * 3.5 * zoom;
            let back = tip - dir * 7.0 * zoom;
            painter.add(egui::Shape::convex_polygon(
                vec![tip, back + side, back - side],
                color,
                Stroke::NONE,
            ));
        }
    }
}

/// 表示中の件数（画像の下の行と同じ見方）。
fn status_line(ui: &mut egui::Ui, p: &Palette, chart: &LineageChart) {
    let id = with(|s| s.current.unwrap_or(0));
    let (shown, links, _) = cached_layout(chart, id);
    let lone = unlinked(chart);
    let idx: Vec<usize> = (0..chart.papers.len()).filter(|&i| shown[i]).collect();
    let n = idx.len();
    let unknown_lineage = idx.iter().filter(|&&i| lone[i]).count();
    let mut parts = vec![format!("論文 {n}"), format!("関係 {}", links.len())];
    if unknown_lineage > 0 {
        parts.push(format!("つながりが分からないもの {unknown_lineage}"));
    }
    for m in &chart.marks {
        let k = idx
            .iter()
            .filter(|&&i| chart.papers[i].mark == m.id)
            .count();
        parts.push(format!("{} {k}", m.name));
    }
    ui.label(
        RichText::new(format!(
            "{}。論文を押すと、元になった論文と後に続く論文を強調します",
            parts.join("・")
        ))
        .size(crate::theme::caption())
        .color(p.weak),
    );
}

/// 選んだモデルの概要と、論文へ飛ぶボタン・元モデル・派生モデル。
fn selected_card(ui: &mut egui::Ui, p: &Palette, chart: &LineageChart, actions: &mut Vec<Action>) {
    let Some(i) = with(|s| s.selected).filter(|&i| i < chart.papers.len()) else {
        return;
    };
    let paper = &chart.papers[i];
    let lane = chart
        .lanes
        .iter()
        .find(|l| l.id == paper.lane)
        .map_or(paper.lane.as_str(), |l| l.name.as_str());
    theme::card(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(display_name(paper))
                    .size(crate::theme::title())
                    .strong()
                    .color(p.strong),
            );
            let (id, mine) = with(|s| {
                s.detail
                    .as_ref()
                    .map_or((0, false), |d| (d.info.id, d.info.mine))
            });
            if let Some(next) = crate::lineage_marks_view::picker(ui, p, chart, i, mine) {
                save_chart(ui.ctx(), id, next);
            }
        });
        ui.add(
            egui::Label::new(
                RichText::new(&paper.title)
                    .size(crate::theme::body())
                    .color(p.text),
            )
            .wrap(),
        );
        let mut meta = vec![lane.to_string()];
        if let Some(y) = paper.year {
            meta.push(match paper.month {
                Some(m) => format!("{y} 年 {m} 月"),
                None => format!("{y} 年"),
            });
        }
        if !paper.authors.is_empty() {
            meta.push(crate::app::authors_line(&paper.authors));
        }
        if !paper.arxiv.is_empty() {
            meta.push(format!("arXiv {}", paper.arxiv));
        }
        ui.label(
            RichText::new(meta.join("・"))
                .size(crate::theme::caption())
                .color(p.weak),
        );
        if !paper.summary.is_empty() {
            ui.add_space(4.0);
            ui.add(
                egui::Label::new(
                    RichText::new(&paper.summary)
                        .size(crate::theme::body())
                        .color(p.text),
                )
                .wrap(),
            );
        }
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            if !paper.arxiv.is_empty() {
                if theme::primary_button(ui, "\u{E0E6} 読む", true)
                    .on_hover_text("この論文をこのアプリで開きます")
                    .clicked()
                {
                    actions.push(Action::Open(paper.arxiv.clone()));
                }
                crate::mylib_view::mine_button(ui, p, &paper.arxiv, &paper.title, &paper.authors);
            }
            if !paper.url.is_empty()
                && theme::subtle_button(ui, "↗ ページを開く")
                    .on_hover_text(&paper.url)
                    .clicked()
            {
                ui.ctx().open_url(egui::OpenUrl::new_tab(&paper.url));
            }
            if paper.arxiv.is_empty() && paper.url.is_empty() {
                ui.label(
                    RichText::new("XML に arxiv か url を書くと、ここから論文を開けます")
                        .size(crate::theme::caption())
                        .color(p.weak),
                );
            }
        });
        relation_row(ui, p, chart, i, true);
        relation_row(ui, p, chart, i, false);
    });
}

/// 直接の元モデル（parents）か派生モデル（children）のチップ。押すとそのモデルを選ぶ。
fn relation_row(ui: &mut egui::Ui, p: &Palette, chart: &LineageChart, i: usize, parents: bool) {
    let id = &chart.papers[i].id;
    let others: Vec<(usize, LinkKind, String)> = chart
        .links
        .iter()
        .filter_map(|l| {
            let other = if parents && l.to == *id {
                &l.from
            } else if !parents && l.from == *id {
                &l.to
            } else {
                return None;
            };
            let j = chart.papers.iter().position(|x| &x.id == other)?;
            Some((j, l.kind, l.note.clone()))
        })
        .collect();
    if others.is_empty() {
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new(if parents {
                "元モデル:"
            } else {
                "派生モデル:"
            })
            .size(crate::theme::caption())
            .color(p.weak),
        );
        for (j, kind, note) in others {
            let mark = match kind {
                LinkKind::Direct => "",
                LinkKind::Inferred => "（推定）",
                LinkKind::Reuse => "（流用）",
            };
            let label = format!("{}{mark}", display_name(&chart.papers[j]));
            let mut resp = theme::subtle_button(ui, &label);
            if !note.is_empty() {
                resp = resp.on_hover_text(note);
            }
            if resp.clicked() {
                let mut filter = with(|s| s.filter.clone());
                select(j, &mut filter, chart);
                with(|s| {
                    if s.filter != filter {
                        s.cached = None;
                    }
                    s.filter = filter;
                });
            }
        }
    });
}

/// 共有（持ち主だけ）: メンバーに共有するか、範囲（全員か選んだ共有グループ）。
fn share_box(ui: &mut egui::Ui, p: &Palette, info: &LineageInfo) {
    let ctx = ui.ctx().clone();
    crate::members_view::ensure_groups(&ctx);
    egui::CollapsingHeader::new(RichText::new("\u{E4D6} この系統図を共有する").color(p.accent))
        .id_salt(("lineage_share", info.id))
        .show(ui, |ui| {
            let (mut on, mut only, mut ids) =
                with(|s| (s.share_on, s.share_only, s.share_ids.clone()));
            ui.checkbox(&mut on, "メンバーに共有する（読むだけ）");
            if on {
                crate::members_view::scope_picker(
                    ui,
                    p,
                    ("lineage_scope", info.id),
                    &mut only,
                    &mut ids,
                );
            }
            let ok = !on || !only || !ids.is_empty();
            if theme::primary_button(ui, "共有の設定を保存", ok).clicked() {
                let put = LineagePut {
                    shared: Some(on),
                    groups: Some(if on && only { ids.clone() } else { Vec::new() }),
                    ..Default::default()
                };
                let id = info.id;
                let ctx = ctx.clone();
                wasm_bindgen_futures::spawn_local(async move {
                    let r = crate::api::update_lineage(id, &put).await;
                    with(|s| {
                        s.message = Some(match &r {
                            Ok(()) => (true, "共有の設定を保存しました".into()),
                            Err(e) => (false, e.clone()),
                        });
                    });
                    refresh_list(&ctx);
                    ctx.request_repaint();
                });
            }
            with(|s| {
                s.share_on = on;
                s.share_only = only;
                s.share_ids = ids;
            });
        });
}
