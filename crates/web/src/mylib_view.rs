//! マイライブラリとタグ（#73）の画面。論文ライブラリの「⭐ マイライブラリ」「🏷 タグで探す」と、
//! 検索結果・共有された論文・読んでいる論文の「⭐ マイライブラリ」ボタン、論文ごとのタグの欄。
//!
//! - データ（`GET /api/my-library`）はこの画面の中で持ち、書き換えたら応答で置き換える
//! - タグを付けるときは、入力中の文字に合う自分のタグを候補に出す（押すとそのまま付く）
//! - タグで探すと、選んだタグの説明をカードで上に出し、そのタグを持つ論文（マイライブラリと共有された論文）を並べる

use std::cell::RefCell;

use eframe::egui::{self, RichText};
use paper_reader_shared::mylib::{
    MAX_TAG_CHARS, MAX_TAG_NOTE_CHARS, MyLibraryItem, MyLibraryPut, MyLibraryResponse, TagNotePut,
    TagsPut, has_all_tags, normalize_article_url, normalize_tag, tag_suggestions,
};

use crate::cleanup_view::{self, Target};
use crate::library_view::PageHost;
use crate::search_input::{self, Field};
use crate::state::{self, SharedRef};
use crate::theme::{self, Palette};

/// 候補に出すタグの数
const SUGGESTIONS: usize = 8;
/// タグの絞り込みの帯に、ふだん出すタグの数（多い順。選んだタグはいつも出す。#98）
const FILTER_TAGS_FOLDED: usize = 12;
/// 論文 1 件にふだん出すタグの数（#98）
const ITEM_TAGS_FOLDED: usize = 4;
/// 読み込みに失敗したら、この時間（ミリ秒）は読み直さない（毎フレーム要求を出し続けないように）
const RETRY_MS: f64 = 10_000.0;

/// マイライブラリのタブ（#105）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum MineTab {
    /// 登録したすべての論文・記事
    #[default]
    All,
    /// 入っている共有グループに公開された論文（グループで絞る）
    Groups,
    /// 生成 AI から取り込んだ論文（取り込みのまとまりで絞る）
    Ai,
}

#[derive(Default)]
struct MyLib {
    /// 見ているタブ（#105）と、タブの中の絞り込み（グループ・取り込みのまとまり）
    tab: MineTab,
    group_pick: Option<i64>,
    batch_pick: Option<(String, String)>,
    data: Option<MyLibraryResponse>,
    loading: bool,
    stale: bool,
    error: Option<String>,
    /// 選んでいるタグ（すべてを持つ論文を出す）
    filter: Vec<String>,
    /// タグを編集している論文（キー, 入力中の文字, 付けるタグ）
    editing: Option<(String, String, Vec<String>)>,
    /// 説明を編集しているタグ（名前, 入力中の説明）
    note_edit: Option<(String, String)>,
    /// 読み込みに失敗したとき、次に読み直してよい時刻（ミリ秒）
    retry_at: f64,
    /// 送った要求の番号と、反映した応答の番号（古い応答で新しい表示を上書きしない）
    sent: u64,
    applied: u64,
    /// 保存中のタグの編集（成功したら閉じる。失敗したら開いたままにして入力を残す）
    saving_tags: Option<String>,
    /// タグの絞り込みの帯で、折りたたんだタグも出す（#98）
    tags_open: bool,
    /// 論文のタグを全部出している論文のキー（#98。ふだんは数個だけ出す）
    tags_expanded: std::collections::HashSet<String>,
    /// ネット記事の登録（#79）の入力の誤り（入力中の文字は HTML の入力欄が持つ）
    article_error: Option<String>,
    /// ネット記事の登録欄を開いている（#124）
    article_open: bool,
}

/// ネット記事の登録欄の案内文・題名の長さの上限・高さ（指で押しやすい 44）
pub const ARTICLE_URL_HINT: &str = "https://…";
pub const ARTICLE_TITLE_HINT: &str = "題名（空ならサイトの名前とパス）";
pub const MAX_ARTICLE_TITLE_CHARS: usize = 200;
const ARTICLE_FIELD_HEIGHT: f32 = 44.0;

thread_local! {
    static MYLIB: RefCell<MyLib> = RefCell::new(MyLib { stale: true, ..Default::default() });
}

fn with<R>(f: impl FnOnce(&mut MyLib) -> R) -> R {
    MYLIB.with(|m| f(&mut m.borrow_mut()))
}

/// 次に表示するときに読み直す（ほかの端末で変えたときのため。開くたびに呼ぶ）。失敗のあとの待ちもやめる。
pub fn mark_stale() {
    with(|m| {
        m.stale = true;
        m.retry_at = 0.0;
    });
}

/// 一度でも読んでいれば、いま読み直す（左の件数・「マイライブラリにあり」の印を、画面を移らなくても合わせる）。
pub fn refresh(ctx: &egui::Context) {
    mark_stale();
    if with(|m| m.data.is_some()) {
        ensure_loaded(ctx);
    }
}

/// マイライブラリにあるか（読んでいなければ false）。
pub fn contains(key: &str) -> bool {
    with(|m| m.data.as_ref().is_some_and(|d| d.contains(key)))
}

/// 自分のタグの名前（多い順）。
pub fn tag_names(ctx: &egui::Context) -> Vec<String> {
    ensure_loaded(ctx);
    with(|m| {
        m.data
            .as_ref()
            .map(|d| d.tags.iter().map(|t| t.name.clone()).collect())
            .unwrap_or_default()
    })
}

/// マイライブラリの件数（読んでいなければ None）。
pub fn count() -> Option<usize> {
    with(|m| m.data.as_ref().map(|d| d.items.len()))
}

fn now_ms() -> f64 {
    js_sys::Date::now()
}

fn ensure_loaded(ctx: &egui::Context) {
    let need = with(|m| {
        let need = (m.stale || m.data.is_none()) && !m.loading && now_ms() >= m.retry_at;
        if need {
            m.loading = true;
            m.stale = false;
        }
        need
    });
    if need {
        let ctx = ctx.clone();
        let seq = with(|m| {
            m.sent += 1;
            m.sent
        });
        let ctx = ctx.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let result = crate::api::fetch_my_library().await;
            apply(seq, result);
            ctx.request_repaint();
        });
    }
}

/// 応答を反映する（もっと新しい要求の応答をもう反映していたら捨てる）。
fn apply(seq: u64, result: Result<MyLibraryResponse, String>) {
    with(|m| {
        if seq < m.applied {
            return;
        }
        m.applied = seq;
        m.loading = seq < m.sent;
        match result {
            Ok(d) => {
                crate::note_view::set_noted(&d.noted);
                m.data = Some(d);
                m.error = None;
                m.retry_at = 0.0;
                // 保存したタグの編集を閉じる
                if let Some(key) = m.saving_tags.take()
                    && m.editing.as_ref().is_some_and(|(k, _, _)| *k == key)
                {
                    m.editing = None;
                }
            }
            Err(e) => {
                m.error = Some(e);
                m.retry_at = now_ms() + RETRY_MS;
                m.saving_tags = None;
            }
        }
    });
}

/// 書き換えを送り、応答で置き換える。
fn send<F>(ctx: &egui::Context, request: F)
where
    F: std::future::Future<Output = Result<MyLibraryResponse, String>> + 'static,
{
    let seq = with(|m| {
        m.loading = true;
        m.sent += 1;
        m.sent
    });
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = request.await;
        apply(seq, result);
        ctx.request_repaint();
    });
}

/// 選んだものをまとめて外し、終わったら結果を `done` に渡す（整理の画面）。
pub fn remove_items(
    ctx: &egui::Context,
    ids: Vec<String>,
    done: impl FnOnce(Result<(), String>) + 'static,
) {
    send(ctx, async move {
        let result =
            crate::api::delete_my_library_items(&paper_reader_shared::mylib::MyLibraryDelete {
                ids,
            })
            .await;
        done(result.as_ref().map(|_| ()).map_err(Clone::clone));
        result
    });
}

/// この論文（か `pdf:<共有キー>`）のタグ。
/// 読み込んである、`key` の自分のタグ（#96 の QR で運ぶ）。
/// 論文のキー（版なしの ID）ごとの自分のタグ。
pub fn tag_index(ctx: &egui::Context) -> std::collections::HashMap<String, Vec<String>> {
    ensure_loaded(ctx);
    with(|m| {
        m.data
            .as_ref()
            .map(|d| d.item_tags.iter().cloned().collect())
            .unwrap_or_default()
    })
}

/// 論文のキーごとの、生成 AI から取り込んだ印（#97）。
pub fn origins(
    ctx: &egui::Context,
) -> Vec<(String, Vec<paper_reader_shared::ai_import::PaperOrigin>)> {
    ensure_loaded(ctx);
    with(|m| {
        m.data
            .as_ref()
            .map(|d| d.origins.clone())
            .unwrap_or_default()
    })
}

pub fn cached_tags(key: &str) -> Vec<String> {
    with(|m| m.data.as_ref().map(|d| tags_of(d, key)).unwrap_or_default())
}

/// 読み込んである、`key` のマイライブラリの著者（#96 の QR で運ぶ）。
pub fn cached_authors(key: &str) -> Vec<String> {
    with(|m| {
        m.data
            .as_ref()
            .and_then(|d| d.items.iter().find(|i| i.paper_id == key))
            .map(|i| i.authors.clone())
            .unwrap_or_default()
    })
}

fn origins_of(
    data: &MyLibraryResponse,
    key: &str,
) -> Vec<paper_reader_shared::ai_import::PaperOrigin> {
    data.origins
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, o)| o.clone())
        .unwrap_or_default()
}

fn tags_of(data: &MyLibraryResponse, key: &str) -> Vec<String> {
    data.item_tags
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, t)| t.clone())
        .unwrap_or_default()
}

// ───────────── ボタン・タグの欄（ほかの画面に置く部品） ─────────────

/// 「⭐ マイライブラリ」（登録済みなら印）。論文 ID は版なし。
pub fn mine_button(
    ui: &mut egui::Ui,
    p: &Palette,
    paper_id: &str,
    title: &str,
    authors: &[String],
) {
    ensure_loaded(ui.ctx());
    let base = paper_reader_shared::library::arxiv_base_id(paper_id).unwrap_or(paper_id);
    let saved = with(|m| m.data.as_ref().is_some_and(|d| d.contains(base)));
    if saved {
        theme::chip(
            ui,
            "\u{E46A} マイライブラリにあり",
            p.ok,
            p.ok.gamma_multiply(0.15),
        );
        return;
    }
    if theme::subtle_button(ui, "\u{E46A} マイライブラリ")
        .on_hover_text("自分だけの一覧に登録します（共有はしません）。タグを付けて整理できます")
        .clicked()
    {
        let req = MyLibraryPut {
            paper_id: base.to_string(),
            title: title.to_string(),
            authors: authors.to_vec(),
            url: String::new(),
        };
        send(
            ui.ctx(),
            async move { crate::api::put_my_library(&req).await },
        );
    }
}

/// 論文（か共有された PDF）のタグの欄: 付いているタグと「🏷 タグ」（押すと編集）。
pub fn tag_row(ui: &mut egui::Ui, p: &Palette, key: &str) {
    ensure_loaded(ui.ctx());
    let (tags, origins, editing) = with(|m| {
        let tags = m.data.as_ref().map(|d| tags_of(d, key)).unwrap_or_default();
        let origins = m
            .data
            .as_ref()
            .map(|d| origins_of(d, key))
            .unwrap_or_default();
        let editing = m.editing.as_ref().is_some_and(|(k, _, _)| k == key);
        (tags, origins, editing)
    });
    // 生成 AI から取り込んだ経緯（#97）: タグとは別の消えない印（編集では消せない）
    if !origins.is_empty() {
        ui.horizontal_wrapped(|ui| {
            for o in &origins {
                theme::chip(
                    ui,
                    &format!("\u{E6A2} {}・{}", o.ai, o.purpose),
                    p.ok,
                    p.ok.gamma_multiply(0.12),
                )
                .on_hover_text(format!(
                    "{} に {} から取り込みました（消えない印。タグの編集では消えません）",
                    crate::app::format_time(o.imported_at),
                    o.ai
                ));
            }
        });
    }
    if editing {
        tag_editor(ui, p, key);
        return;
    }
    let expanded = with(|m| m.tags_expanded.contains(key));
    let (shown, hidden) =
        paper_reader_shared::listing::split_visible(&tags, ITEM_TAGS_FOLDED, expanded);
    ui.horizontal_wrapped(|ui| {
        for t in shown {
            if tag_chip(ui, p, t, false).clicked() {
                with(|m| m.filter = vec![t.clone()]);
            }
        }
        // 多いタグは数個だけ出して、「＋ N」で全部出す（#98）
        if hidden > 0
            && theme::subtle_button(ui, &format!("＋ {hidden}"))
                .on_hover_text("ほかのタグも出します")
                .clicked()
        {
            with(|m| {
                m.tags_expanded.insert(key.to_string());
            });
        }
        if expanded
            && tags.len() > ITEM_TAGS_FOLDED
            && theme::subtle_button(ui, "▲ たたむ").clicked()
        {
            with(|m| {
                m.tags_expanded.remove(key);
            });
        }
        let level = with(|m| {
            let d = m.data.as_ref()?;
            d.secrecy.iter().find(|(k, _)| k == key).map(|(_, l)| *l)
        });
        let label = if tags.is_empty() {
            "\u{E478} タグを付ける"
        } else {
            "\u{E478} 編集"
        };
        if theme::subtle_button(ui, label).clicked() {
            with(|m| m.editing = Some((key.to_string(), String::new(), tags.clone())));
        }
        if !key.starts_with(paper_reader_shared::mylib::ARTICLE_KEY_PREFIX) {
            crate::governance_view::secrecy_menu(ui, p, key, level);
        }
    });
}

pub fn tag_chip(ui: &mut egui::Ui, p: &Palette, tag: &str, on: bool) -> egui::Response {
    toggle_chip(ui, p, &format!("#{tag}"), on)
}

/// 押して選ぶチップ（選んでいればアクセント色で塗る）。
pub fn toggle_chip(ui: &mut egui::Ui, p: &Palette, label: &str, on: bool) -> egui::Response {
    let (fg, bg) = if on {
        (p.on_accent, p.accent)
    } else {
        (p.accent, p.accent_soft)
    };
    ui.add(
        egui::Button::new(RichText::new(label).size(crate::theme::caption()).color(fg))
            .fill(bg)
            .corner_radius(egui::CornerRadius::same(10)),
    )
}

/// タグの編集: 付けるタグ（× で外す）・入力欄・候補（押すと付く）・保存。
fn tag_editor(ui: &mut egui::Ui, p: &Palette, key: &str) {
    let ctx = ui.ctx().clone();
    let Some((_, mut input, mut tags)) = with(|m| m.editing.clone()) else {
        return;
    };
    let known = with(|m| m.data.as_ref().map(|d| d.tags.clone()).unwrap_or_default());
    let mut save = false;
    let mut cancel = false;
    let mut error = None;
    egui::Frame::new()
        .fill(p.accent_soft.gamma_multiply(0.5))
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                let mut remove = None;
                for (i, t) in tags.iter().enumerate() {
                    if tag_chip(ui, p, &format!("{t} ×"), true)
                        .on_hover_text("外す")
                        .clicked()
                    {
                        remove = Some(i);
                    }
                }
                if let Some(i) = remove {
                    tags.remove(i);
                }
            });
            let mut add_clicked = false;
            let resp = ui
                .horizontal(|ui| {
                    let resp = theme::add_text_edit(
                        ui,
                        crate::text_field::TextField::singleline(&mut input)
                            .hint_text("タグを入れて Enter か「、」（例: VLA、強化学習）")
                            .char_limit(MAX_TAG_CHARS * 2)
                            .desired_width(260.0),
                    );
                    add_clicked = theme::subtle_button(ui, "＋ 追加").clicked();
                    resp
                })
                .inner;
            // 入れられないタグは、理由を出して打った文字を残す
            let add = |name: &str, tags: &mut Vec<String>| {
                if let Ok(t) = normalize_tag(name)
                    && !tags.iter().any(|x| x.to_lowercase() == t.to_lowercase())
                {
                    tags.push(t);
                }
            };
            let rejected = |name: &str| {
                (!name.trim().is_empty())
                    .then(|| normalize_tag(name).err())
                    .flatten()
            };
            // 「,」「、」で区切ったら、その前をタグにする（続けて入れられる）
            if input.contains([',', '、', '，']) {
                let parts: Vec<String> =
                    input.split([',', '、', '，']).map(str::to_string).collect();
                if let Some((last, done)) = parts.split_last() {
                    for part in done.iter().filter(|p| !p.trim().is_empty()) {
                        add(part, &mut tags);
                    }
                    input = last.clone();
                }
            }
            error = rejected(&input);
            if add_clicked && !input.trim().is_empty() && error.is_none() {
                add(&input, &mut tags);
                input.clear();
            }
            if crate::text_field::submitted(ui, &resp) {
                if input.trim().is_empty() {
                    save = true;
                } else if error.is_none() {
                    add(&input, &mut tags);
                    input.clear();
                    resp.request_focus();
                }
            }
            let hints = tag_suggestions(&known, &input, &tags, SUGGESTIONS);
            if !hints.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("前に使ったタグ:")
                            .size(crate::theme::caption())
                            .color(p.weak),
                    );
                    for h in hints {
                        if tag_chip(ui, p, h, false).clicked() {
                            add(h, &mut tags);
                            input.clear();
                        }
                    }
                });
            }
            ui.horizontal(|ui| {
                if theme::primary_button(ui, "保存", true).clicked() {
                    error = rejected(&input);
                    if !input.trim().is_empty() && error.is_none() {
                        add(&input, &mut tags);
                        input.clear();
                    }
                    save = true;
                }
                if theme::subtle_button(ui, "やめる").clicked() {
                    cancel = true;
                }
            });
        });
    if let Some(e) = &error {
        ui.label(
            RichText::new(e)
                .size(crate::theme::caption())
                .color(p.error),
        );
    }
    // 保存に失敗したときのサーバーの理由
    if let Some(e) = with(|m| m.error.clone()) {
        ui.label(
            RichText::new(e)
                .size(crate::theme::caption())
                .color(p.error),
        );
    }
    if cancel {
        with(|m| m.editing = None);
        return;
    }
    if save && error.is_none() {
        // 保存が終わるまで編集は開いたまま（失敗したら入力を残してエラーを出す）
        with(|m| {
            m.editing = Some((key.to_string(), String::new(), tags.clone()));
            m.saving_tags = Some(key.to_string());
        });
        let req = TagsPut {
            key: key.to_string(),
            tags,
        };
        send(&ctx, async move { crate::api::put_tags(&req).await });
        return;
    }
    with(|m| m.editing = Some((key.to_string(), input, tags)));
}

// ───────────── 画面 ─────────────

/// タグの絞り込み（押すと付け外し）と、選んだタグの説明のカード。
fn filter_bar(ui: &mut egui::Ui, p: &Palette, data: &MyLibraryResponse) {
    let filter = with(|m| m.filter.clone());
    if data.tags.is_empty() {
        return;
    }
    let open = with(|m| m.tags_open);
    // 多いときは、使っている数の多いタグと、選んでいるタグだけを出す（#98）
    let is_on = |name: &str| {
        filter
            .iter()
            .any(|f| f.to_lowercase() == name.to_lowercase())
    };
    let visible: Vec<&paper_reader_shared::mylib::TagInfo> = data
        .tags
        .iter()
        .enumerate()
        .filter(|(i, t)| open || *i < FILTER_TAGS_FOLDED || is_on(&t.name))
        .map(|(_, t)| t)
        .collect();
    let hidden = data.tags.len() - visible.len();
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("\u{E478} タグで絞る:")
                .size(crate::theme::caption())
                .color(p.weak),
        );
        for t in visible {
            let on = is_on(&t.name);
            let resp = tag_chip(ui, p, &format!("{} {}", t.name, t.count), on);
            let resp = if t.description.is_empty() {
                resp
            } else {
                resp.on_hover_text(&t.description)
            };
            if resp.clicked() {
                with(|m| {
                    if on {
                        m.filter
                            .retain(|f| f.to_lowercase() != t.name.to_lowercase());
                    } else {
                        m.filter.push(t.name.clone());
                    }
                });
            }
        }
        if hidden > 0
            && theme::subtle_button(ui, &format!("＋ ほか {hidden} 個のタグ"))
                .on_hover_text("ほかのタグも出します")
                .clicked()
        {
            with(|m| m.tags_open = true);
        }
        if open
            && data.tags.len() > FILTER_TAGS_FOLDED
            && theme::subtle_button(ui, "▲ たたむ").clicked()
        {
            with(|m| m.tags_open = false);
        }
        if !filter.is_empty() && theme::subtle_button(ui, "絞り込みを外す").clicked() {
            with(|m| m.filter.clear());
        }
    });
    // 選んだタグの説明（読みやすいカードで。説明を書けば次から出る）
    for name in &filter {
        let Some(t) = data
            .tags
            .iter()
            .find(|t| t.name.to_lowercase() == name.to_lowercase())
        else {
            continue;
        };
        note_card(ui, p, &t.name, &t.description);
    }
}

/// タグの説明のカード（✎ で編集）。
fn note_card(ui: &mut egui::Ui, p: &Palette, name: &str, description: &str) {
    let ctx = ui.ctx().clone();
    let editing = with(|m| {
        m.note_edit
            .as_ref()
            .filter(|(t, _)| t == name)
            .map(|(_, d)| d.clone())
    });
    egui::Frame::new()
        .fill(p.card)
        .stroke(egui::Stroke::new(1.0, p.card_stroke))
        .corner_radius(egui::CornerRadius::same(10))
        .inner_margin(egui::Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("#{name}"))
                        .size(crate::theme::body())
                        .strong()
                        .color(p.accent),
                );
                let label = if description.is_empty() {
                    "\u{E34C} 説明を書く"
                } else {
                    "\u{E34C} 説明を直す"
                };
                if editing.is_none() && theme::subtle_button(ui, label).clicked() {
                    with(|m| m.note_edit = Some((name.to_string(), description.to_string())));
                }
            });
            match editing {
                Some(mut text) => {
                    theme::add_text_edit(
                        ui,
                        crate::text_field::TextField::multiline(&mut text)
                            .hint_text("このタグの意味・付ける基準など")
                            .char_limit(MAX_TAG_NOTE_CHARS)
                            .desired_rows(3)
                            .desired_width(f32::INFINITY),
                    );
                    let mut done = None;
                    ui.horizontal(|ui| {
                        if theme::primary_button(ui, "保存", true).clicked() {
                            done = Some(true);
                        }
                        if theme::subtle_button(ui, "やめる").clicked() {
                            done = Some(false);
                        }
                    });
                    match done {
                        Some(true) => {
                            with(|m| m.note_edit = None);
                            let req = TagNotePut {
                                tag: name.to_string(),
                                description: text,
                            };
                            send(&ctx, async move { crate::api::put_tag_note(&req).await });
                        }
                        Some(false) => with(|m| m.note_edit = None),
                        None => with(|m| m.note_edit = Some((name.to_string(), text))),
                    }
                }
                None if description.is_empty() => {
                    ui.label(
                        RichText::new(
                            "説明はまだありません。「\u{E34C} 説明を書く」で、このタグの意味を残せます",
                        )
                        .size(crate::theme::caption())
                        .color(p.weak),
                    );
                }
                None => {
                    ui.label(
                        RichText::new(description)
                            .size(crate::theme::body())
                            .color(p.text),
                    );
                }
            }
        });
    ui.add_space(4.0);
}

fn status(ui: &mut egui::Ui, p: &Palette) -> Option<MyLibraryResponse> {
    let (data, loading, error) = with(|m| (m.data.clone(), m.loading, m.error.clone()));
    if let Some(e) = error {
        crate::app::notice(ui, p, &e);
    }
    if data.is_none() && loading {
        ui.spinner();
    }
    data
}

/// 「⭐ マイライブラリ」: タブ（すべて・共有グループ・AI から取り込み。#105）で分けて見る。
pub fn mine_view(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, host: &mut dyn PageHost) {
    ensure_loaded(ui.ctx());
    let Some(data) = status(ui, p) else {
        return;
    };
    if cleanup_view::is_open(Target::Mine) {
        cleanup_view::page(this, ui, p, &data.items);
        return;
    }
    let mut tab = with(|m| m.tab);
    theme::segmented(
        ui,
        &mut tab,
        &[
            (MineTab::All, "すべて"),
            (MineTab::Groups, "\u{E68E} 共有グループ"),
            (MineTab::Ai, "\u{E6A2} AI から取り込み"),
        ],
    );
    with(|m| m.tab = tab);
    ui.add_space(8.0);
    match tab {
        MineTab::All => all_tab(this, ui, p, &data, host),
        MineTab::Groups => groups_tab(this, ui, p),
        MineTab::Ai => ai_tab(this, ui, p, &data),
    }
}

/// 絞り込みのチップ（押した方を選ぶ）。
fn pick_chip(ui: &mut egui::Ui, p: &Palette, label: &str, on: bool) -> bool {
    toggle_chip(ui, p, label, on).clicked()
}

/// 「✨ AI から取り込み」: 取り込んだ論文を、取り込みのまとまり（AI・調べもの）で絞る。
fn ai_tab(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, data: &MyLibraryResponse) {
    use paper_reader_shared::listing::{in_batch, origin_batches};
    let batches = origin_batches(&data.origins);
    if batches.is_empty() {
        ui.label(
            RichText::new("生成 AI から取り込んだ論文はまだありません。Sheaf の下書きを反映するか、右上の「LLM 連携」からファイルで取り込むと、ここに出ます。")
                .color(p.text),
        );
        return;
    }
    let mut pick = with(|m| m.batch_pick.clone());
    if pick
        .as_ref()
        .is_some_and(|(a, b)| !batches.iter().any(|x| &x.ai == a && &x.purpose == b))
    {
        pick = None;
    }
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("取り込み:")
                .size(crate::theme::caption())
                .color(p.weak),
        );
        if pick_chip(ui, p, "すべて", pick.is_none()) {
            pick = None;
        }
        for b in &batches {
            let on = pick
                .as_ref()
                .is_some_and(|(a, pu)| *a == b.ai && *pu == b.purpose);
            if pick_chip(ui, p, &format!("\u{E6A2} {} {}", b.label(), b.count), on) {
                pick = Some((b.ai.clone(), b.purpose.clone()));
            }
        }
    });
    with(|m| m.batch_pick = pick.clone());
    let query = crate::list_search::field(ui, p, "mine_ai", "題名・著者・タグ・メモで探す");
    let wanted = pick.as_ref().map(|(a, b)| (a.as_str(), b.as_str()));
    let all: Vec<&MyLibraryItem> = data
        .items
        .iter()
        .filter(|i| in_batch(&origins_of(data, &i.paper_id), wanted))
        .collect();
    let items: Vec<&MyLibraryItem> = all
        .iter()
        .copied()
        .filter(|i| item_matches(data, i, &query))
        .collect();
    crate::list_search::count_label(ui, p, items.len(), all.len());
    for item in items {
        item_card(this, ui, p, item);
        ui.add_space(6.0);
    }
}

/// 「👪 共有グループ」: 入っている共有グループに公開された論文を、グループで絞る。
fn groups_tab(this: &SharedRef, ui: &mut egui::Ui, p: &Palette) {
    use paper_reader_shared::listing::{in_group, matches_query};
    use paper_reader_shared::publish::PublishKind;
    crate::members_view::ensure_groups(ui.ctx());
    let groups = crate::members_view::cached_groups();
    if groups.is_empty() {
        ui.label(
            RichText::new("入っている共有グループはありません。グループに入ると、グループに公開された論文がここに並びます。")
                .color(p.text),
        );
        return;
    }
    let mut pick = with(|m| m.group_pick).filter(|g| groups.iter().any(|x| x.id == *g));
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("グループ:")
                .size(crate::theme::caption())
                .color(p.weak),
        );
        if pick_chip(ui, p, "すべてのグループ", pick.is_none()) {
            pick = None;
        }
        for g in &groups {
            if pick_chip(ui, p, &format!("\u{E68E} {}", g.name), pick == Some(g.id)) {
                pick = Some(g.id);
            }
        }
    });
    with(|m| m.group_pick = pick);
    if let Some(g) = pick
        && theme::subtle_button(ui, "\u{E68E} このグループの画面（リンク集など）").clicked()
    {
        crate::groups_view::open_group(this, ui.ctx(), g);
    }
    let query = crate::list_search::field(
        ui,
        p,
        "mine_groups",
        "題名・著者・公開した人・ひとことで探す",
    );
    let all: Vec<_> = this
        .borrow()
        .library
        .shares
        .iter()
        .filter(|e| e.listed && in_group(&e.group_ids, pick))
        .cloned()
        .collect();
    let entries: Vec<_> = all
        .iter()
        .filter(|e| {
            let authors = e.authors.join(" ");
            let groups = e.groups.join(" ");
            matches_query(
                &[&e.title, &authors, &e.owner, &e.note, &e.ref_id, &groups],
                &query,
            )
        })
        .collect();
    crate::list_search::count_label(ui, p, entries.len(), all.len());
    if all.is_empty() {
        ui.label(
            RichText::new(
                "まだありません。論文の「\u{E4D6} 公開する…」で範囲にグループを選ぶと、ここに並びます",
            )
            .size(crate::theme::caption())
            .color(p.weak),
        );
    }
    for e in entries {
        theme::card(ui, |ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(&e.title)
                        .size(crate::theme::body())
                        .strong()
                        .color(p.strong),
                )
                .wrap(),
            );
            let mut meta = format!("{}・{}", e.owner, crate::app::format_time(e.created_at));
            if !e.note.is_empty() {
                meta = format!("{meta}・{}", e.note);
            }
            ui.label(
                RichText::new(meta)
                    .size(crate::theme::caption())
                    .color(p.weak),
            );
            ui.horizontal_wrapped(|ui| {
                for g in &e.groups {
                    theme::chip(ui, &format!("\u{E68E} {g}"), p.accent, p.accent_soft);
                }
            });
            let key = share_key(e);
            tag_row(ui, p, &key);
            ui.horizontal_wrapped(|ui| {
                let can_open = crate::library_view::can_open_shared(e);
                if theme::primary_button(ui, "読む", can_open).clicked() {
                    match e.kind {
                        PublishKind::Pdf => {
                            crate::library_view::open_shared_pdf(this, ui.ctx(), e.ref_id.clone());
                        }
                        _ => state::open_by_id(this, ui.ctx(), &e.ref_id),
                    }
                }
                if e.kind == PublishKind::Paper {
                    mine_button(ui, p, &e.ref_id, &e.title, &e.authors);
                }
            });
        });
        ui.add_space(6.0);
    }
}

/// 文字での絞り込み（題名・著者・タグ・ID・URL・メモ）。
fn item_matches(data: &MyLibraryResponse, i: &MyLibraryItem, query: &str) -> bool {
    let tags = tags_of(data, &i.paper_id).join(" ");
    let authors = i.authors.join(" ");
    let note = crate::note_view::cached_mine(&i.paper_id).unwrap_or_default();
    paper_reader_shared::listing::matches_query(
        &[&i.title, &authors, &tags, &i.paper_id, &i.url, &note],
        query,
    )
}

/// 「すべて」: 登録した論文（タグで絞れる）。
fn all_tab(
    this: &SharedRef,
    ui: &mut egui::Ui,
    p: &Palette,
    data: &MyLibraryResponse,
    host: &mut dyn PageHost,
) {
    let data = data.clone();
    if data.items.is_empty() {
        article_button(ui);
        article_form(ui, p, host);
        if theme::empty_state(
            ui,
            "\u{E46A}",
            "読んだ論文や記事をまとめておけます",
            "検索結果・共有された論文・読んでいる論文の「\u{E46A} マイライブラリ」、記事は「＋ ネット記事」で登録します（共有はしません）",
            Some("論文を探す →"),
        ) {
            crate::library_view::set_view(this, ui.ctx(), crate::library_view::LibraryView::Search);
        }
        return;
    }
    let query = crate::list_search::field(ui, p, "mine", "題名・著者・タグ・メモで探す");
    ui.add_space(2.0);
    // 一覧に足す・受け渡す・減らす操作は、1 行にまとめる
    ui.horizontal_wrapped(|ui| {
        article_button(ui);
        let one_tag = with(|m| (m.filter.len() == 1).then(|| m.filter[0].clone()));
        crate::biblio_view::exchange_menu(ui, p, one_tag.as_deref());
        if theme::subtle_button(ui, "タグの説明")
            .on_hover_text("自分のタグの一覧と説明を見て、直します")
            .clicked()
        {
            crate::library_view::set_view(this, ui.ctx(), crate::library_view::LibraryView::Tags);
        }
        if theme::subtle_button(ui, "整理…")
            .on_hover_text(
                "直近で開いた回数の少ない論文を一覧にして、まとめてマイライブラリから外します",
            )
            .clicked()
        {
            cleanup_view::open(ui.ctx(), Target::Mine);
        }
    });
    article_form(ui, p, host);
    ui.add_space(4.0);
    filter_bar(ui, p, &data);
    ui.add_space(6.0);
    let filter = with(|m| m.filter.clone());
    let items: Vec<_> = data
        .items
        .iter()
        .filter(|i| has_all_tags(&tags_of(&data, &i.paper_id), &filter))
        .filter(|i| item_matches(&data, i, &query))
        .collect();
    crate::list_search::count_label(ui, p, items.len(), data.items.len());
    if items.is_empty() {
        ui.label(
            RichText::new("条件に合う論文はありません")
                .size(crate::theme::body())
                .color(p.weak),
        );
    }
    for item in items {
        item_card(this, ui, p, item);
        ui.add_space(6.0);
    }
}

/// 文字で絞ったマイライブラリ（Sheaf に紐づける論文を選ぶ欄で使う。まだ読んでいなければ None）。
pub fn search(ctx: &egui::Context, query: &str) -> Option<Vec<MyLibraryItem>> {
    ensure_loaded(ctx);
    with(|m| {
        m.data.as_ref().map(|d| {
            d.items
                .iter()
                .filter(|i| item_matches(d, i, query))
                .cloned()
                .collect()
        })
    })
}

/// 論文の文字での絞り込み（タグ・メモも見る。Sheaf の論文の一覧で使う）。
pub fn matches_item(item: &MyLibraryItem, query: &str) -> bool {
    with(|m| match &m.data {
        Some(d) => item_matches(d, item, query),
        None => item_matches(&MyLibraryResponse::default(), item, query),
    })
}

/// マイライブラリの論文・記事 1 件のカード。
fn item_card(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, item: &MyLibraryItem) {
    paper_card(this, ui, p, item, "登録", |ui| {
        if theme::confirm_button(
            ui,
            ("mylib_remove", item.paper_id.as_str()),
            "マイライブラリから外す",
            "本当に外す",
            "付けたタグは残ります",
            true,
        ) {
            let id = item.paper_id.clone();
            send(
                ui.ctx(),
                async move { crate::api::delete_my_library(&id).await },
            );
            ui.close();
        }
    });
}

/// 論文・記事 1 件のカード（題名・著者・タグ・メモ・Sheaf・読む）。`verb` は日付の前の語、`menu` は「…」の中身。
pub fn paper_card(
    this: &SharedRef,
    ui: &mut egui::Ui,
    p: &Palette,
    item: &MyLibraryItem,
    verb: &str,
    menu: impl FnOnce(&mut egui::Ui),
) {
    {
        theme::card(ui, |ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(&item.title)
                        .size(crate::theme::body())
                        .strong()
                        .color(p.strong),
                )
                .wrap(),
            );
            let mut meta = crate::app::format_time(item.added_at);
            if !item.url.is_empty() {
                meta = format!("\u{E288} {}・{verb} {meta}", article_host(&item.url));
            } else if !item.authors.is_empty() {
                let mut a = item
                    .authors
                    .iter()
                    .take(3)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ");
                if item.authors.len() > 3 {
                    a.push_str(" ほか");
                }
                meta = format!("{a}・{verb} {meta}");
            }
            ui.label(
                RichText::new(meta)
                    .size(crate::theme::caption())
                    .color(p.weak),
            );
            tag_row(ui, p, &item.paper_id);
            crate::note_view::note_box(ui, p, &item.paper_id, false);
            ui.horizontal_wrapped(|ui| {
                // ネット記事はブラウザーの新しいタブで開く（#94）
                let label = if item.url.is_empty() {
                    "読む"
                } else {
                    "↗ 開く"
                };
                if theme::primary_button(ui, label, true).clicked() {
                    open_item(this, ui.ctx(), item);
                }
                crate::sheaf_view::paper_menu(ui, &item.paper_id, &item.title, &item.authors);
                theme::more_menu(ui, menu);
            });
        });
    }
}

/// 「🏷 タグで探す」: 自分のタグの一覧（説明つき）と、選んだタグを持つ論文（マイライブラリと共有された論文）。
pub fn tags_view(this: &SharedRef, ui: &mut egui::Ui, p: &Palette) {
    ensure_loaded(ui.ctx());
    let Some(data) = status(ui, p) else {
        return;
    };
    if data.tags.is_empty() {
        theme::empty_state(
            ui,
            "\u{E478}",
            "まだタグがありません",
            "マイライブラリや共有された論文の「\u{E478} タグを付ける」で付けられます",
            None,
        );
        return;
    }
    filter_bar(ui, p, &data);
    let filter = with(|m| m.filter.clone());
    if filter.is_empty() {
        ui.add_space(6.0);
        ui.label(
            RichText::new("タグの一覧")
                .size(crate::theme::body())
                .strong()
                .color(p.strong),
        );
        for t in &data.tags {
            note_card(ui, p, &t.name, &t.description);
        }
        return;
    }
    // 選んだタグをすべて持つ論文: マイライブラリの論文と、共有された論文（PDF も）
    let shares = this.borrow().library.shares.clone();
    let mut rows: Vec<(String, String, Option<Open>)> = Vec::new();
    for (key, tags) in &data.item_tags {
        if !has_all_tags(tags, &filter) {
            continue;
        }
        if let Some(item) = data.items.iter().find(|i| &i.paper_id == key) {
            let title = if item.url.is_empty() {
                item.title.clone()
            } else {
                format!("\u{E288} {}", item.title)
            };
            rows.push((key.clone(), title, Some(Open::Item(item.clone()))));
        } else if let Some(e) = shares.iter().find(|e| share_key(e) == *key) {
            let open = (e.kind == paper_reader_shared::publish::PublishKind::Paper)
                .then(|| Open::Paper(e.ref_id.clone()));
            rows.push((key.clone(), format!("\u{E4D6} {}", e.title), open));
        }
    }
    ui.add_space(6.0);
    ui.label(
        RichText::new(format!(
            "{} 件（マイライブラリと共有された論文から）",
            rows.len()
        ))
        .size(crate::theme::caption())
        .color(p.weak),
    );
    for (key, title, open) in rows {
        theme::card(ui, |ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(&title)
                        .size(crate::theme::body())
                        .color(p.strong),
                )
                .wrap(),
            );
            tag_row(ui, p, &key);
            if let Some(open) = open
                && theme::primary_button(ui, "読む", true).clicked()
            {
                match open {
                    Open::Item(item) => open_item(this, ui.ctx(), &item),
                    Open::Paper(id) => state::open_by_id(this, ui.ctx(), &id),
                }
            }
        });
        ui.add_space(6.0);
    }
}

/// タグで探した行の「読む」の先。
enum Open {
    /// マイライブラリの論文・記事
    Item(MyLibraryItem),
    /// 共有された論文
    Paper(String),
}

/// マイライブラリの 1 件を開く（論文は読む画面、ネット記事はブラウザーの新しいタブ。#94）。
fn open_item(this: &SharedRef, ctx: &egui::Context, item: &MyLibraryItem) {
    if item.url.is_empty() {
        state::open_by_id(this, ctx, &item.paper_id);
    } else {
        // https の記事の URL だけを開く（登録のときと同じ確かめ方）
        match normalize_article_url(&item.url) {
            Ok(url) => ctx.open_url(egui::OpenUrl::new_tab(url)),
            Err(_) => with(|m| m.article_error = Some("この記事の URL は開けません".into())),
        }
    }
}

/// 記事の URL のホスト名（一覧に出す）。
pub fn article_host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    rest.split(['/', '?', '#']).next().unwrap_or(rest)
}

/// ネット記事の登録欄を開くボタン（#124。ふだんは欄を出さない）。
fn article_button(ui: &mut egui::Ui) {
    if theme::subtle_button(ui, "＋ ネット記事").clicked() {
        with(|m| {
            m.article_open = !m.article_open;
            m.article_error = None;
        });
    }
}

/// ネット記事の登録欄（#79）: URL（と題名）を入れて登録する。サーバーは記事を取得しない。
///
/// 欄は canvas に重ねた HTML の入力欄（#115）。canvas に描いた欄では、iPhone で URL を貼り付けられない。
fn article_form(ui: &mut egui::Ui, p: &Palette, host: &mut dyn PageHost) {
    if !with(|m| m.article_open) {
        return;
    }
    let ctx = ui.ctx().clone();
    ui.add_space(6.0);
    let mut close = false;
    let url = search_input::value(Field::ArticleUrl);
    let title = search_input::value(Field::ArticleTitle);
    let mut error = with(|m| m.article_error.clone());
    let mut submit = false;
    theme::card(ui, |ui| {
        ui.label(
            RichText::new("記事の URL を登録します。一覧の「↗ 開く」で新しいタブに開きます（記事の中身は保存しません）")
                .size(crate::theme::caption())
                .color(p.weak),
        );
        submit |= article_field(ui, host, Field::ArticleUrl, &url, ARTICLE_URL_HINT);
        submit |= article_field(ui, host, Field::ArticleTitle, &title, ARTICLE_TITLE_HINT);
        ui.horizontal_wrapped(|ui| {
            submit |= theme::primary_button(ui, "登録", !url.trim().is_empty()).clicked();
            close = theme::subtle_button(ui, "やめる").clicked();
            if let Some(e) = &error {
                ui.label(
                    RichText::new(e)
                        .size(crate::theme::caption())
                        .color(p.error),
                );
            }
        });
    });
    if submit && !url.trim().is_empty() {
        match normalize_article_url(&url) {
            Ok(u) => {
                let req = MyLibraryPut {
                    paper_id: String::new(),
                    title: title.trim().to_string(),
                    authors: Vec::new(),
                    url: u,
                };
                let known = with(|m| {
                    m.data
                        .as_ref()
                        .is_some_and(|d| d.items.iter().any(|x| x.url == req.url))
                });
                send(&ctx, async move { crate::api::put_my_library(&req).await });
                search_input::set_value(Field::ArticleUrl, "");
                search_input::set_value(Field::ArticleTitle, "");
                error = known.then(|| {
                    "この URL は登録してありました（題名を入れたときは、新しい題名にしました）"
                        .to_string()
                });
            }
            Err(e) => error = Some(e),
        }
    }
    with(|m| {
        // 登録できたら閉じる（知らせがあるときは、読めるように残す）
        m.article_open = !close && (error.is_some() || !submit);
        m.article_error = error;
    });
}

/// 登録欄の 1 行。Enter が押されたら true。
fn article_field(
    ui: &mut egui::Ui,
    host: &mut dyn PageHost,
    field: Field,
    text: &str,
    hint: &str,
) -> bool {
    let height = ARTICLE_FIELD_HEIGHT * theme::text_scale().max(1.0);
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), height),
        egui::Sense::hover(),
    );
    host.overlay(ui, field, rect, text, hint);
    // キーボードが出て隠れたら、見える位置まで送る（theme::keep_visible と同じ）
    if search_input::has_focus(field) && !ui.clip_rect().contains_rect(rect) {
        ui.scroll_to_rect(rect, Some(egui::Align::Center));
    }
    search_input::take_submitted(field)
}

/// 共有された論文のタグのキー（論文は版なしの ID、PDF は `pdf:<共有キー>`）。
pub fn share_key(e: &paper_reader_shared::publish::SharedEntry) -> String {
    match e.kind {
        paper_reader_shared::publish::PublishKind::Paper => {
            paper_reader_shared::library::arxiv_base_id(&e.ref_id)
                .unwrap_or(&e.ref_id)
                .to_string()
        }
        paper_reader_shared::publish::PublishKind::Pdf => {
            paper_reader_shared::mylib::pdf_tag_key(&e.ref_id)
        }
    }
}
