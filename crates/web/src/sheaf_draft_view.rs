//! Sheaf の AI の下書きを確かめる画面: 変わる所を 1 つずつ見て、反映する・直しを頼む・前の案に戻す・捨てる。

use std::cell::RefCell;
use std::collections::HashSet;

use eframe::egui::{self, RichText};
use paper_reader_shared::agent_run::{LOCAL_AI, RunStart};
use paper_reader_shared::sheaf::{DraftApply, DraftMark, SheafDetail, SheafInfo};
use paper_reader_shared::sheaf_body::{
    DraftChange, DraftState, MAX_REQUEST_CHARS, SheafCell, cell_change_id, changes, conflicts,
    paper_change_id,
};
use paper_reader_shared::sheaf_prompt::{SheafTask, sheaf_prompt};

use crate::state::SharedRef;
use crate::text_field::TextField;
use crate::theme::{self, Palette};

#[derive(Default)]
struct State {
    /// どの下書きと中身の選び方か（Sheaf・下書きの番号・中身の番号）。変わったら選び直す
    of: (i64, i64, i64),
    /// 反映しない変更の印
    skip: HashSet<String>,
    request: String,
    asking: bool,
    /// 「あとで」が押された
    later: bool,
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

/// 下書きがあることを知らせる帯。押したら true（下書きの画面を開く）。
pub fn banner(ui: &mut egui::Ui, p: &Palette, s: &DraftState) -> bool {
    let mark = DraftMark::of(s);
    let mut open = false;
    theme::card_with_stroke(ui, egui::Stroke::new(1.5, p.accent), |ui| {
        ui.horizontal_wrapped(|ui| {
            theme::chip(ui, mark.label(), p.accent, p.accent_soft);
            ui.label(
                RichText::new(format!("{} の下書き（案 {}）", s.draft.ai, s.revision))
                    .strong()
                    .color(p.strong),
            );
            open = theme::primary_button(ui, "下書きを確かめる", true).clicked();
        });
        if !s.draft.summary.is_empty() {
            ui.label(RichText::new(&s.draft.summary).color(p.text));
        }
        caption(
            ui,
            "まだ反映していません。反映するまで、この Sheaf とマイライブラリは変わりません",
            p.weak,
        );
    });
    open
}

/// 下書きの画面。閉じるなら true。
pub fn page(
    this: &SharedRef,
    ui: &mut egui::Ui,
    p: &Palette,
    info: &SheafInfo,
    d: &SheafDetail,
    s: &DraftState,
    busy: bool,
) -> bool {
    let all = changes(&d.body, &s.draft);
    let clash: HashSet<String> = conflicts(&d.body, &s.base, &s.draft).into_iter().collect();
    with(|st| {
        if st.of != (d.id, d.seq, d.rev) {
            // 新しい案では選び直す。利用者が直した所は、はじめは外しておく
            st.of = (d.id, d.seq, d.rev);
            st.skip = clash.clone();
        }
    });
    let mut skip = with(|st| st.skip.clone());
    let mut close = false;
    ui.horizontal_wrapped(|ui| {
        close = theme::subtle_button(ui, "← Sheaf に戻る").clicked();
        theme::section_title(ui, &format!("{} の下書き（案 {}）", s.draft.ai, s.revision));
        theme::chip(ui, DraftMark::of(s).label(), p.accent, p.accent_soft);
        if busy {
            ui.spinner();
        }
    });
    if !s.draft.summary.is_empty() {
        ui.label(RichText::new(&s.draft.summary).color(p.text));
    }
    if !s.request.is_empty() {
        requested(ui, p, info, s);
    }
    actions(ui, p, d, s, &all, &skip, busy);
    ui.add_space(8.0);
    let title = |key: &str| title_of(info, s, key);

    for c in all.iter().filter(|c| !c.id.contains(':')) {
        theme::card(ui, |ui| {
            pick(ui, p, c, &c.label, &mut skip, &clash);
            if !c.before.is_empty() {
                egui::CollapsingHeader::new("いまの内容")
                    .id_salt(("draft_before", &c.id))
                    .show(ui, |ui| ui.label(RichText::new(&c.before).color(p.weak)));
            }
            match c.id.as_str() {
                "conclusion" => {
                    crate::sheaf_summary_view::markdown(ui, ("draft_conclusion", d.id), &c.after);
                }
                "graph" => graph(ui, p, s, &title),
                "lineage" => lineage(ui, p, s, &title),
                _ => {
                    ui.label(RichText::new(&c.after).color(p.text));
                }
            }
        });
        ui.add_space(6.0);
    }
    if !s.draft.papers.is_empty() {
        theme::section_title(ui, &format!("入れる論文 {}", s.draft.papers.len()));
        for x in &s.draft.papers {
            let id = paper_change_id(&x.key());
            let Some(c) = all.iter().find(|c| c.id == id) else {
                continue;
            };
            pick(ui, p, c, &x.paper.title, &mut skip, &clash);
            if !x.reason.is_empty() {
                ui.indent(("draft_reason", &id), |ui| caption(ui, &x.reason, p.weak));
            }
        }
        ui.add_space(8.0);
    }
    crate::quote_source::show(this, ui, p, &s.draft.cells, &title);
    cells(ui, p, d, s, &all, &mut skip, &clash, &title);
    if !s.draft.skipped.is_empty() {
        egui::CollapsingHeader::new(format!("AI が見送った論文 {}", s.draft.skipped.len()))
            .id_salt("draft_skipped")
            .show(ui, |ui| {
                for x in &s.draft.skipped {
                    ui.label(RichText::new(&x.title).color(p.text));
                    caption(ui, &x.reason, p.weak);
                }
            });
    }
    with(|st| st.skip = skip);
    close || with(|st| std::mem::take(&mut st.later))
}

/// 論文グラフの下書き。親から子へ、枝を引いて段を下げる。
fn graph(ui: &mut egui::Ui, p: &Palette, s: &DraftState, title: &dyn Fn(&str) -> String) {
    let Some(g) = &s.draft.graph else { return };
    ui.label(RichText::new(&g.name).size(theme::body()).color(p.text));
    // 深さ優先に並べる（親は必ず先に来るので、輪にはならない）
    let mut stack: Vec<(&str, usize)> = Vec::new();
    let children = |parent: &str| {
        let of: Vec<&str> = g
            .papers
            .iter()
            .filter(|n| n.parent == parent)
            .map(|n| n.id.as_str())
            .collect();
        of
    };
    stack.extend(children("").into_iter().rev().map(|id| (id, 0)));
    // 段ごとの、いちばん最後に描いた行の高さ（枝をつなぐ）
    let mut above: Vec<f32> = Vec::new();
    while let Some((id, depth)) = stack.pop() {
        const STEP: f32 = 22.0;
        let left = ui.cursor().left();
        let r = ui
            .horizontal(|ui| {
                ui.add_space(depth as f32 * STEP + 14.0);
                ui.add(
                    egui::Label::new(RichText::new(title(id)).size(theme::body()).color(p.text))
                        .wrap(),
                );
            })
            .response
            .rect;
        let y = r.top() + theme::body() * 0.75;
        let x = |d: usize| left + d as f32 * STEP + 4.0;
        let ink = egui::Stroke::new(1.3, p.accent);
        if depth > 0 {
            let from = above.get(depth - 1).copied().unwrap_or(y);
            ui.painter().vline(x(depth - 1), from..=y, ink);
            ui.painter().hline(x(depth - 1)..=x(depth), y, ink);
        }
        ui.painter()
            .circle_filled(egui::pos2(x(depth), y), 3.0, p.accent);
        above.truncate(depth);
        above.push(y);
        stack.extend(children(id).into_iter().rev().map(|c| (c, depth + 1)));
    }
}

/// 系統図の下書き。系統ごとに、論文の省略名を並べる。
fn lineage(ui: &mut egui::Ui, p: &Palette, s: &DraftState, title: &dyn Fn(&str) -> String) {
    let Some(l) = &s.draft.lineage else { return };
    ui.label(RichText::new(&l.title).size(theme::body()).color(p.text));
    let name = |n: &paper_reader_shared::sheaf_body::LineageNode| {
        if n.short.is_empty() {
            title(&n.id)
        } else {
            n.short.clone()
        }
    };
    let known = |id: &str| l.lanes.iter().any(|x| x.id == id);
    for lane in &l.lanes {
        let names: Vec<String> = l
            .papers
            .iter()
            .filter(|n| n.lane == lane.id)
            .map(name)
            .collect();
        if !names.is_empty() {
            caption(ui, &lane.name, p.weak);
            ui.label(RichText::new(names.join("、")).color(p.text));
        }
    }
    let rest: Vec<String> = l
        .papers
        .iter()
        .filter(|n| !known(&n.lane))
        .map(name)
        .collect();
    if !rest.is_empty() {
        ui.label(RichText::new(rest.join("、")).color(p.text));
    }
    caption(ui, &format!("関係 {} 本", l.links.len()), p.weak);
}

/// 論文の題名（Sheaf か、下書きの論文から）。
fn title_of(info: &SheafInfo, s: &DraftState, key: &str) -> String {
    info.papers
        .iter()
        .find(|x| x.key == key)
        .map(|x| x.title.clone())
        .or_else(|| {
            s.draft
                .papers
                .iter()
                .find(|x| x.key() == key)
                .map(|x| x.paper.title.clone())
        })
        .unwrap_or_else(|| key.to_string())
}

/// 反映するかの印。
fn pick(
    ui: &mut egui::Ui,
    p: &Palette,
    c: &DraftChange,
    label: &str,
    skip: &mut HashSet<String>,
    clash: &HashSet<String>,
) {
    ui.horizontal_wrapped(|ui| {
        let mut on = !skip.contains(&c.id);
        if ui
            .checkbox(&mut on, RichText::new(label).strong().color(p.strong))
            .changed()
        {
            if on {
                skip.remove(&c.id);
            } else {
                skip.insert(c.id.clone());
            }
        }
        if clash.contains(&c.id) {
            theme::chip(
                ui,
                "あなたが直した所",
                p.error,
                p.error.gamma_multiply(0.12),
            )
            .on_hover_text("反映すると、AI の案に置き換わります");
        }
    });
}

/// 比較表のマス（論文ごとにまとめる）。
#[allow(clippy::too_many_arguments)]
fn cells(
    ui: &mut egui::Ui,
    p: &Palette,
    d: &SheafDetail,
    s: &DraftState,
    all: &[DraftChange],
    skip: &mut HashSet<String>,
    clash: &HashSet<String>,
    title: &dyn Fn(&str) -> String,
) {
    let changed: Vec<(&SheafCell, &DraftChange)> = s
        .draft
        .cells
        .iter()
        .filter_map(|c| {
            let id = cell_change_id(&c.paper, &c.column);
            Some((c, all.iter().find(|x| x.id == id)?))
        })
        .collect();
    if changed.is_empty() {
        return;
    }
    let new_columns: Vec<&str> = s
        .draft
        .columns
        .iter()
        .filter(|c| !d.body.columns.iter().any(|x| x.name == c.name))
        .map(|c| c.name.as_str())
        .collect();
    theme::section_title(ui, &format!("比較表 {} マス", changed.len()));
    if !new_columns.is_empty() {
        caption(ui, &format!("足す列: {}", new_columns.join("・")), p.weak);
    }
    let mut papers: Vec<&str> = Vec::new();
    for (c, _) in &changed {
        if !papers.contains(&c.paper.as_str()) {
            papers.push(&c.paper);
        }
    }
    for key in papers {
        theme::card(ui, |ui| {
            ui.label(RichText::new(title(key)).strong().color(p.strong));
            if skip.contains(&paper_change_id(key)) {
                caption(ui, "この論文を入れないので、マスも反映しません", p.weak);
                return;
            }
            for (c, change) in changed.iter().filter(|(c, _)| c.paper == key) {
                pick(ui, p, change, &c.column, skip, clash);
                ui.indent(("draft_cell", &change.id), |ui| {
                    ui.horizontal_wrapped(|ui| {
                        if !change.before.is_empty() {
                            ui.label(RichText::new(&change.before).strikethrough().color(p.weak));
                        }
                        ui.label(RichText::new(&c.value).color(p.text));
                        crate::sheaf_table_view::mark_chip(ui, p, c);
                    });
                    if !c.quote.is_empty() {
                        caption(ui, &format!("「{}」", c.quote), p.weak);
                    }
                });
            }
        });
        ui.add_space(6.0);
    }
}

/// 直しを頼んだあと: AI が待っていなければ、頼む文を渡してもらう。
fn requested(ui: &mut egui::Ui, p: &Palette, info: &SheafInfo, s: &DraftState) {
    theme::card(ui, |ui| {
        ui.label(RichText::new(format!("直しの依頼: {}", s.request)).color(p.text));
        if s.draft.ai == LOCAL_AI {
            let busy = crate::agent_runs::is_busy(info.id);
            if busy {
                caption(ui, "この Mac の AI が直しています", p.weak);
            } else if theme::secondary_button(ui, "この Mac の AI に直させる").clicked() {
                crate::agent_runs::start(ui.ctx(), info.id, RunStart::default());
                crate::sheaf_view::show_stage();
            }
            return;
        }
        caption(
            ui,
            "AI が返事を待っていれば、このまま直し始めます。待っていなければ、頼む文をコピーして AI に渡してください",
            p.weak,
        );
        if theme::secondary_button(ui, "\u{E198} 直しを頼む文をコピー").clicked() {
            ui.ctx().copy_text(sheaf_prompt(
                SheafTask::Revise,
                Some((info.id, &info.name)),
                "",
            ));
        }
    });
}

fn actions(
    ui: &mut egui::Ui,
    p: &Palette,
    d: &SheafDetail,
    s: &DraftState,
    all: &[DraftChange],
    skip: &HashSet<String>,
    busy: bool,
) {
    let ctx = ui.ctx().clone();
    let id = d.id;
    let local = s.draft.ai == LOCAL_AI;
    let picked = all.iter().filter(|c| !skip.contains(&c.id)).count();
    let (mut asking, mut request) = with(|st| (st.asking, st.request.clone()));
    ui.horizontal_wrapped(|ui| {
        if theme::primary_button(
            ui,
            &format!("選んだ {picked} 件を反映する"),
            !busy && picked > 0,
        )
        .on_hover_text(
            "マイライブラリと Sheaf に入れます。あとで「履歴」から 1 回分ずつ元に戻せます",
        )
        .clicked()
        {
            apply(&ctx, d, skip.iter().cloned().collect());
        }
        if theme::secondary_button(ui, "直しを頼む").clicked() {
            asking = !asking;
        }
        if !s.history.is_empty() {
            ui.menu_button("前の案 ▾", |ui| {
                for h in s.history.iter().rev() {
                    let why = if h.request.is_empty() {
                        String::new()
                    } else {
                        format!(
                            "（直しの依頼: {}）",
                            h.request.chars().take(30).collect::<String>()
                        )
                    };
                    if ui
                        .add_enabled(
                            !busy,
                            egui::Button::new(format!("案 {} に戻す{why}", h.revision)),
                        )
                        .on_hover_text("いまの案も残ります")
                        .clicked()
                    {
                        let n = h.revision;
                        crate::sheaf_detail::send(
                            &ctx,
                            id,
                            async move { crate::api::restore_draft(id, n).await },
                            |_| {},
                        );
                        ui.close();
                    }
                }
            });
        }
        if theme::subtle_button(ui, "あとで")
            .on_hover_text("下書きを残して閉じます。AI が返事を待っていれば、そう伝えます")
            .clicked()
        {
            crate::webmcp::decided(id, "later", &serde_json::json!({}));
            with(|st| st.later = true);
        }
        if theme::confirm_delete_button(
            ui,
            ("draft_discard", id),
            "捨てる",
            "この下書きと前の案を削除します。Sheaf とマイライブラリは変わりません。",
            !busy,
        ) {
            let ctx2 = ctx.clone();
            crate::sheaf_detail::send(
                &ctx,
                id,
                async move { crate::api::discard_draft(id).await },
                move |_| {
                    crate::agent_runs::close_stage();
                    crate::webmcp::decided(id, "discarded", &serde_json::json!({}));
                    crate::sheaf_view::refresh(&ctx2);
                },
            );
        }
    });
    if asking {
        theme::card(ui, |ui| {
            theme::add_text_edit(
                ui,
                TextField::multiline(&mut request)
                    .id_salt("draft_request")
                    .hint_text("例: 単位を mS/cm にそろえて。2020 年より前の論文は外して")
                    .char_limit(MAX_REQUEST_CHARS)
                    .desired_rows(3)
                    .desired_width(f32::INFINITY),
            );
            ui.horizontal(|ui| {
                let ready = !busy && !request.trim().is_empty();
                if theme::primary_button(ui, "この内容で頼む", ready).clicked() {
                    let (text, ctx2) = (request.trim().to_string(), ctx.clone());
                    let sent = text.clone();
                    crate::sheaf_detail::send(
                        &ctx,
                        id,
                        async move { crate::api::revise_draft(id, &sent).await },
                        move |_| {
                            with(|st| st.request.clear());
                            crate::webmcp::decided(
                                id,
                                "revise",
                                &serde_json::json!({ "feedback": text }),
                            );
                            crate::sheaf_view::refresh(&ctx2);
                            // この Mac の AI は待っていないので、ここで直し始める
                            if local {
                                crate::agent_runs::start(&ctx2, id, RunStart::default());
                                crate::sheaf_view::show_stage();
                            }
                        },
                    );
                    asking = false;
                }
                if theme::subtle_button(ui, "やめる").clicked() {
                    asking = false;
                }
            });
        });
    }
    with(|st| {
        st.asking = asking;
        // 送って消したものを、書き戻さない
        if st.asking || !st.request.is_empty() {
            st.request = request;
        }
    });
    if all.is_empty() {
        caption(ui, "いまの内容と違う所はありません", p.weak);
    }
}

fn apply(ctx: &egui::Context, d: &SheafDetail, skip: Vec<String>) {
    let id = d.id;
    let req = DraftApply {
        skip: Some(skip),
        seq: d.seq,
        rev: Some(d.rev),
    };
    let done = std::rc::Rc::new(RefCell::new(None));
    let slot = done.clone();
    let ctx2 = ctx.clone();
    crate::sheaf_detail::send(
        ctx,
        id,
        async move {
            let r = crate::api::apply_draft(id, &req).await?;
            *slot.borrow_mut() = Some(r);
            crate::api::fetch_sheaf(id).await
        },
        move |_| {
            let Some(r) = done.borrow_mut().take() else {
                return;
            };
            let mut text = format!("反映しました（論文 {} 件）", r.papers);
            if r.skipped > 0 {
                text.push_str(&format!("。選ばなかった {} 件は変えていません", r.skipped));
            }
            if !r.failed.is_empty() {
                text.push_str(&format!("。取り込めなかった論文: {}", r.failed.join("、")));
            }
            crate::sheaf_detail::set_notice(Some(text));
            crate::agent_runs::close_stage();
            crate::webmcp::decided(
                id,
                "applied",
                &serde_json::json!({ "papers": r.papers, "left_out": r.skipped, "failed": r.failed }),
            );
            crate::webmcp::refresh_views(&ctx2);
        },
    );
}
