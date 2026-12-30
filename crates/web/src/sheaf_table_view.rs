//! Sheaf の比較表: 行が論文、列は自分で決める。マスを押すと、根拠の引用を見て直し、「確認済み」にできる。

use std::cell::RefCell;

use eframe::egui::{self, RichText};
use paper_reader_shared::sheaf::{SheafDetail, SheafInfo, SheafPaper};
use paper_reader_shared::sheaf_body::{
    COLUMN_SETS, MAX_COLUMN_CHARS, MAX_COLUMNS, MAX_HINT_CHARS, MAX_QUOTE_CHARS, MAX_VALUE_CHARS,
    QuoteCheck, SheafBody, SheafCell, SheafColumn, mark_confidential, table_csv,
};

use crate::state::SharedRef;
use crate::text_field::TextField;
use crate::theme::{self, Palette};

/// 一度に出す行の数（多いと描くのが重い）
const ROWS: usize = 40;
const NARROW: f32 = 560.0;
const CELL_WIDTH: f32 = 180.0;
const TITLE_WIDTH: f32 = 220.0;
/// マスに出す文字の数（全部は、押すと見られる）
const CELL_CHARS: usize = 90;

#[derive(Default)]
struct State {
    /// 選んでいるマス（論文, 列）
    at: Option<(String, String)>,
    value: String,
    quote: String,
    adding: bool,
    name: String,
    hint: String,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

fn caption(ui: &mut egui::Ui, text: &str, color: egui::Color32) {
    ui.label(RichText::new(text).size(theme::caption()).color(color));
}

/// 確かさの印。
pub fn mark_chip(ui: &mut egui::Ui, p: &Palette, c: &SheafCell) {
    let color = if c.confirmed {
        p.ok
    } else if c.unverified() || c.quote_problem() {
        p.error
    } else {
        p.accent
    };
    theme::chip(ui, c.mark(), color, color.gamma_multiply(0.12)).on_hover_text(match c.check {
        QuoteCheck::Matched => {
            "引用が、手元の本文にそのままありました（値の読み取りが正しいかは、確かめてください）"
        }
        QuoteCheck::NumbersDiffer => "引用は本文にありますが、値の数字が引用に出てきません",
        QuoteCheck::Missing => "引用が、手元の本文に見つかりません",
        QuoteCheck::NoText => {
            "この論文の本文が手元に無いので、照らせません（取り込むと、自動で照らします）"
        }
        QuoteCheck::NoQuote => "根拠の引用がありません",
    });
}

pub fn page(
    this: &SharedRef,
    ui: &mut egui::Ui,
    p: &Palette,
    info: &SheafInfo,
    d: &SheafDetail,
    busy: bool,
) {
    let edit = info.mine;
    columns_bar(ui, p, info, d, busy);
    if d.body.columns.is_empty() {
        let text = if edit {
            "列を決めると、論文ごとの値を並べて比べられます。「ひな形」から始めるか、AI に頼んで列ごと作ってもらえます"
        } else {
            "まだ比較表はありません"
        };
        caption(ui, text, p.weak);
        return;
    }
    if info.papers.is_empty() {
        caption(ui, "「論文」で論文を紐づけると、行になります", p.weak);
        return;
    }
    let unverified = d.body.cells.iter().filter(|c| c.unverified()).count();
    if unverified > 0 {
        caption(
            ui,
            &format!(
                "未確認の値が {unverified} 件あります。マスを押すと、根拠の引用を見て確かめられます"
            ),
            p.error,
        );
    }
    if edit {
        let title = |key: &str| {
            let found = info.papers.iter().find(|x| x.key == key);
            found.map_or_else(|| key.to_string(), |x| x.title.clone())
        };
        crate::quote_source::show(this, ui, p, &d.body.cells, &title);
    }
    editor(this, ui, p, info, d, busy);
    let query = crate::list_search::field(ui, p, "sheaf_table", "題名・値で探す");
    let rows: Vec<&SheafPaper> = info
        .papers
        .iter()
        .filter(|x| {
            let values: Vec<&str> = d
                .body
                .cells
                .iter()
                .filter(|c| c.paper == x.key)
                .map(|c| c.value.as_str())
                .collect();
            paper_reader_shared::listing::matches_query(&[&x.title, &values.join(" ")], &query)
        })
        .collect();
    crate::list_search::count_label(ui, p, rows.len(), info.papers.len());
    let shown = &rows[..rows.len().min(ROWS)];
    if ui.available_width() < NARROW {
        list(ui, p, d, shown);
    } else {
        grid(ui, p, d, shown);
    }
    if rows.len() > ROWS {
        caption(
            ui,
            &format!(
                "ほかに {} 件あります。文字で絞ってください",
                rows.len() - ROWS
            ),
            p.weak,
        );
    }
}

fn grid(ui: &mut egui::Ui, p: &Palette, d: &SheafDetail, rows: &[&SheafPaper]) {
    let selected = with(|s| s.at.clone());
    egui::ScrollArea::horizontal()
        .id_salt(("sheaf_table", d.id))
        .show(ui, |ui| {
            egui::Grid::new(("sheaf_grid", d.id))
                .striped(true)
                .spacing(egui::vec2(12.0, 8.0))
                .show(ui, |ui| {
                    fixed(ui, TITLE_WIDTH, |ui| caption(ui, "論文", p.weak));
                    for c in &d.body.columns {
                        fixed(ui, CELL_WIDTH, |ui| {
                            ui.label(RichText::new(&c.name).strong().color(p.strong))
                                .on_hover_text(&c.hint);
                        });
                    }
                    ui.end_row();
                    for x in rows {
                        fixed(ui, TITLE_WIDTH, |ui| {
                            ui.add(
                                egui::Label::new(RichText::new(clip(&x.title)).color(p.text))
                                    .wrap(),
                            )
                            .on_hover_text(&x.title);
                        });
                        for c in &d.body.columns {
                            let cell = d.body.cell(&x.key, &c.name);
                            let on = selected
                                .as_ref()
                                .is_some_and(|(k, n)| *k == x.key && *n == c.name);
                            fixed(ui, CELL_WIDTH, |ui| cell_button(ui, p, x, c, cell, on));
                        }
                        ui.end_row();
                    }
                });
        });
}

/// 狭い画面: 横に送ると行が分からなくなるので、論文ごとに列を縦に並べる。
fn list(ui: &mut egui::Ui, p: &Palette, d: &SheafDetail, rows: &[&SheafPaper]) {
    let selected = with(|s| s.at.clone());
    for x in rows {
        theme::card(ui, |ui| {
            ui.label(RichText::new(&x.title).strong().color(p.strong));
            for c in &d.body.columns {
                let cell = d.body.cell(&x.key, &c.name);
                let on = selected
                    .as_ref()
                    .is_some_and(|(k, n)| *k == x.key && *n == c.name);
                caption(ui, &c.name, p.weak);
                cell_button(ui, p, x, c, cell, on);
            }
        });
        ui.add_space(6.0);
    }
}

/// 幅をそろえたマス。
fn fixed(ui: &mut egui::Ui, width: f32, add: impl FnOnce(&mut egui::Ui)) {
    ui.vertical(|ui| {
        ui.set_width(width);
        add(ui);
    });
}

fn clip(s: &str) -> String {
    if s.chars().count() <= CELL_CHARS {
        return s.to_string();
    }
    format!("{}…", s.chars().take(CELL_CHARS).collect::<String>())
}

fn cell_button(
    ui: &mut egui::Ui,
    p: &Palette,
    x: &SheafPaper,
    c: &SheafColumn,
    cell: Option<&SheafCell>,
    on: bool,
) {
    let text = cell.map_or("—".to_string(), |v| clip(&v.value));
    let color = if cell.is_some() { p.text } else { p.weak };
    let r = ui.add(egui::Button::selectable(on, RichText::new(text).color(color)).wrap());
    if theme::named(r, &format!("{} の {}", x.title, c.name)).clicked() {
        with(|s| {
            s.at = (!on).then(|| (x.key.clone(), c.name.clone()));
            s.value = cell.map(|v| v.value.clone()).unwrap_or_default();
            s.quote = cell.map(|v| v.quote.clone()).unwrap_or_default();
        });
    }
    if let Some(v) = cell {
        mark_chip(ui, p, v);
    }
}

/// 選んだマスを見る・直す。
fn editor(
    this: &SharedRef,
    ui: &mut egui::Ui,
    p: &Palette,
    info: &SheafInfo,
    d: &SheafDetail,
    busy: bool,
) {
    let Some((key, column)) = with(|s| s.at.clone()) else {
        return;
    };
    let Some(paper) = info.papers.iter().find(|x| x.key == key) else {
        with(|s| s.at = None);
        return;
    };
    let cell = d.body.cell(&key, &column).cloned();
    let ctx = ui.ctx().clone();
    let (mut value, mut quote) = with(|s| (s.value.clone(), s.quote.clone()));
    let mut close = false;
    theme::card_with_stroke(ui, egui::Stroke::new(1.5, p.accent), |ui| {
        ui.label(
            RichText::new(format!("{column} — {}", paper.title))
                .strong()
                .color(p.strong),
        );
        if let Some(c) = &cell {
            ui.horizontal_wrapped(|ui| {
                mark_chip(ui, p, c);
                if c.by_ai {
                    caption(ui, "AI が記入", p.weak);
                }
            });
        }
        if info.mine {
            theme::add_text_edit(
                ui,
                TextField::multiline(&mut value)
                    .id_salt("sheaf_cell_value")
                    .hint_text("値（単位も）")
                    .char_limit(MAX_VALUE_CHARS)
                    .desired_rows(2)
                    .desired_width(f32::INFINITY),
            );
            caption(ui, "根拠の引用（原文のまま）", p.weak);
            theme::add_text_edit(
                ui,
                TextField::multiline(&mut quote)
                    .id_salt("sheaf_cell_quote")
                    .char_limit(MAX_QUOTE_CHARS)
                    .desired_rows(2)
                    .desired_width(f32::INFINITY),
            );
        } else {
            ui.label(RichText::new(&value).color(p.text));
            if !quote.is_empty() {
                caption(ui, &format!("「{quote}」"), p.weak);
            }
        }
        ui.horizontal_wrapped(|ui| {
            if info.mine {
                let changed = cell.as_ref().map_or(!value.trim().is_empty(), |c| {
                    c.value != value || c.quote != quote
                });
                if theme::primary_button(ui, "保存", !busy && changed).clicked() {
                    put_cell(&ctx, d, &key, &column, &value, &quote, false);
                }
                let confirmed = cell.as_ref().is_some_and(|c| c.confirmed);
                let label = if confirmed {
                    "確認済みをやめる"
                } else {
                    "確認済みにする"
                };
                if cell.is_some()
                    && theme::secondary_button(ui, label)
                        .on_hover_text(
                            "原文で確かめた印です。AI の次の案で、勝手に置き換わらなくなります",
                        )
                        .clicked()
                    && !busy
                {
                    put_cell(&ctx, d, &key, &column, &value, &quote, !confirmed);
                }
            }
            if paper.url.is_empty() && theme::subtle_button(ui, "論文を読む").clicked() {
                crate::library_view::close(this, &ctx);
                crate::state::open_by_id(this, &ctx, &key);
            }
            close = theme::subtle_button(ui, "閉じる").clicked();
        });
        if info.mine {
            caption(ui, "値を空にして保存すると、このマスを消します", p.weak);
        }
    });
    with(|s| {
        s.value = value;
        s.quote = quote;
        if close {
            s.at = None;
        }
    });
    ui.add_space(6.0);
}

fn put_cell(
    ctx: &egui::Context,
    d: &SheafDetail,
    key: &str,
    column: &str,
    value: &str,
    quote: &str,
    confirmed: bool,
) {
    let mut body = d.body.clone();
    let old = body.cell(key, column).cloned();
    body.cells
        .retain(|c| !(c.paper == key && c.column == column));
    // 値も引用もそのままなら、AI が書いた印は残す（確認済みにしただけ）
    let same = old
        .as_ref()
        .is_some_and(|o| o.value == value && o.quote == quote);
    body.cells.push(SheafCell {
        paper: key.into(),
        column: column.into(),
        value: value.into(),
        quote: quote.into(),
        by_ai: same && old.is_some_and(|o| o.by_ai),
        confirmed,
        ..Default::default()
    });
    crate::sheaf_detail::save(ctx, d, body, |_| {});
}

/// 列を足す・外す、CSV。
fn columns_bar(ui: &mut egui::Ui, p: &Palette, info: &SheafInfo, d: &SheafDetail, busy: bool) {
    let ctx = ui.ctx().clone();
    let add = |cols: Vec<SheafColumn>| {
        let mut body: SheafBody = d.body.clone();
        for c in cols {
            if !body.columns.iter().any(|x| x.name == c.name) {
                body.columns.push(c);
            }
        }
        crate::sheaf_detail::save(&ctx, d, body, |_| {});
    };
    ui.horizontal_wrapped(|ui| {
        if info.mine {
            if theme::subtle_button(ui, "＋ 列").clicked() {
                with(|s| s.adding = !s.adding);
            }
            ui.menu_button("ひな形 ▾", |ui| {
                for (name, cols) in COLUMN_SETS {
                    let names: Vec<&str> = cols.iter().map(|c| c.0).collect();
                    if ui
                        .add_enabled(!busy, egui::Button::new(*name))
                        .on_hover_text(names.join("・"))
                        .clicked()
                    {
                        add(cols
                            .iter()
                            .map(|(n, h)| SheafColumn {
                                name: n.to_string(),
                                hint: h.to_string(),
                            })
                            .collect());
                        ui.close();
                    }
                }
            });
            if !d.body.columns.is_empty() {
                ui.menu_button("列を消す ▾", |ui| {
                    for c in &d.body.columns {
                        let n = d.body.cells.iter().filter(|x| x.column == c.name).count();
                        if theme::confirm_delete_button(
                            ui,
                            ("sheaf_column", &c.name),
                            &c.name,
                            &format!("この列と、入っている {n} マスを削除します。"),
                            !busy,
                        ) {
                            let mut body = d.body.clone();
                            body.columns.retain(|x| x.name != c.name);
                            body.cells.retain(|x| x.column != c.name);
                            crate::sheaf_detail::save(&ctx, d, body, |_| {});
                            with(|s| {
                                s.at = s.at.take().filter(|(_, n)| *n != c.name);
                            });
                            ui.close();
                        }
                    }
                });
            }
        }
        if !d.body.cells.is_empty()
            && theme::subtle_button(ui, "CSV で保存")
                .on_hover_text("Excel で開けます。値ごとに、確かさと引用も入ります")
                .clicked()
        {
            let (papers, _) = mark_confidential(&titles(info), &d.secret);
            let (ok, text) = crate::lineage_view::download_text(
                &format!("{}.csv", crate::lineage_view::safe_file_name(&info.name)),
                "text/csv",
                &table_csv(&d.body, &papers),
            );
            if ok {
                crate::sheaf_detail::set_notice(Some(text));
            }
        }
    });
    if with(|s| s.adding) {
        let (mut name, mut hint) = with(|s| (s.name.clone(), s.hint.clone()));
        ui.horizontal_wrapped(|ui| {
            theme::add_text_edit(
                ui,
                TextField::singleline(&mut name)
                    .id_salt("sheaf_column_name")
                    .hint_text("列の名前（例: 伝導度）")
                    .char_limit(MAX_COLUMN_CHARS)
                    .desired_width(180.0),
            );
            theme::add_text_edit(
                ui,
                TextField::singleline(&mut hint)
                    .id_salt("sheaf_column_hint")
                    .hint_text("何を書くか（例: 25 ℃ の値、mS/cm）")
                    .char_limit(MAX_HINT_CHARS)
                    .desired_width(260.0),
            );
            let ready = !busy && !name.trim().is_empty() && d.body.columns.len() < MAX_COLUMNS;
            if theme::primary_button(ui, "足す", ready).clicked() {
                add(vec![SheafColumn {
                    name: std::mem::take(&mut name),
                    hint: std::mem::take(&mut hint),
                }]);
            }
        });
        if d.body.columns.len() >= MAX_COLUMNS {
            caption(ui, &format!("列は {MAX_COLUMNS} 個までです"), p.weak);
        }
        with(|s| {
            s.name = name;
            s.hint = hint;
        });
    }
}

/// 書き出しに使う、論文の鍵と題名。
pub fn titles(info: &SheafInfo) -> Vec<(String, String)> {
    info.papers
        .iter()
        .map(|x| (x.key.clone(), x.title.clone()))
        .collect()
}
