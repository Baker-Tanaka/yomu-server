//! 新着のお知らせ（論文ライブラリの「新着のお知らせ」）: 週に 1 回、登録した言葉で arXiv の新しい論文を探す。

use std::cell::RefCell;

use eframe::egui::{self, RichText};
use paper_reader_shared::watch::{
    MAX_WATCH_NAME_CHARS, Watch, WatchItem, WatchPut, WatchesResponse,
};

use crate::state::SharedRef;
use crate::text_field::TextField;
use crate::theme::{self, Palette};

#[derive(Default, Clone)]
struct Form {
    /// 直しているお知らせ（None なら新しく作る）
    id: Option<i64>,
    open: bool,
    name: String,
    /// 1 行に 1 つ
    queries: String,
    webhook: String,
    /// 前からの Teams への送り先を外す
    remove_teams: bool,
    had_teams: bool,
    /// 結びつける Sheaf（0 なら無し）
    sheaf_id: i64,
}

#[derive(Default)]
struct State {
    data: Option<WatchesResponse>,
    loading: bool,
    error: Option<String>,
    form: Form,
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

/// まだ見ていない新着の数（左の一覧に出す）。
pub fn unseen() -> Option<usize> {
    with(|s| {
        s.data
            .as_ref()
            .map(WatchesResponse::unseen)
            .filter(|n| *n > 0)
    })
}

/// この Sheaf に結びつけたお知らせがあるかと、見つけた論文（まだなら読みに行く）。
pub fn for_sheaf(ctx: &egui::Context, id: i64) -> (bool, Vec<WatchItem>) {
    ensure_loaded(ctx);
    with(|s| {
        let all = s.data.iter().flat_map(|d| &d.watches);
        let mine: Vec<&Watch> = all.filter(|w| w.sheaf_id == id).collect();
        let items = mine.iter().flat_map(|w| w.items.clone()).collect();
        (!mine.is_empty(), items)
    })
}

/// Sheaf の新着の言葉を書く欄を開く（もうあれば、直す）。
pub fn edit_for_sheaf(id: i64, name: &str) {
    with(|s| {
        let old = s
            .data
            .iter()
            .flat_map(|d| &d.watches)
            .find(|w| w.sheaf_id == id);
        s.form = match old {
            Some(w) => form_of(w),
            None => Form {
                open: true,
                name: name.chars().take(MAX_WATCH_NAME_CHARS).collect(),
                sheaf_id: id,
                ..Default::default()
            },
        };
    });
}

fn form_of(w: &Watch) -> Form {
    Form {
        id: Some(w.id),
        open: true,
        name: w.name.clone(),
        queries: w.queries.join("\n"),
        had_teams: w.teams,
        sheaf_id: w.sheaf_id,
        ..Default::default()
    }
}

fn run(
    ctx: &egui::Context,
    fut: impl std::future::Future<Output = Result<WatchesResponse, String>> + 'static,
    close_form: bool,
) {
    with(|s| {
        s.loading = true;
        s.error = None;
    });
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let r = fut.await;
        with(|s| {
            s.loading = false;
            match r {
                Ok(d) => {
                    s.data = Some(d);
                    if close_form {
                        s.form = Form::default();
                    }
                }
                Err(e) => {
                    s.data.get_or_insert_with(WatchesResponse::default);
                    s.error = Some(e);
                }
            }
        });
        ctx.request_repaint();
    });
}

/// 読んでいなければ読む（論文ライブラリを開いたとき。件数を出すため）。
pub fn ensure_loaded(ctx: &egui::Context) {
    if with(|s| s.data.is_none() && !s.loading) {
        run(ctx, crate::api::fetch_watches(), false);
    }
}

pub fn page(this: &SharedRef, ui: &mut egui::Ui, p: &Palette) {
    let ctx = ui.ctx().clone();
    ensure_loaded(&ctx);
    let (data, loading, error, form) =
        with(|s| (s.data.clone(), s.loading, s.error.clone(), s.form.clone()));
    if let Some(e) = error {
        ui.label(RichText::new(e).color(p.error));
    }
    ui.horizontal_wrapped(|ui| {
        if !form.open && theme::primary_button(ui, "＋ お知らせを作る", !loading).clicked()
        {
            with(|s| {
                s.form = Form {
                    open: true,
                    ..Default::default()
                };
            });
        }
        if data.as_ref().is_some_and(|d| d.unseen() > 0)
            && theme::subtle_button(ui, "全部見たことにする").clicked()
        {
            run(
                &ctx,
                async {
                    crate::api::mark_watches_seen().await?;
                    crate::api::fetch_watches().await
                },
                false,
            );
        }
        if loading {
            ui.spinner();
            ui.label(RichText::new("読み込み中…").color(p.weak));
        }
    });
    if form.open {
        editor(ui, p, form, loading);
    }
    let Some(data) = data else { return };
    if data.watches.is_empty() && !loading {
        caption(
            ui,
            p,
            "まだありません。追いかけたいテーマの英語の言葉を登録すると、毎週月曜の朝に新しい論文を探します",
        );
    }
    for w in &data.watches {
        ui.add_space(8.0);
        theme::card(ui, |ui| watch(this, ui, p, w, loading));
    }
}

fn editor(ui: &mut egui::Ui, p: &Palette, mut f: Form, loading: bool) {
    let ctx = ui.ctx().clone();
    let mut close = false;
    theme::card(ui, |ui| {
        caption(ui, p, "名前");
        theme::add_text_edit(
            ui,
            TextField::singleline(&mut f.name)
                .hint_text("例: 全固体電池")
                .char_limit(MAX_WATCH_NAME_CHARS)
                .desired_width(280.0),
        );
        caption(ui, p, "探す言葉（英語。1 行に 1 つ、5 つまで）");
        theme::add_text_edit(
            ui,
            TextField::multiline(&mut f.queries)
                .hint_text("例: solid state battery sulfide electrolyte")
                .desired_rows(3)
                .desired_width(f32::INFINITY),
        );
        caption(
            ui,
            p,
            "Teams にも送る（任意）: チャネルの「ワークフロー」で作った Webhook の URL。送るのは名前と、見つけた論文の題名・リンクだけです",
        );
        let hint = if f.had_teams {
            "登録済み。変えるときだけ入れてください"
        } else {
            "https://…"
        };
        theme::add_text_edit(
            ui,
            TextField::singleline(&mut f.webhook)
                .hint_text(hint)
                .desired_width(f32::INFINITY),
        );
        if f.had_teams {
            ui.checkbox(&mut f.remove_teams, "Teams に送るのをやめる");
        }
        ui.horizontal(|ui| {
            let ready = !loading && !f.queries.trim().is_empty();
            if theme::primary_button(ui, "保存して探す", ready).clicked() {
                let webhook = match (f.remove_teams, f.webhook.trim()) {
                    (true, _) => Some(String::new()),
                    (false, "") => None,
                    (false, u) => Some(u.to_string()),
                };
                let req = WatchPut {
                    name: f.name.clone(),
                    queries: f.queries.lines().map(str::to_string).collect(),
                    webhook,
                    sheaf_id: f.sheaf_id,
                };
                let id = f.id;
                // 新しく作るときはサーバーが探す。直したときは、ここで探しに行く
                run(
                    &ctx,
                    async move {
                        let saved = crate::api::save_watch(id, &req).await?;
                        match id {
                            Some(id) => crate::api::check_watch(id).await,
                            None => Ok(saved),
                        }
                    },
                    true,
                );
            }
            close = theme::subtle_button(ui, "やめる").clicked();
        });
    });
    with(|s| {
        if close {
            s.form = Form::default();
        } else if s.form.open {
            s.form = f;
        }
    });
}

fn watch(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, w: &Watch, loading: bool) {
    let ctx = ui.ctx().clone();
    ui.horizontal_wrapped(|ui| {
        theme::section_title(ui, &format!("\u{E0CE} {}", w.name));
        if w.sheaf_id > 0 {
            theme::chip(ui, "\u{E466} Sheaf の新着", p.accent, p.accent_soft);
        }
        if w.teams {
            theme::chip(ui, "Teams にも送る", p.ok, p.ok.gamma_multiply(0.12));
        }
        let id = w.id;
        if theme::subtle_button(ui, "今すぐ探す").clicked() && !loading {
            run(
                &ctx,
                async move { crate::api::check_watch(id).await },
                false,
            );
        }
        if theme::subtle_button(ui, "直す").clicked() {
            with(|s| s.form = form_of(w));
        }
        if theme::confirm_delete_button(
            ui,
            ("watch_delete", w.id),
            "削除",
            "このお知らせと、見つけた論文の一覧を削除します。",
            !loading,
        ) {
            run(
                &ctx,
                async move {
                    crate::api::delete_watch(id).await?;
                    crate::api::fetch_watches().await
                },
                false,
            );
        }
    });
    let checked = if w.checked_at > 0 {
        format!("最後に探した時刻 {}", crate::app::format_time(w.checked_at))
    } else {
        "まだ探していません".to_string()
    };
    caption(ui, p, &format!("{}・{checked}", w.queries.join(" / ")));
    if !w.last_error.is_empty() {
        ui.label(
            RichText::new(format!("前回うまくいきませんでした: {}", w.last_error))
                .size(theme::caption())
                .color(p.error),
        );
    }
    if w.items.is_empty() {
        caption(ui, p, "この 2 週間に出た論文は見つかりませんでした");
    }
    for i in w.items.iter().take(30) {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            if !i.seen {
                theme::chip(ui, "新着", p.accent, p.accent_soft);
            }
            ui.label(RichText::new(&i.item.title).strong().color(p.strong));
        });
        caption(
            ui,
            p,
            &format!(
                "{}・{}",
                crate::app::authors_line(&i.item.authors),
                i.item.published
            ),
        );
        ui.horizontal_wrapped(|ui| {
            if theme::secondary_button(ui, "読む").clicked() {
                crate::library_view::close(this, &ctx);
                crate::state::open_by_id(this, &ctx, &i.item.id);
            }
            crate::mylib_view::mine_button(ui, p, &i.item.id, &i.item.title, &i.item.authors);
        });
    }
}

fn caption(ui: &mut egui::Ui, p: &Palette, text: &str) {
    ui.label(RichText::new(text).size(theme::caption()).color(p.weak));
}
