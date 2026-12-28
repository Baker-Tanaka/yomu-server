//! 組版を保った PDF の翻訳（サーバーに BabelDOC があるときだけ出す）。

use std::cell::RefCell;

use eframe::egui::{self, RichText};
use paper_reader_shared::pdf::{LayoutJobState, LayoutStatus};

use crate::theme::{self, Palette};

const POLL_MS: i32 = 5_000;

#[derive(Default)]
struct State {
    status: Option<LayoutStatus>,
    loading: bool,
    error: Option<String>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

fn running(s: &LayoutStatus) -> bool {
    s.job
        .as_ref()
        .is_some_and(|j| j.state == LayoutJobState::Running)
}

/// 様子を読む。動いていれば、終わるまで見に行く。`start` なら、その PDF の翻訳を始めてから。
fn follow(ctx: &egui::Context, start: Option<i64>) {
    with(|s| {
        s.loading = true;
        s.error = None;
    });
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let mut r = match start {
            Some(id) => crate::api::start_layout_translate(id).await,
            None => crate::api::fetch_layout_status().await,
        };
        loop {
            let more = match r {
                Ok(st) => {
                    let more = running(&st);
                    with(|s| s.status = Some(st));
                    more
                }
                Err(e) => {
                    with(|s| {
                        s.error = Some(e);
                        s.status.get_or_insert_with(LayoutStatus::default);
                    });
                    false
                }
            };
            ctx.request_repaint();
            if !more {
                break;
            }
            crate::doc_text::sleep(POLL_MS).await;
            r = crate::api::fetch_layout_status().await;
        }
        crate::pdf_view::mark_list_stale();
        with(|s| s.loading = false);
        ctx.request_repaint();
    });
}

pub fn section(ui: &mut egui::Ui, p: &Palette, pdf_id: i64) {
    let (status, loading, error) = with(|s| (s.status.clone(), s.loading, s.error.clone()));
    let Some(status) = status else {
        if !loading {
            follow(ui.ctx(), None);
        }
        return;
    };
    if !status.available {
        return;
    }
    ui.add_space(6.0);
    theme::card(ui, |ui| {
        ui.label(
            RichText::new("組版を保った対訳 PDF")
                .strong()
                .color(p.strong),
        );
        let note = |ui: &mut egui::Ui, t: &str| {
            ui.label(RichText::new(t).size(theme::caption()).color(p.weak));
        };
        note(
            ui,
            "図・数式・段組みをそのまま残し、原文と訳を並べた PDF を作って「PDF」に加えます。1 ページに 2 分ほどかかります",
        );
        match &status.job {
            Some(j) if j.state == LayoutJobState::Running => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    note(
                        ui,
                        &format!(
                            "「{}」を翻訳しています（問い合わせ {} 回）",
                            j.title, j.calls
                        ),
                    );
                });
            }
            job => {
                match job {
                    Some(j) if j.state == LayoutJobState::Done => {
                        note(ui, &format!("「{}（対訳）」を PDF に加えました", j.title));
                    }
                    Some(j) => {
                        ui.label(RichText::new(&j.message).color(p.error));
                    }
                    None => {}
                }
                if theme::secondary_button(ui, "この PDF の対訳を作る").clicked() {
                    follow(ui.ctx(), Some(pdf_id));
                }
            }
        }
        if let Some(e) = error {
            ui.label(RichText::new(e).color(p.error));
        }
    });
}
