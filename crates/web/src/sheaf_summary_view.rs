//! Sheaf の「まとめ」: 知りたいこと・今の結論・未解決の点と、AI に頼む・新着・報告・共有。

use std::cell::RefCell;

use eframe::egui::{self, RichText};
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};
use paper_reader_shared::agent::Decision;
use paper_reader_shared::agent_run::RunStart;
use paper_reader_shared::sheaf::{SheafDetail, SheafInfo, SheafPaper, SheafUpdate};
use paper_reader_shared::sheaf_body::{
    MAX_CONCLUSION, MAX_OPEN_POINTS, MAX_QUESTION, SheafBody, mark_confidential, report,
};
use paper_reader_shared::sheaf_prompt::{SheafTask, sheaf_prompt};

use crate::state::SharedRef;
use crate::text_field::TextField;
use crate::theme::{self, Palette};

#[derive(Default)]
struct State {
    /// 直しているもの（Sheaf の番号、知りたいこと、結論、未解決の点を 1 行に 1 つ）
    edit: Option<(i64, String, String, String)>,
    sharing: bool,
    only: bool,
    groups: Vec<i64>,
    cache: CommonMarkCache,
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

/// Markdown を描く。AI やほかの人が書いた文なので、リンクは http・https だけを開く。
pub fn markdown(ui: &mut egui::Ui, id: impl std::hash::Hash + std::fmt::Debug, text: &str) {
    let text = paper_reader_shared::normalize_math_delimiters(text);
    ui.push_id(id, |ui| {
        with(|s| {
            CommonMarkViewer::new()
                .render_math_fn(Some(&crate::math_view::show))
                .show(ui, &mut s.cache, &text);
        });
    });
    ui.ctx().output_mut(|o| {
        o.commands.retain(|c| match c {
            egui::OutputCommand::OpenUrl(u) => paper_reader_shared::note::is_safe_link(&u.url),
            _ => true,
        });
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
    let editing = with(|s| s.edit.clone()).filter(|e| e.0 == d.id);
    match editing {
        Some(e) => editor(ui, d, e, busy),
        None => body(ui, p, info, d),
    }
    ui.add_space(12.0);
    if info.mine {
        ask_ai(ui, p, info, d, busy);
        ui.add_space(12.0);
        news(this, ui, p, info, busy);
        ui.add_space(12.0);
    }
    outputs(ui, p, info, &d.body, d);
    if info.mine {
        ui.add_space(12.0);
        sharing(ui, p, info, busy);
    }
}

/// 質問の答えを今の結論の下に足して、編集の欄を開く（保存するまで変わらない）。
pub fn edit_with(d: &SheafDetail, answer: &str) {
    let b = &d.body;
    // 根拠の番号は、会話の中でしか意味が無い
    let text = paper_reader_shared::sheaf_chat::without_numbers(answer);
    let conclusion = if b.conclusion.is_empty() {
        text
    } else {
        format!("{}\n\n{text}", b.conclusion)
    };
    with(|s| {
        s.edit = Some((
            d.id,
            b.question.clone(),
            conclusion,
            b.open_points.join("\n"),
        ));
    });
}

fn body(ui: &mut egui::Ui, p: &Palette, info: &SheafInfo, d: &SheafDetail) {
    let b = &d.body;
    theme::card(ui, |ui| {
        theme::section_title(ui, "知りたいこと");
        if b.question.is_empty() {
            caption(
                ui,
                "まだありません。1 文で書くと、AI がそれに沿って調べます（例: 室温で 10 mS/cm を超える固体電解質と、その作り方は？）",
                p.weak,
            );
        } else {
            ui.label(
                RichText::new(&b.question)
                    .size(theme::title())
                    .color(p.strong),
            );
        }
        ui.add_space(8.0);
        theme::section_title(ui, "今の結論");
        if d.withheld {
            caption(
                ui,
                "社外秘の論文を含むため、結論と未解決の点は出していません",
                p.weak,
            );
        } else if b.conclusion.is_empty() {
            caption(ui, "まだありません", p.weak);
        } else {
            markdown(ui, ("sheaf_conclusion", d.id), &b.conclusion);
        }
        if !b.open_points.is_empty() {
            ui.add_space(8.0);
            theme::section_title(ui, "未解決の点");
            for o in &b.open_points {
                ui.label(RichText::new(format!("・{o}")).color(p.text));
            }
        }
        if info.mine && theme::subtle_button(ui, "\u{E3B4} 直す").clicked() {
            with(|s| {
                s.edit = Some((
                    d.id,
                    b.question.clone(),
                    b.conclusion.clone(),
                    b.open_points.join("\n"),
                ));
            });
        }
    });
}

fn editor(
    ui: &mut egui::Ui,
    d: &SheafDetail,
    (id, mut question, mut conclusion, mut points): (i64, String, String, String),
    busy: bool,
) {
    let ctx = ui.ctx().clone();
    let mut close = false;
    theme::card(ui, |ui| {
        for (title, text, salt, max, rows) in [
            (
                "知りたいこと",
                &mut question,
                "sheaf_question",
                MAX_QUESTION,
                2,
            ),
            (
                "今の結論（Markdown）",
                &mut conclusion,
                "sheaf_conclusion",
                MAX_CONCLUSION,
                8,
            ),
            (
                "未解決の点（1 行に 1 つ）",
                &mut points,
                "sheaf_points",
                MAX_OPEN_POINTS * 300,
                3,
            ),
        ] {
            theme::section_title(ui, title);
            theme::add_text_edit(
                ui,
                TextField::multiline(text)
                    .id_salt(salt)
                    .char_limit(max)
                    .desired_rows(rows)
                    .desired_width(f32::INFINITY),
            );
        }
        ui.horizontal(|ui| {
            if theme::primary_button(ui, "保存", !busy).clicked() {
                let next = SheafBody {
                    question: question.clone(),
                    conclusion: conclusion.clone(),
                    open_points: points.lines().map(str::to_string).collect(),
                    ..d.body.clone()
                };
                crate::sheaf_detail::save(&ctx, d, next, |_| with(|s| s.edit = None));
            }
            close = theme::subtle_button(ui, "やめる").clicked();
        });
    });
    with(|s| {
        s.edit = (!close).then_some((id, question, conclusion, points));
    });
}

/// AI に頼む: この Mac の AI はボタン 1 つで、外の AI は任せるスイッチと頼む文で。
fn ask_ai(ui: &mut egui::Ui, p: &Palette, info: &SheafInfo, d: &SheafDetail, busy: bool) {
    let ctx = ui.ctx().clone();
    theme::card(ui, |ui| {
        theme::section_title(ui, "AI に頼む");
        let preparing = crate::agent_runs::preparing(&ctx, info.id);
        let live = preparing.is_some() || crate::agent_runs::is_busy(info.id);
        let asked = !d.body.question.is_empty();
        let missing = if !asked {
            Some("「知りたいこと」を書くと、頼めます")
        } else if info.papers.is_empty() {
            Some("「論文」のタブで論文を入れると、頼めます")
        } else {
            None
        };
        ui.horizontal_wrapped(|ui| {
            if theme::primary_button(
                ui,
                "この Mac の AI に任せる",
                !busy && !live && missing.is_none(),
            )
            .on_hover_text(
                "入れてある論文を読み、比較表の空きと結論を下書きします。文書は外に送りません",
            )
            .clicked()
            {
                crate::agent_runs::start_local(info.id);
            }
            if info.ai {
                crate::copilot_view::button(ui, info, d, !busy && !live && asked);
                let requested = d.draft.as_ref().is_some_and(|s| !s.request.is_empty());
                ui.menu_button("ほかの AI に頼む文 ▾", |ui| {
                    for t in SheafTask::ALL {
                        if t == SheafTask::Revise && !requested {
                            continue;
                        }
                        if ui.button(t.label()).clicked() {
                            ctx.copy_text(sheaf_prompt(t, Some((info.id, &info.name)), ""));
                            crate::sheaf_detail::set_notice(Some(format!(
                                "「{}」の頼む文をコピーしました。AI に貼り付けて渡します",
                                t.label()
                            )));
                            ui.close();
                        }
                    }
                });
            }
            let past = crate::agent_runs::past(info.id);
            if !past.is_empty() && !live {
                ui.menu_button("前の作業 ▾", |ui| {
                    for (run, ai, at) in past {
                        let label = format!("{}　{ai}", crate::app::format_time(at));
                        if ui.button(label).clicked() {
                            crate::agent_runs::replay(run);
                            ui.close();
                        }
                    }
                });
            }
        });
        if let Some(m) = missing {
            caption(ui, m, p.weak);
        }
        if let Some((done, all)) = preparing {
            ui.horizontal_wrapped(|ui| {
                ui.add(egui::Spinner::new().size(theme::body()));
                let text = if all == 0 {
                    "論文を確かめています".to_string()
                } else {
                    format!("始める前に、論文の本文を読み込んでいます（{all} 本のうち {done} 本）")
                };
                caption(ui, &text, p.weak);
                if done > 0 && theme::quiet_button(ui, &format!("{done} 本で始める")).clicked()
                {
                    crate::agent_runs::cancel_local();
                    crate::agent_runs::start(&ctx, info.id, RunStart::default());
                }
                if theme::quiet_button(ui, "やめる").clicked() {
                    crate::agent_runs::cancel_local();
                }
            });
        }
        if let Some(e) = crate::agent_runs::error(info.id) {
            caption(ui, &e, p.error);
        }
        let mut on = info.ai;
        theme::switch_row(
            ui,
            &mut on,
            "外の AI にも任せる",
            Some("Claude Code や Copilot がこの Sheaf を読み、新しい論文も探して下書きを書けます"),
        );
        if on != info.ai && !busy {
            crate::sheaf_view::update(
                &ctx,
                info.id,
                SheafUpdate {
                    ai: Some(on),
                    ..Default::default()
                },
            );
        }
    });
}

/// この Sheaf に結びつけた新着のお知らせ。
fn news(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, info: &SheafInfo, busy: bool) {
    let ctx = ui.ctx().clone();
    theme::card(ui, |ui| {
        theme::section_title(ui, "\u{E0CE} 新着");
        let (watching, items) = crate::watch_view::for_sheaf(&ctx, info.id);
        let fresh: Vec<_> = items
            .iter()
            .filter(|i| !info.has_paper(&i.item.id))
            .collect();
        if !watching {
            caption(
                ui,
                "テーマの言葉を登録すると、毎週月曜の朝に arXiv の新しい論文を探し、ここと AI に知らせます",
                p.weak,
            );
        } else if fresh.is_empty() {
            caption(ui, "まだ入れていない新着はありません", p.weak);
        }
        for i in fresh.iter().take(10) {
            ui.horizontal_wrapped(|ui| {
                if theme::subtle_button(ui, "＋ 入れる").clicked() && !busy {
                    crate::sheaf_view::update(
                        &ctx,
                        info.id,
                        SheafUpdate {
                            add_papers: vec![SheafPaper {
                                key: paper_reader_shared::library::arxiv_base_id(&i.item.id)
                                    .unwrap_or(&i.item.id)
                                    .to_string(),
                                title: i.item.title.clone(),
                                authors: i.item.authors.clone(),
                                ..Default::default()
                            }],
                            ..Default::default()
                        },
                    );
                }
                ui.label(RichText::new(&i.item.title).color(p.text));
                caption(ui, &i.item.published, p.weak);
            });
        }
        if fresh.len() > 10 {
            caption(ui, &format!("ほかに {} 件", fresh.len() - 10), p.weak);
        }
        let label = if watching {
            "探す言葉を直す"
        } else {
            "＋ このテーマの新着を追う"
        };
        if theme::subtle_button(ui, label).clicked() {
            crate::watch_view::edit_for_sheaf(info.id, &info.name);
            crate::library_view::set_view(this, &ctx, crate::library_view::LibraryView::Watch);
        }
    });
}

/// 報告の Markdown。
pub fn report_of(info: &SheafInfo, date: i64, b: &SheafBody, d: &SheafDetail) -> String {
    let skipped: Vec<(String, String)> = d
        .history
        .iter()
        .filter(|h| h.undone_at == 0 && h.created_at <= date)
        .flat_map(|h| &h.items)
        .filter(|i| {
            matches!(i.decision, Decision::SkippedByAi | Decision::SkippedByUser)
                && !info.has_paper(&i.key)
        })
        .map(|i| (i.title.clone(), i.reason_text()))
        .collect();
    let (papers, secret) = mark_confidential(&crate::sheaf_table_view::titles(info), &d.secret);
    let mut notices: Vec<&str> = secret.as_deref().into_iter().collect();
    if d.withheld {
        notices.push("社外秘の論文を含むため、結論と未解決の点は出していません。");
    }
    report(
        &info.name,
        &crate::app::format_time(date),
        b,
        &papers,
        &skipped,
        &notices,
    )
}

fn outputs(ui: &mut egui::Ui, p: &Palette, info: &SheafInfo, b: &SheafBody, d: &SheafDetail) {
    theme::section_title(ui, "報告");
    caption(
        ui,
        "問い・結論・比較表（確かさの印つき）・見送った論文・文献を 1 つにまとめます。未確認の値には印が付きます",
        p.weak,
    );
    ui.horizontal_wrapped(|ui| {
        let now = (js_sys::Date::now() / 1000.0) as i64;
        if theme::secondary_button(ui, "Markdown でコピー").clicked() {
            ui.ctx().copy_text(report_of(info, now, b, d));
            crate::sheaf_detail::set_notice(Some("報告をコピーしました".into()));
        }
        if theme::subtle_button(ui, "ファイルで保存（.md）").clicked() {
            let name = format!("{}.md", crate::lineage_view::safe_file_name(&info.name));
            let (_, text) = crate::lineage_view::download_text(
                &name,
                "text/markdown",
                &report_of(info, now, b, d),
            );
            crate::sheaf_detail::set_notice(Some(text));
        }
        crate::obsidian_view::buttons(ui, info, d);
    });
    crate::obsidian_view::after(ui, p, info, d);
}

fn sharing(ui: &mut egui::Ui, p: &Palette, info: &SheafInfo, busy: bool) {
    let ctx = ui.ctx().clone();
    ui.horizontal_wrapped(|ui| {
        theme::section_title(ui, "\u{E4D6} 共有");
        if info.shared {
            theme::chip(ui, "共有中", p.accent, p.accent_soft);
        }
        if theme::subtle_button(ui, "範囲を選ぶ").clicked() {
            with(|s| {
                s.sharing = !s.sharing;
                s.only = !info.groups.is_empty();
                s.groups = info.groups.clone();
            });
        }
    });
    if !with(|s| s.sharing) {
        return;
    }
    crate::members_view::ensure_groups(&ctx);
    theme::card(ui, |ui| {
        caption(
            ui,
            "メンバーは読むだけです。下書きと履歴は見せません。社外秘の論文は出さず、社外秘の論文が 1 つでもあれば、結論と未解決の点も出しません",
            p.weak,
        );
        let (mut only, mut ids) = with(|s| (s.only, s.groups.clone()));
        crate::members_view::scope_picker(ui, p, ("sheaf_scope", info.id), &mut only, &mut ids);
        with(|s| {
            s.only = only;
            s.groups = ids.clone();
        });
        let send = |shared: bool, groups: Option<Vec<i64>>| {
            with(|s| s.sharing = false);
            crate::sheaf_view::update(
                &ctx,
                info.id,
                SheafUpdate {
                    shared: Some(shared),
                    groups,
                    ..Default::default()
                },
            );
        };
        ui.horizontal_wrapped(|ui| {
            let label = if info.shared {
                "範囲を更新"
            } else {
                "共有する"
            };
            // 「グループだけ」で 1 つも選んでいないときは、全員に広げない
            let ready = !busy && (!only || !ids.is_empty());
            if theme::primary_button(ui, label, ready).clicked() {
                send(true, Some(if only { ids.clone() } else { Vec::new() }));
            }
            if info.shared && theme::subtle_button(ui, "共有をやめる").clicked() && !busy {
                send(false, None);
            }
        });
    });
}
