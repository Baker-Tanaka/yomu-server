//! 抄読会: 共有グループの中で、論文の場所にコメントを付けて話し合う（「この論文」→「抄読会」）。
//! グループの画面には、話し合っている論文の一覧を出す。

use std::cell::RefCell;
use std::collections::HashMap;

use eframe::egui::{self, RichText};
use paper_reader_shared::discussion::{
    Comment, CommentPut, Discussion, MAX_COMMENT_CHARS, threads, to_markdown,
};
use paper_reader_shared::group::GroupInfo;

use crate::state::SharedRef;
use crate::text_field::TextField;
use crate::theme::{self, Palette};

#[derive(Default)]
struct State {
    group: Option<i64>,
    /// 出しているコメントの、グループと論文
    loaded: Option<(i64, String)>,
    loading: bool,
    comments: Vec<Comment>,
    draft: String,
    /// 返信先と、書きかけの返信
    reply: Option<(i64, String)>,
    error: Option<String>,
    lists: HashMap<i64, Option<Vec<Discussion>>>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

/// AI エージェントが書いた下書きを、書きかけの文のあとに足す（送るのは利用者）。
pub fn add_draft(text: &str) {
    with(|s| {
        if !s.draft.trim().is_empty() {
            s.draft.push_str("\n\n");
        }
        s.draft.push_str(text);
        s.draft = s.draft.chars().take(MAX_COMMENT_CHARS).collect();
    });
}

fn apply(group: i64, key: &str, r: Result<Vec<Comment>, String>, clear: bool) {
    with(|s| {
        // 待っている間に、ほかのグループ・論文に切り替えたら捨てる
        if s.loaded.as_ref() != Some(&(group, key.to_string())) {
            return;
        }
        s.loading = false;
        match r {
            Ok(c) => {
                s.comments = c;
                s.error = None;
                if clear {
                    s.draft.clear();
                    s.reply = None;
                }
            }
            Err(e) => s.error = Some(e),
        }
    });
}

fn load(ctx: &egui::Context, group: i64, key: &str) {
    with(|s| {
        s.loaded = Some((group, key.to_string()));
        s.loading = true;
        s.comments.clear();
    });
    let (ctx, key) = (ctx.clone(), key.to_string());
    wasm_bindgen_futures::spawn_local(async move {
        let r = crate::api::fetch_comments(group, &key).await;
        apply(group, &key, r.map(|r| r.comments), false);
        ctx.request_repaint();
    });
}

fn send(ctx: &egui::Context, group: i64, c: CommentPut) {
    with(|s| {
        s.loading = true;
        s.lists.clear();
    });
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let r = crate::api::post_comment(group, &c).await;
        apply(group, &c.key, r.map(|r| r.comments), true);
        ctx.request_repaint();
    });
}

fn remove(ctx: &egui::Context, group: i64, key: &str, id: i64) {
    let (ctx, key) = (ctx.clone(), key.to_string());
    wasm_bindgen_futures::spawn_local(async move {
        let r = match crate::api::delete_comment(group, id).await {
            Ok(()) => crate::api::fetch_comments(group, &key).await,
            Err(e) => Err(e),
        };
        apply(group, &key, r.map(|r| r.comments), false);
        ctx.request_repaint();
    });
}

/// コメントを付ける場所: 選んでいる文字、無ければ画面のいちばん上。
fn here(this: &SharedRef, key: &str) -> (u32, String) {
    if key.starts_with("pdf:") {
        return crate::pdf_app::selected_quote()
            .unwrap_or_else(|| (crate::pdf_app::current_page().unwrap_or(1), String::new()));
    }
    let selected = this.borrow().selection.as_ref().map(|s| s.text.clone());
    let loc = crate::dom::reading_line(selected.is_some()).map_or(0, |l| l.block);
    (loc, selected.unwrap_or_default())
}

pub fn panel(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, key: &str) {
    let ctx = ui.ctx().clone();
    crate::members_view::ensure_groups(&ctx);
    // 読み書きできるのは、入っているグループだけ
    let groups: Vec<GroupInfo> = crate::members_view::cached_groups()
        .into_iter()
        .filter(|g| g.my_role.is_some())
        .collect();
    let Some(first) = groups.first() else {
        caption(
            ui,
            p,
            "抄読会は、共有グループの中で論文に書き込みながら話し合う場所です。グループに入ると使えます",
        );
        return;
    };
    let mut group = with(|s| s.group)
        .filter(|g| groups.iter().any(|x| x.id == *g))
        .unwrap_or(first.id);
    ui.horizontal_wrapped(|ui| {
        for g in &groups {
            ui.selectable_value(&mut group, g.id, format!("\u{E68E} {}", g.name));
        }
    });
    with(|s| s.group = Some(group));
    if with(|s| s.loaded.as_ref() != Some(&(group, key.to_string()))) {
        load(&ctx, group, key);
    }
    caption(
        ui,
        p,
        "このグループのメンバーだけが読めます。本文を選んでから書くと、その文を引いて書き込めます",
    );
    let (loc, quote) = here(this, key);
    let mut draft = with(|s| s.draft.clone());
    if !quote.is_empty() {
        caption(
            ui,
            p,
            &format!(
                "「{}」に",
                paper_reader_shared::note::note_preview(&quote, 80)
            ),
        );
    }
    theme::add_text_edit(
        ui,
        TextField::multiline(&mut draft)
            .hint_text("気づいたこと・聞きたいこと")
            .char_limit(MAX_COMMENT_CHARS)
            .desired_rows(2)
            .desired_width(f32::INFINITY),
    );
    let loading = with(|s| s.loading);
    ui.horizontal_wrapped(|ui| {
        let title = crate::doc_text::current(this).map_or(String::new(), |(_, t)| t);
        let label = format!(
            "{} に書き込む",
            paper_reader_shared::passage::loc_label(key, loc)
        );
        if theme::primary_button(ui, &label, !loading && !draft.trim().is_empty()).clicked() {
            let c = CommentPut {
                key: key.to_string(),
                title: title.clone(),
                loc,
                quote: quote.clone(),
                body: draft.clone(),
                parent_id: 0,
            };
            send(&ctx, group, c);
        }
        if theme::subtle_button(ui, "↻")
            .on_hover_text("読み直す")
            .clicked()
        {
            load(&ctx, group, key);
        }
        let comments = with(|s| s.comments.clone());
        if !comments.is_empty() && theme::subtle_button(ui, "議論を Markdown でコピー").clicked()
        {
            ctx.copy_text(to_markdown(&title, key, &comments, crate::app::format_time));
        }
    });
    with(|s| s.draft = draft);
    if let Some(e) = with(|s| s.error.clone()) {
        ui.label(RichText::new(e).color(p.error));
    }
    let comments = with(|s| s.comments.clone());
    if loading && comments.is_empty() {
        ui.spinner();
    }
    for (root, replies) in threads(&comments) {
        ui.add_space(6.0);
        theme::card(ui, |ui| {
            crate::paper_tools::loc_button(this, ui, p, key, root.loc, &root.quote);
            if !root.quote.is_empty() {
                caption(ui, p, &format!("「{}」", root.quote));
            }
            comment(ui, p, group, key, root);
            for r in replies {
                ui.separator();
                comment(ui, p, group, key, r);
            }
            reply_box(ui, group, key, root);
        });
    }
}

fn comment(ui: &mut egui::Ui, p: &Palette, group: i64, key: &str, c: &Comment) {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(&c.author).strong().color(p.strong));
        caption(ui, p, &crate::app::format_time(c.created_at));
        if c.can_delete
            && theme::confirm_delete_button(
                ui,
                ("comment_delete", c.id),
                "削除",
                "このコメントを削除します。返信は残ります。",
                true,
            )
        {
            remove(ui.ctx(), group, key, c.id);
        }
    });
    ui.label(RichText::new(&c.body).color(p.text));
}

fn reply_box(ui: &mut egui::Ui, group: i64, key: &str, root: &Comment) {
    let reply = with(|s| s.reply.clone()).filter(|(id, _)| *id == root.id);
    let Some((_, mut text)) = reply else {
        // 始まりのコメントが消えた話には返信できない
        if root.parent_id == 0 && theme::subtle_button(ui, "返信").clicked() {
            with(|s| s.reply = Some((root.id, String::new())));
        }
        return;
    };
    theme::add_text_edit(
        ui,
        TextField::multiline(&mut text)
            .char_limit(MAX_COMMENT_CHARS)
            .desired_rows(2)
            .desired_width(f32::INFINITY),
    );
    let mut keep = true;
    ui.horizontal(|ui| {
        if theme::primary_button(ui, "返信する", !text.trim().is_empty()).clicked() {
            send(
                ui.ctx(),
                group,
                CommentPut {
                    key: key.to_string(),
                    title: String::new(),
                    loc: root.loc,
                    quote: String::new(),
                    body: text.clone(),
                    parent_id: root.id,
                },
            );
        }
        if theme::subtle_button(ui, "やめる").clicked() {
            keep = false;
        }
    });
    with(|s| s.reply = keep.then_some((root.id, text)));
}

/// グループの画面に出す、話し合っている論文の一覧。
pub fn group_section(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, group: i64) {
    if with(|s| !s.lists.contains_key(&group)) {
        with(|s| s.lists.insert(group, None));
        let ctx = ui.ctx().clone();
        wasm_bindgen_futures::spawn_local(async move {
            let r = crate::api::fetch_discussions(group).await;
            // 読めない（入っていないグループ）なら、空の一覧にする
            with(|s| s.lists.insert(group, Some(r.unwrap_or_default())));
            ctx.request_repaint();
        });
    }
    let list = with(|s| s.lists.get(&group).cloned().flatten());
    let Some(list) = list else {
        ui.spinner();
        return;
    };
    if list.is_empty() {
        caption(
            ui,
            p,
            "まだありません。論文を開いて、右の「この論文」→「抄読会」から書き込めます",
        );
    }
    for d in list {
        ui.horizontal_wrapped(|ui| {
            if theme::subtle_button(ui, "開く").clicked() {
                with(|s| s.group = Some(group));
                crate::paper_tools::show(crate::paper_tools::Tool::Discuss);
                this.borrow_mut().tab = crate::state::Tab::Paper;
                crate::library_view::close(this, ui.ctx());
                crate::state::open_by_id(this, ui.ctx(), &d.key);
            }
            ui.label(RichText::new(&d.title).color(p.text));
            caption(
                ui,
                p,
                &format!("{} 件・{}", d.count, crate::app::format_time(d.last_at)),
            );
        });
    }
}

/// グループの一覧を読み直させる。
pub fn mark_stale() {
    with(|s| s.lists.clear());
}

fn caption(ui: &mut egui::Ui, p: &Palette, text: &str) {
    ui.label(RichText::new(text).size(theme::caption()).color(p.weak));
}
