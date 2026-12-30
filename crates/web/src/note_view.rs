//! 論文のメモ（#84）の欄。読んでいる論文の見出しの下と、マイライブラリの各論文に置く。
//!
//! - 「📝 メモ」を押すと開き、自分のメモを書く・直す・消す。「共有する」にすると、ログインしている全員が
//!   同じ論文のメモの欄で読める（書いた人の名前と日時つき）
//! - ほかの人が共有したメモは、自分のメモの下に新しい順で並べる（読むだけ）
//! - データは鍵（版なしの論文 ID など）ごとに画面の中で持ち、開いたときに読む。書いたら応答で置き換える
//! - メモは Markdown（#86）。書く欄の上の簡易エディタ（太字・見出し・箇条書き・引用・コード・リンク）で記号を入れ、
//!   「👁 プレビュー」で見た目を確かめられる。表示は egui_commonmark（画像は読み込まない。リンクは http・https だけ開く）

use std::cell::RefCell;
use std::collections::HashMap;

use eframe::egui::{self, RichText};
use egui::text::CCursor;
use egui::text_selection::CCursorRange;
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};
use paper_reader_shared::note::{
    MAX_NOTE_CHARS, MdAction, NotePut, NotesResponse, PaperNote, apply_markdown, is_safe_link,
    note_preview,
};

use crate::theme::{self, Palette};

/// 閉じているときに出す、自分のメモの頭の文字数
const PREVIEW_CHARS: usize = 60;

#[derive(Default)]
struct Entry {
    data: Option<NotesResponse>,
    loading: bool,
    error: Option<String>,
    open: bool,
    /// 編集中の本文と「共有する」（None なら編集していない）
    draft: Option<(String, bool)>,
    /// 編集中にプレビューを見ている
    preview: bool,
}

thread_local! {
    static NOTES: RefCell<HashMap<String, Entry>> = RefCell::new(HashMap::new());
    /// Markdown の表示のキャッシュ（メモの欄すべてで共有）
    static MARKDOWN: RefCell<CommonMarkCache> = RefCell::new(CommonMarkCache::default());
}

/// メモの Markdown を描く。メモはほかの人も書くので、押されたリンクは http・https のものだけを開く
/// （`javascript:` などは開かない）。
fn markdown(ui: &mut egui::Ui, id: impl std::hash::Hash + std::fmt::Debug, body: &str) {
    ui.push_id(id, |ui| {
        MARKDOWN.with(|c| {
            let body = paper_reader_shared::normalize_math_delimiters(body);
            CommonMarkViewer::new()
                .render_math_fn(Some(&crate::math_view::show))
                .show(ui, &mut c.borrow_mut(), &body);
        });
    });
    ui.ctx().output_mut(|o| {
        o.commands.retain(|c| match c {
            egui::OutputCommand::OpenUrl(u) => is_safe_link(&u.url),
            _ => true,
        });
    });
}

thread_local! {
    /// 自分のメモがある論文（マイライブラリの一覧と一緒に届く。まだなら None）
    static NOTED: RefCell<Option<std::collections::HashSet<String>>> = const { RefCell::new(None) };
}

/// 一覧と一緒に届いた「メモがある論文」を覚える（開く前から、メモがあると分かるように）。
pub fn set_noted(keys: &[String]) {
    NOTED.with(|n| *n.borrow_mut() = Some(keys.iter().cloned().collect()));
}

/// 取り込みなどでメモが変わったかもしれないので、読み直させる（書きかけのものは残す）。
pub fn mark_stale() {
    NOTES.with(|n| {
        for e in n.borrow_mut().values_mut().filter(|e| e.draft.is_none()) {
            e.data = None;
            e.error = None;
        }
    });
}

/// まだ読んでいないメモの見出し。
fn unread_label(key: &str) -> &'static str {
    match NOTED.with(|n| n.borrow().as_ref().map(|s| s.contains(key))) {
        Some(true) => "\u{E34C} メモあり",
        Some(false) => "\u{E34C} メモを書く",
        None => "\u{E34C} メモ",
    }
}

fn with<R>(key: &str, f: impl FnOnce(&mut Entry) -> R) -> R {
    NOTES.with(|n| f(n.borrow_mut().entry(key.to_string()).or_default()))
}

fn load(ctx: &egui::Context, key: &str) {
    with(key, |e| e.loading = true);
    let key = key.to_string();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::fetch_notes(&key).await;
        apply(&key, result, false);
        ctx.request_repaint();
    });
}

fn save(ctx: &egui::Context, key: &str, body: String, shared: bool) {
    with(key, |e| e.loading = true);
    let req = NotePut {
        key: key.to_string(),
        body,
        shared,
    };
    let key = key.to_string();
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::put_note(&req).await;
        apply(&key, result, true);
        ctx.request_repaint();
    });
}

/// 応答を反映する。保存に成功したら編集を閉じる（失敗なら入力を残す）。
fn apply(key: &str, result: Result<NotesResponse, String>, saved: bool) {
    with(key, |e| {
        e.loading = false;
        match result {
            Ok(d) => {
                e.data = Some(d);
                e.error = None;
                if saved {
                    e.draft = None;
                }
            }
            Err(err) => e.error = Some(err),
        }
    });
}

/// 読み込んである、`key` の自分のメモ（#96 の QR で運ぶ）。
pub fn cached_mine(key: &str) -> Option<String> {
    NOTES.with(|n| {
        n.borrow()
            .get(key)
            .and_then(|e| e.data.as_ref())
            .and_then(|d| d.mine.as_ref())
            .map(|m| m.body.clone())
    })
}

/// メモの欄。`eager` なら閉じていても読んでおく（自分のメモの頭を見せるため。一覧では false）。
pub fn note_box(ui: &mut egui::Ui, p: &Palette, key: &str, eager: bool) {
    let (open, need) = with(key, |e| {
        let need = e.data.is_none() && !e.loading && e.error.is_none() && (eager || e.open);
        (e.open, need)
    });
    if need {
        load(ui.ctx(), key);
    }
    let (loaded, mine, shared_count) = with(key, |e| {
        let d = e.data.as_ref();
        (
            d.is_some(),
            d.and_then(|d| d.mine.clone()),
            d.map(|d| d.shared.len()).unwrap_or(0),
        )
    });
    ui.horizontal_wrapped(|ui| {
        let label = match (&mine, shared_count) {
            _ if !loaded => unread_label(key).to_string(),
            (Some(_), 0) => "\u{E34C} メモ".to_string(),
            (Some(_), n) => format!("\u{E34C} メモ・共有 {n}"),
            (None, 0) => "\u{E34C} メモを書く".to_string(),
            (None, n) => format!("\u{E34C} 共有メモ {n}"),
        };
        if ui
            .add(egui::Button::selectable(
                open,
                RichText::new(label).size(crate::theme::caption()),
            ))
            .on_hover_text("この論文に自分のメモを書きます。共有すると、ほかの人もここで読めます")
            .clicked()
        {
            with(key, |e| {
                e.open = !open;
                // 「メモを書く」と出ているなら、そのまま書き始める
                if e.open && loaded && mine.is_none() && shared_count == 0 && e.draft.is_none() {
                    e.draft = Some((String::new(), false));
                    e.preview = false;
                }
            });
        }
        if !open && let Some(m) = &mine {
            let head = note_preview(&m.body, PREVIEW_CHARS);
            ui.label(
                RichText::new(head)
                    .size(crate::theme::caption())
                    .color(p.weak),
            );
        }
    });
    if open {
        body(ui, p, key);
    }
}

fn body(ui: &mut egui::Ui, p: &Palette, key: &str) {
    let ctx = ui.ctx().clone();
    let (data, loading, error, mut draft, preview) = with(key, |e| {
        (
            e.data.clone(),
            e.loading,
            e.error.clone(),
            e.draft.clone(),
            e.preview,
        )
    });
    theme::card(ui, |ui| {
        if let Some(err) = &error {
            ui.label(
                RichText::new(err)
                    .size(crate::theme::caption())
                    .color(p.error),
            );
        }
        let Some(data) = data else {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("メモを読み込み中…").color(p.weak));
            });
            return;
        };
        match draft.as_mut() {
            Some((text, shared)) => {
                editor(ui, p, key, text, shared, loading, preview, &ctx);
                with(key, |e| {
                    if e.draft.is_some() {
                        e.draft = Some((text.clone(), *shared));
                    }
                });
            }
            None => mine_view(ui, p, key, data.mine.as_ref(), loading, &ctx),
        }
        if !data.shared.is_empty() {
            ui.add_space(6.0);
            ui.label(
                RichText::new(format!(
                    "\u{E4D6} ほかの人の共有メモ（{}）",
                    data.shared.len()
                ))
                .size(crate::theme::caption())
                .color(p.weak),
            );
            for n in &data.shared {
                shared_note(ui, p, n);
            }
        }
    });
}

/// 自分のメモ（書いていなければ「書く」）。
fn mine_view(
    ui: &mut egui::Ui,
    p: &Palette,
    key: &str,
    mine: Option<&PaperNote>,
    loading: bool,
    ctx: &egui::Context,
) {
    let Some(m) = mine else {
        if theme::subtle_button(ui, "\u{E3B4} メモを書く").clicked() {
            with(key, |e| {
                e.draft = Some((String::new(), false));
                e.preview = false;
            });
        }
        return;
    };
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("自分のメモ")
                .size(crate::theme::caption())
                .strong()
                .color(p.strong),
        );
        if m.shared {
            theme::chip(ui, "共有中", p.ok, p.ok.gamma_multiply(0.15));
        } else {
            theme::chip(ui, "自分だけ", p.weak, p.accent_soft);
        }
        ui.label(
            RichText::new(crate::app::format_time(m.updated_at))
                .size(crate::theme::caption())
                .color(p.weak),
        );
    });
    markdown(ui, ("note_mine", key), &m.body);
    ui.horizontal(|ui| {
        if theme::subtle_button(ui, "\u{E3B4} 直す").clicked() {
            with(key, |e| {
                e.draft = Some((m.body.clone(), m.shared));
                e.preview = false;
            });
        }
        let share_label = if m.shared {
            "共有をやめる"
        } else {
            "\u{E4D6} 共有する"
        };
        if ui
            .add_enabled(
                !loading,
                egui::Button::new(RichText::new(share_label).size(crate::theme::caption())),
            )
            .on_hover_text("共有すると、ログインしている全員がこの論文のメモの欄で読めます")
            .clicked()
        {
            save(ctx, key, m.body.clone(), !m.shared);
        }
        if theme::confirm_delete_button(
            ui,
            ("note_delete", key),
            "\u{E4A6} 削除",
            "このメモを削除します（共有していたら、ほかの人からも見えなくなります）。",
            !loading,
        ) {
            save(ctx, key, String::new(), false);
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn editor(
    ui: &mut egui::Ui,
    p: &Palette,
    key: &str,
    text: &mut String,
    shared: &mut bool,
    loading: bool,
    preview: bool,
    ctx: &egui::Context,
) {
    let edit_id = egui::Id::unique(("note_edit", key));
    ui.horizontal_wrapped(|ui| {
        let mut show = preview;
        if theme::segmented(
            ui,
            &mut show,
            &[(false, "\u{E3B4} 書く"), (true, "\u{E220} プレビュー")],
        ) {
            with(key, |e| e.preview = show);
        }
        if !preview {
            ui.separator();
            toolbar(ui, edit_id, text);
        }
    });
    if preview {
        egui::Frame::new()
            .stroke(egui::Stroke::new(1.0, p.card_stroke))
            .corner_radius(6.0)
            .inner_margin(egui::Margin::symmetric(8, 6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                if text.trim().is_empty() {
                    ui.label(RichText::new("（まだ何も書いていません）").color(p.weak));
                } else {
                    markdown(ui, ("note_preview", key), text);
                }
            });
    } else {
        theme::add_text_edit(
            ui,
            crate::text_field::TextField::multiline(text)
                .id(edit_id)
                .hint_text(
                    "この論文についてのメモ（Markdown が使えます: **太字**、## 見出し、- 箇条書き など）",
                )
                .desired_rows(5)
                .desired_width(f32::INFINITY)
                .char_limit(MAX_NOTE_CHARS),
        );
    }
    ui.checkbox(
        shared,
        "\u{E4D6} 共有する（ログインしている全員が読めます）",
    );
    ui.horizontal(|ui| {
        let blank = text.trim().is_empty();
        if theme::primary_button(ui, "保存", !loading && !blank).clicked() {
            save(ctx, key, text.clone(), *shared);
        }
        if theme::subtle_button(ui, "やめる").clicked() {
            with(key, |e| {
                e.draft = None;
                e.preview = false;
            });
        }
        if loading {
            ui.spinner();
        }
        ui.label(
            RichText::new(format!("{} / {MAX_NOTE_CHARS}", text.chars().count()))
                .size(crate::theme::caption())
                .color(p.weak),
        );
    });
}

/// 簡易 Markdown エディタのボタン。押したら、書く欄の選択（無ければカーソルの位置）に記号を付けて選び直す。
fn toolbar(ui: &mut egui::Ui, edit_id: egui::Id, text: &mut String) {
    let mut chosen = None;
    for action in MdAction::ALL {
        let (label, tip) = md_button(action);
        if ui
            .add(egui::Button::new(RichText::new(label).size(crate::theme::caption())).small())
            .on_hover_text(tip)
            .clicked()
        {
            chosen = Some(action);
        }
    }
    let Some(action) = chosen else {
        return;
    };
    let ctx = ui.ctx().clone();
    let mut state = egui::TextEdit::load_state(&ctx, edit_id).unwrap_or_default();
    let end = text.chars().count();
    let sel = crate::text_field::selection(edit_id, text).unwrap_or_else(|| {
        state
            .cursor
            .char_range()
            .map_or((end, end), |r| (r.secondary.index.0, r.primary.index.0))
    });
    let (new_text, (a, b)) = apply_markdown(text, sel, action);
    if new_text.chars().count() > MAX_NOTE_CHARS {
        return;
    }
    *text = new_text;
    // スマホの HTML の欄（#117）なら、そこに選択を置き直す
    if crate::text_field::select(edit_id, a, b) {
        return;
    }
    state
        .cursor
        .set_char_range(Some(CCursorRange::two(CCursor::new(a), CCursor::new(b))));
    state.store(&ctx, edit_id);
    ctx.memory_mut(|m| m.request_focus(edit_id));
}

fn md_button(action: MdAction) -> (&'static str, &'static str) {
    match action {
        MdAction::Bold => ("B", "太字（**文字**）"),
        MdAction::Italic => ("I", "斜体（*文字*）"),
        MdAction::Heading => ("H", "見出し（## ）"),
        MdAction::Bullet => ("•", "箇条書き（- ）"),
        MdAction::Numbered => ("1.", "番号付きの箇条書き（1. ）"),
        MdAction::Quote => ("引用", "引用（> ）"),
        MdAction::Code => ("</>", "コード（`文字`）"),
        MdAction::Link => ("\u{E2E2}", "リンク（[文字](https://…)）"),
    }
}

fn shared_note(ui: &mut egui::Ui, p: &Palette, n: &PaperNote) {
    ui.add_space(4.0);
    egui::Frame::new()
        .fill(p.accent_soft)
        .corner_radius(6.0)
        .inner_margin(egui::Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!("\u{E4C2} {}", n.author))
                        .size(crate::theme::caption())
                        .strong(),
                );
                ui.label(
                    RichText::new(crate::app::format_time(n.updated_at))
                        .size(crate::theme::caption())
                        .color(p.weak),
                );
            });
            markdown(ui, ("note_shared", &n.author, n.updated_at), &n.body);
        });
}
