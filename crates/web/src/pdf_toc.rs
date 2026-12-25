//! PDF の目次と残りの読書時間（#91）。HTML の論文の目次（toc.rs）と同じく、章・節へ移れ、残りの時間を見積もる。
//!
//! - 目次とページごとの語数は Worker が全ページの文字から作る（`WorkerRequest::Outline`。最初のページを描いてから頼む）
//! - 読んだ位置は「いちばん上に見えているページの前までの語数 + そのページの見えている割合」で数える
//! - ペースは HTML と同じ計算（`paper_reader_shared::reading`。直近 5 分）

use eframe::egui::{self, RichText};
use paper_reader_shared::pdf_outline::{OutlineEntry, words_read};
use paper_reader_shared::pdf_render::WorkerRequest;
use paper_reader_shared::reading::{PaceSample, pace_wpm, prune_samples, remaining_minutes};

use crate::theme::Palette;

/// 読んだ位置を記録する間隔の下限（ミリ秒）
const SAMPLE_INTERVAL_MS: f64 = 1_000.0;
/// 目次の一覧の高さの上限（px）
const LIST_MAX_HEIGHT: f32 = 420.0;

#[derive(Default)]
enum Outline {
    #[default]
    None,
    Pending(u64),
    Ready {
        entries: Vec<OutlineEntry>,
        words: Vec<u32>,
    },
    Failed,
}

/// 1 つの PDF の目次と読んだ位置の記録。
#[derive(Default)]
pub(crate) struct Reading {
    outline: Outline,
    samples: Vec<PaceSample>,
    last_sample_ms: f64,
}

impl Reading {
    /// まだ目次を頼んでいないか。
    pub(crate) fn needs_request(&self) -> bool {
        matches!(self.outline, Outline::None)
    }

    /// 目次を頼む（`req` は要求の番号）。
    pub(crate) fn request(&mut self, doc: u32, req: u64) {
        self.outline = Outline::Pending(req);
        crate::pdf_engine::send(&WorkerRequest::Outline { doc, req }, None);
    }

    /// Worker から目次が届いた。頼んだものでなければ捨てる。
    pub(crate) fn on_outline(&mut self, req: u64, entries: Vec<OutlineEntry>, words: Vec<u32>) {
        if matches!(self.outline, Outline::Pending(r) if r == req) {
            self.outline = Outline::Ready { entries, words };
        }
    }

    /// 頼んだ目次が作れなかった（Worker が止まったときは `req` を None で）。
    pub(crate) fn on_failed(&mut self, req: Option<u64>) {
        if matches!(self.outline, Outline::Pending(r) if req.is_none_or(|q| q == r)) {
            self.outline = Outline::Failed;
        }
    }

    /// 読んでいる位置（`page` は 0 から、`frac` はそのページの読んだ割合）を記録する。
    pub(crate) fn sample(&mut self, now_ms: f64, page: usize, frac: f32) {
        let Outline::Ready { words, .. } = &self.outline else {
            return;
        };
        if now_ms - self.last_sample_ms < SAMPLE_INTERVAL_MS {
            return;
        }
        self.last_sample_ms = now_ms;
        self.samples.push(PaceSample {
            t_ms: now_ms,
            words: words_read(words, page, frac),
        });
        prune_samples(&mut self.samples, now_ms);
    }

    /// 道具の行に出す残り時間（目次ができる前は None）と、説明。
    pub(crate) fn eta(&self, now_ms: f64) -> Option<(String, String)> {
        let Outline::Ready { words, .. } = &self.outline else {
            return None;
        };
        let total: u32 = words.iter().sum();
        let read = self.samples.last().map_or(0, |s| s.words);
        let remaining = total.saturating_sub(read);
        let pace = pace_wpm(&self.samples, now_ms);
        Some(
            match pace.and_then(|wpm| remaining_minutes(remaining, wpm).map(|m| (wpm, m))) {
                Some((wpm, minutes)) => (
                    format!("残り 約 {minutes} 分"),
                    format!(
                        "直近 5 分のペース 約 {wpm:.0} 語/分・残り {remaining} 語（全 {total} 語）"
                    ),
                ),
                None => (
                    format!("残り {remaining} 語"),
                    "ペースを計測中です（1 分ほど読み進めると残り時間が出ます）".to_string(),
                ),
            },
        )
    }

    /// 「☰ 目次」のボタンと一覧。項目を押したら移る先（ページは 1 から, ページの中の点）。
    pub(crate) fn menu(
        &self,
        ui: &mut egui::Ui,
        p: &Palette,
        now_ms: f64,
    ) -> Option<crate::pdf_state::Point> {
        let mut jump = None;
        ui.menu_button("\u{E2F0} 目次", |ui| {
            ui.set_min_width(260.0);
            if let Some((eta, tip)) = self.eta(now_ms) {
                ui.label(
                    RichText::new(format!("\u{E492} {eta}"))
                        .size(crate::theme::caption())
                        .color(p.accent),
                );
                ui.label(
                    RichText::new(tip)
                        .size(crate::theme::caption())
                        .color(p.weak),
                );
                ui.separator();
            }
            match &self.outline {
                Outline::None | Outline::Pending(_) => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new("目次を作っています…").color(p.weak));
                    });
                }
                Outline::Failed => {
                    ui.label(RichText::new("目次を作れませんでした").color(p.error));
                }
                Outline::Ready { entries, .. } if entries.is_empty() => {
                    ui.label(
                        RichText::new("見出し（1 Introduction など）が見つかりませんでした")
                            .color(p.weak),
                    );
                }
                Outline::Ready { entries, .. } => {
                    egui::ScrollArea::vertical()
                        .max_height(LIST_MAX_HEIGHT)
                        .show(ui, |ui| {
                            for e in entries {
                                if entry_row(ui, p, e) {
                                    jump = Some(crate::pdf_state::Point {
                                        page: e.page,
                                        x: Some(e.x),
                                        y: e.y,
                                    });
                                    ui.close();
                                }
                            }
                        });
                    ui.label(
                        RichText::new("本文の見出しから作った目次です（ずれることがあります）")
                            .size(crate::theme::caption())
                            .color(p.weak),
                    );
                }
            }
        });
        jump
    }
}

/// 目次の 1 行（節は字下げ）。押されたら true。
fn entry_row(ui: &mut egui::Ui, p: &Palette, e: &OutlineEntry) -> bool {
    ui.horizontal(|ui| {
        ui.add_space(f32::from(e.level.saturating_sub(1)) * 14.0);
        let text = RichText::new(&e.title).size(if e.level == 1 { 13.5 } else { 12.5 });
        let text = if e.level == 1 { text.strong() } else { text };
        let clicked = ui
            .add(egui::Button::new(text).frame(false))
            .on_hover_text(format!("{} ページへ", e.page))
            .clicked();
        ui.label(
            RichText::new(format!("p.{}", e.page))
                .size(crate::theme::caption())
                .color(p.weak),
        );
        clicked
    })
    .inner
}
