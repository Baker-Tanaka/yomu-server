//! 一覧の上の「🔎 文字で探す」欄（#99）。マイライブラリ・後で読む・共有された論文で使う。
//! 検索語は一覧ごとに画面の中で覚える（別の一覧へ移って戻っても残る）。絞り込みの決まりは shared の `listing::matches_query`。

use std::cell::RefCell;
use std::collections::HashMap;

use eframe::egui::{self, RichText};

use crate::theme::{self, Palette};

thread_local! {
    static QUERIES: RefCell<HashMap<&'static str, String>> = RefCell::new(HashMap::new());
}

/// 欄を描き、今の検索語を返す。`key` は一覧の名前（欄ごとに別の語を覚える）。
pub fn field(ui: &mut egui::Ui, p: &Palette, key: &'static str, hint: &str) -> String {
    let mut text = QUERIES.with(|q| q.borrow().get(key).cloned().unwrap_or_default());
    ui.horizontal(|ui| {
        theme::add_text_edit(
            ui,
            crate::text_field::TextField::singleline(&mut text)
                .id_salt(("list_search", key))
                .hint_text(format!("\u{E30C} {hint}"))
                .desired_width((ui.available_width() - 70.0).clamp(120.0, 420.0)),
        );
        if !text.is_empty()
            && theme::subtle_button(ui, "✕")
                .on_hover_text("検索語を消す")
                .clicked()
        {
            text.clear();
        }
    });
    QUERIES.with(|q| {
        q.borrow_mut().insert(key, text.clone());
    });
    // 空白だけなら絞り込まない
    let _ = p;
    text
}

/// 「N / M 件」（絞り込んでいるときだけ「N / M」）の小さな表示。
pub fn count_label(ui: &mut egui::Ui, p: &Palette, shown: usize, total: usize) {
    let text = if shown == total {
        format!("{total} 件")
    } else {
        format!("{shown} / {total} 件（絞り込み中）")
    };
    ui.label(
        RichText::new(text)
            .size(crate::theme::caption())
            .color(p.weak),
    );
}
