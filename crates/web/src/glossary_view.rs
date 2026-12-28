//! 用語集（論文ライブラリの「用語集」）: 決まった訳を登録する。自分だけか、共有グループのメンバー全員に効く。

use std::cell::RefCell;

use eframe::egui::{self, RichText};
use paper_reader_shared::glossary::{
    GlossaryImport, GlossaryResponse, MAX_SOURCE_CHARS, MAX_TARGET_CHARS, MAX_TERM_NOTE_CHARS,
    Term, TermPut,
};

use crate::text_field::TextField;
use crate::theme::{self, Palette};

#[derive(Default)]
struct State {
    data: Option<GlossaryResponse>,
    loading: bool,
    /// 出している用語集（0 は自分だけ）
    group: i64,
    form: TermPut,
    table: String,
    message: Option<(bool, String)>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

pub fn mark_stale() {
    with(|s| s.data = None);
}

/// 送って、応答で一覧を置き換える。成功したら `done`（入力を空にするなど）。
fn run(
    ctx: &egui::Context,
    fut: impl std::future::Future<Output = Result<GlossaryResponse, String>> + 'static,
    done: impl FnOnce(&mut State) + 'static,
) {
    with(|s| {
        s.loading = true;
        s.message = None;
    });
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let r = fut.await;
        with(|s| {
            s.loading = false;
            match r {
                Ok(d) => {
                    s.data = Some(d);
                    done(s);
                }
                Err(e) => {
                    s.data.get_or_insert_with(GlossaryResponse::default);
                    s.message = Some((false, e));
                }
            }
        });
        ctx.request_repaint();
    });
}

pub fn page(ui: &mut egui::Ui, p: &Palette) {
    let ctx = ui.ctx().clone();
    crate::members_view::ensure_groups(&ctx);
    if with(|s| s.data.is_none() && !s.loading) {
        run(&ctx, crate::api::fetch_glossary(), |_| {});
    }
    let (data, loading, mut group, message) =
        with(|s| (s.data.clone(), s.loading, s.group, s.message.clone()));
    ui.horizontal_wrapped(|ui| {
        ui.selectable_value(&mut group, 0, "自分だけ");
        for g in crate::members_view::cached_groups()
            .iter()
            .filter(|g| g.my_role.is_some())
        {
            ui.selectable_value(&mut group, g.id, format!("\u{E68E} {}", g.name));
        }
    });
    with(|s| s.group = group);
    ui.label(
        RichText::new(if group == 0 {
            "自分の和訳・解説・要点・対訳で、この訳を使います。グループの用語集と重なるときは、こちらが優先です"
        } else {
            "このグループのメンバー全員の和訳・解説・要点・対訳で、この訳を使います。直せるのは、登録した人とグループの管理者です"
        })
        .size(theme::caption())
        .color(p.weak),
    );
    if let Some((ok, m)) = message {
        ui.label(RichText::new(m).color(if ok { p.ok } else { p.error }));
    }
    ui.add_space(6.0);
    form(ui, p, group, loading);
    import(ui, p, group, loading);
    ui.add_space(8.0);
    let Some(data) = data else {
        ui.spinner();
        return;
    };
    let query = crate::list_search::field(ui, p, "glossary", "原語・訳で探す");
    let terms: Vec<&Term> = data.terms.iter().filter(|t| t.group_id == group).collect();
    let shown: Vec<&&Term> = terms
        .iter()
        .filter(|t| {
            paper_reader_shared::listing::matches_query(&[&t.source, &t.target, &t.note], &query)
        })
        .collect();
    crate::list_search::count_label(ui, p, shown.len(), terms.len());
    for t in shown {
        row(ui, p, t);
    }
}

fn form(ui: &mut egui::Ui, p: &Palette, group: i64, loading: bool) {
    let ctx = ui.ctx().clone();
    let mut f = with(|s| s.form.clone());
    theme::card(ui, |ui| {
        ui.label(RichText::new("登録する").strong().color(p.strong));
        ui.horizontal_wrapped(|ui| {
            for (text, hint, max, w) in [
                (
                    &mut f.source,
                    "原語（例: solid electrolyte）",
                    MAX_SOURCE_CHARS,
                    200.0,
                ),
                (
                    &mut f.target,
                    "訳（例: 固体電解質）",
                    MAX_TARGET_CHARS,
                    180.0,
                ),
                (&mut f.note, "メモ（任意）", MAX_TERM_NOTE_CHARS, 180.0),
            ] {
                theme::add_text_edit(
                    ui,
                    TextField::singleline(text)
                        // 同じ行で作る欄は、名前で見分ける
                        .id_salt(hint)
                        .hint_text(hint)
                        .char_limit(max)
                        .desired_width(w),
                );
            }
            let ready = !loading && !f.source.trim().is_empty() && !f.target.trim().is_empty();
            if theme::primary_button(ui, "登録", ready).clicked() {
                let req = TermPut {
                    group_id: group,
                    ..f.clone()
                };
                run(&ctx, async move { crate::api::put_term(&req).await }, |s| {
                    s.form = TermPut::default()
                });
            }
        });
    });
    with(|s| {
        if !s.loading {
            s.form = f;
        }
    });
}

fn import(ui: &mut egui::Ui, p: &Palette, group: i64, loading: bool) {
    egui::CollapsingHeader::new("表をまとめて登録する")
        .id_salt("glossary_import")
        .show(ui, |ui| {
            ui.label(
                RichText::new("Excel の「原語・訳・メモ」の列をコピーして貼ります（カンマ区切りも読めます）。同じ原語は新しい訳に変わります")
                    .size(theme::caption())
                    .color(p.weak),
            );
            let mut table = with(|s| s.table.clone());
            theme::add_text_edit(
                ui,
                TextField::multiline(&mut table)
                    .desired_rows(4)
                    .desired_width(f32::INFINITY),
            );
            if theme::secondary_button(ui, "まとめて登録").clicked()
                && !loading
                && !table.trim().is_empty()
            {
                let req = GlossaryImport {
                    group_id: group,
                    text: table.clone(),
                };
                run(
                    ui.ctx(),
                    async move { crate::api::import_glossary(&req).await },
                    |s| {
                        s.table.clear();
                        s.message = Some((true, "登録しました".into()));
                    },
                );
            }
            with(|s| {
                if !s.loading {
                    s.table = table;
                }
            });
        });
}

fn row(ui: &mut egui::Ui, p: &Palette, t: &Term) {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(&t.source).strong().color(p.strong));
        ui.label(RichText::new("→").color(p.weak));
        ui.label(RichText::new(&t.target).color(p.text));
        if !t.note.is_empty() {
            ui.label(RichText::new(&t.note).size(theme::caption()).color(p.weak));
        }
        if !t.can_edit {
            return;
        }
        if theme::subtle_button(ui, "直す").clicked() {
            with(|s| {
                s.form = TermPut {
                    group_id: t.group_id,
                    source: t.source.clone(),
                    target: t.target.clone(),
                    note: t.note.clone(),
                };
            });
        }
        if theme::confirm_delete_button(
            ui,
            ("term_delete", t.id),
            "削除",
            "この用語を削除します。",
            true,
        ) {
            let id = t.id;
            run(
                ui.ctx(),
                async move {
                    crate::api::delete_term(id).await?;
                    crate::api::fetch_glossary().await
                },
                |_| {},
            );
        }
    });
}
