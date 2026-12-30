//! 比較表・下書きの引用を照らすために、手元に無い論文の本文を裏で 1 本ずつ取り込む。
//!
//! - 取り込むと、サーバーがその論文の引用を照らし直す。画面は、まとまった分ごとに読み直す
//! - HTML の全文が無い論文と PDF は、開いたときに取り込む（ここでは待たない）

use std::cell::RefCell;
use std::collections::HashSet;

use eframe::egui::{self, RichText};
use paper_reader_shared::sheaf_body::{QuoteCheck, SheafCell};

use crate::state::SharedRef;
use crate::theme::{self, Palette};

/// 続けて取りに行くときの間（ミリ秒）。論文のサイトに負担をかけない
const PAUSE_MS: i32 = 800;
/// この本数ごとに、照らした結果を画面に出す
const REFRESH_EVERY: usize = 5;

#[derive(Default)]
struct State {
    reading: bool,
    /// この画面で取り込んだ論文（照らし直した結果を読むまで、もう一度は取りに行かない）
    done: HashSet<String>,
    failed: HashSet<String>,
    fresh: usize,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

/// 本文が無くて照らせていない論文があれば取り込み、進み具合を出す（毎フレーム呼ぶ）。
pub fn show(
    this: &SharedRef,
    ui: &mut egui::Ui,
    p: &Palette,
    cells: &[SheafCell],
    title: &dyn Fn(&str) -> String,
) {
    let mut missing: Vec<&str> = Vec::new();
    for c in cells.iter().filter(|c| c.check == QuoteCheck::NoText) {
        if !missing.contains(&c.paper.as_str()) {
            missing.push(&c.paper);
        }
    }
    if missing.is_empty() {
        return;
    }
    let (left, closed): (Vec<&str>, Vec<&str>) = with(|s| {
        missing
            .iter()
            .filter(|k| !s.done.contains(**k))
            .partition(|k| !k.starts_with("pdf:") && !s.failed.contains(**k))
    });
    if let Some(key) = left.first() {
        if !with(|s| std::mem::replace(&mut s.reading, true)) {
            fetch(ui.ctx(), key.to_string(), title(key), left.len() == 1);
        }
        ui.horizontal_wrapped(|ui| {
            ui.add(egui::Spinner::new().size(theme::body()));
            ui.label(
                RichText::new(format!(
                    "原文を読み込んで、引用を照らしています（残り {} 本）",
                    left.len()
                ))
                .size(theme::caption())
                .color(p.weak),
            );
        });
    }
    if !closed.is_empty() {
        let head = format!(
            "全文を自動で読み込めない論文 {} 本（開くと、引用を照らします）",
            closed.len()
        );
        egui::CollapsingHeader::new(RichText::new(head).size(theme::caption()).color(p.weak))
            .id_salt("quote_closed")
            .show(ui, |ui| {
                for key in closed {
                    if theme::subtle_button(ui, &format!("{} を開く", title(key))).clicked() {
                        crate::library_view::close(this, ui.ctx());
                        crate::state::open_by_id(this, ui.ctx(), key);
                    }
                }
            });
    }
}

fn fetch(ctx: &egui::Context, key: String, title: String, last: bool) {
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let r = crate::sheaf_chat_view::read_body(&key, &title).await;
        let refresh = with(|s| {
            match r {
                Ok(()) => {
                    s.done.insert(key);
                    s.fresh += 1;
                }
                Err(e) => {
                    log::info!("本文を取り込めません（{key}）: {e}");
                    s.failed.insert(key);
                }
            }
            let due = s.fresh >= REFRESH_EVERY || (last && s.fresh > 0);
            if due {
                s.fresh = 0;
            }
            due
        });
        if refresh {
            crate::sheaf_detail::mark_stale();
        }
        ctx.request_repaint();
        crate::doc_text::sleep(PAUSE_MS).await;
        with(|s| s.reading = false);
        ctx.request_repaint();
    });
}
