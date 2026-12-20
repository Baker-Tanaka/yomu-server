//! 管理者のダッシュボード（#83）。⚙ の「📊 ダッシュボード」（管理者だけに出す）。
//!
//! - 利用者ごとのアクセス数（今日・7 日・30 日・数え始めてから、開いた回数、最後の日）を棒つきの表で出す
//! - DB の使用量（ファイル・空き・WAL）と、テーブルごとの大きさを大きい順に出す
//! - 開いたときに 1 回読み、「↻ 更新」で読み直す

use std::cell::RefCell;

use eframe::egui::{self, RichText};
use paper_reader_shared::dashboard::{DashboardResponse, UserAccess, day_label};

use crate::app::format_bytes;
use crate::theme::{self, Palette};

/// 使用量の表に出すテーブルの数（ほかはまとめる）
const TOP_TABLES: usize = 12;
/// 棒の最大の長さ（px）
const BAR_WIDTH: f32 = 120.0;
/// これより狭ければスマホ向けの並べ方にする（px）
const NARROW: f32 = 520.0;
const NARROW_BAR: f32 = 60.0;

#[derive(Default)]
struct Dash {
    data: Option<DashboardResponse>,
    loading: bool,
    error: Option<String>,
    requested: bool,
}

thread_local! {
    static DASH: RefCell<Dash> = RefCell::new(Dash::default());
}

fn with<R>(f: impl FnOnce(&mut Dash) -> R) -> R {
    DASH.with(|d| f(&mut d.borrow_mut()))
}

fn load(ctx: &egui::Context) {
    with(|d| {
        d.loading = true;
        d.requested = true;
    });
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::fetch_dashboard().await;
        with(|d| {
            d.loading = false;
            match result {
                Ok(r) => {
                    d.data = Some(r);
                    d.error = None;
                }
                Err(e) => d.error = Some(e),
            }
        });
        ctx.request_repaint();
    });
}

/// ⚙ の「📊 ダッシュボード」の中身。
pub fn show(ui: &mut egui::Ui, p: &Palette) {
    if !with(|d| d.requested) {
        load(ui.ctx());
    }
    let (data, loading, error) = with(|d| (d.data.clone(), d.loading, d.error.clone()));
    ui.horizontal_wrapped(|ui| {
        if loading {
            ui.spinner();
        } else if theme::subtle_button(ui, "↻ 更新").clicked() {
            load(ui.ctx());
        }
        ui.label(
            RichText::new("アクセス数は API の要求の数です（日本時間の 0 時で区切ります）")
                .size(crate::theme::caption())
                .color(p.weak),
        );
    });
    if let Some(e) = error {
        ui.label(RichText::new(format!("読み込めませんでした: {e}")).color(p.error));
    }
    let Some(data) = data else {
        return;
    };
    ui.add_space(6.0);
    access_card(ui, p, &data);
    ui.add_space(10.0);
    storage_card(ui, p, &data);
}

fn access_card(ui: &mut egui::Ui, p: &Palette, data: &DashboardResponse) {
    theme::card(ui, |ui| {
        theme::section_title(ui, "\u{E4D6} 利用者ごとのアクセス数");
        if let Some(since) = data.since_day {
            ui.label(
                RichText::new(format!("{} から数えています", day_label(since)))
                    .size(crate::theme::caption())
                    .color(p.weak),
            );
        }
        ui.add_space(4.0);
        let max = data
            .users
            .iter()
            .map(|u| u.last_30_days)
            .max()
            .unwrap_or(0)
            .max(1);
        if ui.available_width() < NARROW {
            access_compact(ui, p, data, max);
        } else {
            access_grid(ui, p, data, max);
        }
    });
}

fn last_label(day: Option<i64>, today: i64) -> String {
    match day {
        Some(d) if d == today => "今日".to_string(),
        Some(d) => day_label(d),
        None => "—".to_string(),
    }
}

fn user_name(ui: &mut egui::Ui, p: &Palette, u: &UserAccess) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(&u.name).color(p.strong));
        if u.admin {
            theme::chip(ui, "Webアプリのアドミン", p.accent, p.accent_soft);
        }
    });
}

/// 広い画面: 1 人 1 行の表。
fn access_grid(ui: &mut egui::Ui, p: &Palette, data: &DashboardResponse, max: u64) {
    egui::Grid::new("dashboard_access")
        .striped(true)
        .spacing([12.0, 6.0])
        .show(ui, |ui| {
            for h in ["利用者", "直近 30 日", "今日", "7 日", "開いた回数", "最後"]
            {
                ui.label(RichText::new(h).size(crate::theme::caption()).color(p.weak));
            }
            ui.end_row();
            for u in &data.users {
                user_name(ui, p, u);
                bar(ui, p, u.last_30_days, max, BAR_WIDTH, p.accent);
                ui.label(u.today.to_string());
                ui.label(u.last_7_days.to_string());
                ui.label(u.opens_30_days.to_string());
                let last = last_label(u.last_day, data.today);
                ui.label(
                    RichText::new(last)
                        .size(crate::theme::caption())
                        .color(p.weak),
                );
                ui.end_row();
            }
        });
}

/// スマホ: 1 人 1 つのまとまり（名前、直近 30 日の棒、ほかの数を 1 行）。
fn access_compact(ui: &mut egui::Ui, p: &Palette, data: &DashboardResponse, max: u64) {
    let w = (ui.available_width() - 70.0).clamp(40.0, BAR_WIDTH);
    for u in &data.users {
        ui.add_space(4.0);
        user_name(ui, p, u);
        bar(ui, p, u.last_30_days, max, w, p.accent);
        ui.label(
            RichText::new(format!(
                "↑ 直近 30 日。今日 {} · 7 日 {} · 開いた {} · 最後 {}",
                u.today,
                u.last_7_days,
                u.opens_30_days,
                last_label(u.last_day, data.today)
            ))
            .size(crate::theme::caption())
            .color(p.weak),
        );
    }
}

/// 長さ `width` の横棒と数。
fn bar(ui: &mut egui::Ui, p: &Palette, value: u64, max: u64, width: f32, color: egui::Color32) {
    bar_with(
        ui,
        p,
        value as f32 / max as f32,
        width,
        color,
        &value.to_string(),
    );
}

fn bar_with(
    ui: &mut egui::Ui,
    p: &Palette,
    ratio: f32,
    width: f32,
    color: egui::Color32,
    text: &str,
) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 10.0), egui::Sense::hover());
        ui.painter().rect_filled(rect, 3.0, p.accent_soft);
        if ratio > 0.0 {
            let w = (width * ratio.min(1.0)).max(2.0);
            let filled = egui::Rect::from_min_size(rect.min, egui::vec2(w, rect.height()));
            ui.painter().rect_filled(filled, 3.0, color);
        }
        ui.label(RichText::new(text).strong());
    });
}

fn storage_card(ui: &mut egui::Ui, p: &Palette, data: &DashboardResponse) {
    let s = &data.storage;
    theme::card(ui, |ui| {
        theme::section_title(ui, "\u{E248} データベースの使用量");
        ui.horizontal_wrapped(|ui| {
            stat(ui, p, "DB のファイル", &format_bytes(s.db_bytes));
            stat(ui, p, "うち空き", &format_bytes(s.free_bytes));
            stat(ui, p, "WAL", &format_bytes(s.wal_bytes));
        });
        ui.add_space(6.0);
        let max = s
            .tables
            .iter()
            .filter_map(|t| t.bytes)
            .max()
            .unwrap_or(0)
            .max(1);
        let narrow = ui.available_width() < NARROW;
        let width = if narrow { NARROW_BAR } else { BAR_WIDTH };
        egui::Grid::new("dashboard_tables")
            .striped(true)
            .spacing([10.0, 4.0])
            .show(ui, |ui| {
                ui.label(
                    RichText::new("テーブル")
                        .size(crate::theme::caption())
                        .color(p.weak),
                );
                ui.label(
                    RichText::new("大きさ")
                        .size(crate::theme::caption())
                        .color(p.weak),
                );
                if !narrow {
                    ui.label(
                        RichText::new("行数")
                            .size(crate::theme::caption())
                            .color(p.weak),
                    );
                }
                ui.end_row();
                for t in s.tables.iter().take(TOP_TABLES) {
                    ui.label(
                        RichText::new(&t.name)
                            .monospace()
                            .size(crate::theme::caption()),
                    );
                    match t.bytes {
                        Some(b) => {
                            bar_with(ui, p, b as f32 / max as f32, width, p.ok, &format_bytes(b))
                        }
                        None => {
                            ui.label("—");
                        }
                    }
                    if !narrow {
                        ui.label(t.rows.to_string());
                    }
                    ui.end_row();
                }
            });
        let rest = s.tables.len().saturating_sub(TOP_TABLES);
        if rest > 0 {
            let bytes: i64 = s.tables[TOP_TABLES..].iter().filter_map(|t| t.bytes).sum();
            ui.label(
                RichText::new(format!(
                    "ほか {rest} 個のテーブル（{}）",
                    format_bytes(bytes)
                ))
                .size(crate::theme::caption())
                .color(p.weak),
            );
        }
    });
}

fn stat(ui: &mut egui::Ui, p: &Palette, label: &str, value: &str) {
    ui.vertical(|ui| {
        ui.label(
            RichText::new(label)
                .size(crate::theme::caption())
                .color(p.weak),
        );
        ui.label(
            RichText::new(value)
                .size(crate::theme::title())
                .strong()
                .color(p.strong),
        );
    });
    ui.add_space(14.0);
}
