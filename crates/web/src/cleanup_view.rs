//! 見た論文とマイライブラリの整理（#118）: 直近であまり開いていない論文を一覧にし、チェックを付けてまとめて外す。
//! 条件の決まり（期間・回数・検索・タグ・すべて選ぶ）は shared の `cleanup`。

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use eframe::egui::{self, RichText};
use paper_reader_shared::RecentPaper;
use paper_reader_shared::cleanup::{
    CleanupFilter, DeletePapersRequest, MAX_DELETE_PAPERS, MAX_OPENS, Period, base_id,
    library_rows, low_read, opens_in, targets, toggle_all,
};
use paper_reader_shared::mylib::MyLibraryItem;

use crate::state::SharedRef;
use crate::theme::{self, Palette};

/// 一度に描く件数（「さらに表示」で増やす）
const PAGE: usize = 100;
/// ふだん出すタグの数（選んでいるタグはいつも出す）
const TAGS_FOLDED: usize = 5;
const DEFAULT_MAX_OPENS: i64 = 1;

/// どの一覧を整理しているか。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// 見た論文
    Visited,
    /// マイライブラリ
    Mine,
}

impl Target {
    fn label(self) -> &'static str {
        match self {
            Target::Visited => "見た論文",
            Target::Mine => "マイライブラリ",
        }
    }

    /// 検索欄の名前（一覧ごとに文字を分ける）
    fn search_key(self) -> &'static str {
        match self {
            Target::Visited => "cleanup",
            Target::Mine => "cleanup_mine",
        }
    }
}

struct Cleanup {
    open: Option<Target>,
    /// マイライブラリの整理で、ネット記事（回数を数えていない）も出す
    articles: bool,
    /// 見た論文（回数の元）
    papers: Option<Vec<RecentPaper>>,
    loading: bool,
    busy: bool,
    message: Option<(bool, String)>,
    period: Period,
    max_opens: i64,
    tags: Vec<String>,
    tags_open: bool,
    selected: BTreeSet<String>,
    purge: bool,
    shown: usize,
}

impl Default for Cleanup {
    fn default() -> Self {
        Self {
            open: None,
            articles: false,
            papers: None,
            loading: false,
            busy: false,
            message: None,
            period: Period::default(),
            max_opens: DEFAULT_MAX_OPENS,
            tags: Vec::new(),
            tags_open: false,
            selected: BTreeSet::new(),
            purge: false,
            shown: PAGE,
        }
    }
}

thread_local! {
    static STATE: RefCell<Cleanup> = RefCell::default();
}

fn with<R>(f: impl FnOnce(&mut Cleanup) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

pub fn is_open(target: Target) -> bool {
    with(|s| s.open == Some(target))
}

/// 一覧に戻す（ほかの画面へ移ったときも）。
pub fn close() {
    with(|s| s.open = None);
}

/// 整理の画面を開く（回数が変わっているので、いつも読み直す）。
pub fn open(ctx: &egui::Context, target: Target) {
    with(|s| {
        s.open = Some(target);
        s.message = None;
        s.tags.clear();
        s.tags_open = false;
        s.selected.clear();
        s.shown = PAGE;
    });
    load(ctx);
}

fn load(ctx: &egui::Context) {
    if with(|s| std::mem::replace(&mut s.loading, true)) {
        return;
    }
    let ctx = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::fetch_all_papers().await;
        with(|s| {
            s.loading = false;
            match result {
                Ok(r) => s.papers = Some(r.papers),
                Err(e) => s.message = Some((false, e)),
            }
        });
        ctx.request_repaint();
    });
}

/// 選んだものをマイライブラリから外す（一覧は mylib_view が応答で置き換える）。
fn remove_mine(ctx: &egui::Context, ids: Vec<String>) {
    with(|s| {
        s.busy = true;
        s.message = None;
    });
    let count = ids.len();
    crate::mylib_view::remove_items(ctx, ids, move |result| {
        with(|s| {
            s.busy = false;
            s.message = Some(match result {
                Ok(()) => {
                    s.selected.clear();
                    (true, format!("{count} 件をマイライブラリから外しました"))
                }
                Err(e) => (false, format!("外せませんでした: {e}")),
            });
        });
    });
}

fn delete(this: &SharedRef, ctx: &egui::Context, ids: Vec<String>, purge: bool) {
    with(|s| {
        s.busy = true;
        s.message = None;
    });
    let (this, ctx) = (this.clone(), ctx.clone());
    wasm_bindgen_futures::spawn_local(async move {
        let result = crate::api::delete_papers(&DeletePapersRequest {
            ids: ids.clone(),
            purge,
        })
        .await;
        with(|s| {
            s.busy = false;
            match result {
                Ok(r) => {
                    if let Some(papers) = s.papers.as_mut() {
                        papers.retain(|p| !ids.contains(&p.id));
                    }
                    s.selected.clear();
                    s.message = Some((true, format!("{} 件を見た論文から外しました", r.deleted)));
                }
                Err(e) => s.message = Some((false, format!("外せませんでした: {e}"))),
            }
        });
        this.borrow_mut().papers_stale = true;
        ctx.request_repaint();
    });
}

/// 整理の画面。`mine` はマイライブラリの中身（見た論文の整理では使わない）。
pub fn page(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, mine: &[MyLibraryItem]) {
    let Some(target) = with(|s| s.open) else {
        return;
    };
    let ctx = ui.ctx().clone();
    ui.horizontal_wrapped(|ui| {
        if theme::subtle_button(ui, &format!("← {}に戻る", target.label())).clicked() {
            close();
        }
        ui.label(
            RichText::new("あまり読んでいない論文を整理")
                .size(theme::body())
                .strong()
                .color(p.strong),
        );
    });
    ui.add_space(6.0);
    let Some(papers) = with(|s| s.papers.clone()) else {
        match with(|s| s.message.clone()) {
            Some((_, e)) => {
                crate::app::notice(ui, p, &e);
                if theme::subtle_button(ui, "もう一度読み込む").clicked() {
                    with(|s| s.message = None);
                    load(&ctx);
                }
            }
            None => {
                ui.spinner();
            }
        }
        return;
    };
    let papers = match target {
        Target::Visited => papers,
        Target::Mine => library_rows(mine, &papers, with(|s| s.articles)),
    };
    let has_articles = target == Target::Mine && mine.iter().any(|i| !i.url.is_empty());
    let tags = crate::mylib_view::tag_index(&ctx);
    let filter = conditions(ui, p, target, has_articles, &papers, &tags);
    let visible = low_read(&papers, &filter, |id| tags_of(&tags, id));
    let ids: Vec<&str> = visible.iter().map(|x| x.id.as_str()).collect();
    ui.add_space(6.0);
    select_bar(this, ui, p, target, &ids);
    if let Some((ok, m)) = with(|s| s.message.clone()) {
        ui.label(
            RichText::new(m)
                .size(theme::body())
                .color(if ok { p.ok } else { p.error }),
        );
    }
    ui.add_space(6.0);
    if visible.is_empty() {
        ui.label(RichText::new("この条件に合う論文はありません。").color(p.text));
        return;
    }
    let shown = with(|s| s.shown);
    for paper in visible.iter().take(shown) {
        let added_at = mine
            .iter()
            .find(|i| i.paper_id == paper.id)
            .map(|i| i.added_at);
        row(
            ui,
            p,
            paper,
            &tags_of(&tags, &paper.id),
            filter.period,
            added_at,
        );
        ui.add_space(4.0);
    }
    if visible.len() > shown
        && theme::subtle_button(
            ui,
            &format!("さらに表示（残り {} 件）", visible.len() - shown),
        )
        .clicked()
    {
        with(|s| s.shown += PAGE);
    }
}

fn tags_of(tags: &HashMap<String, Vec<String>>, id: &str) -> Vec<String> {
    tags.get(base_id(id)).cloned().unwrap_or_default()
}

/// 期間・回数・検索・タグ。
fn conditions(
    ui: &mut egui::Ui,
    p: &Palette,
    target: Target,
    has_articles: bool,
    papers: &[RecentPaper],
    tags: &HashMap<String, Vec<String>>,
) -> CleanupFilter {
    let (mut period, mut max_opens, mut chosen) = with(|s| (s.period, s.max_opens, s.tags.clone()));
    let mut query = String::new();
    theme::card(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("直近").color(p.text));
            theme::segmented(
                ui,
                &mut period,
                &[
                    (Period::Week, "7 日"),
                    (Period::Month, "30 日"),
                    (Period::Quarter, "90 日"),
                    (Period::All, "全期間"),
                ],
            );
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("開いた回数が").color(p.text));
            crate::text_field::number(ui, "cleanup_max", &mut max_opens, 0..=MAX_OPENS);
            ui.label(RichText::new("回以下").color(p.text));
        });
        query = crate::list_search::field(ui, p, target.search_key(), "題名・ID・タグで探す");
        // 一覧の論文に付いているタグだけを、多い順に出す
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for paper in papers {
            for t in tags_of(tags, &paper.id) {
                *counts.entry(t).or_default() += 1;
            }
        }
        chosen.retain(|t| counts.contains_key(t));
        let mut counts: Vec<(String, usize)> = counts.into_iter().collect();
        counts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let open = with(|s| s.tags_open);
        let total = counts.len();
        let counts: Vec<(String, usize)> = counts
            .into_iter()
            .enumerate()
            .filter(|(i, (t, _))| open || *i < TAGS_FOLDED || chosen.contains(t))
            .map(|(_, c)| c)
            .collect();
        let hidden = total - counts.len();
        if !counts.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("\u{E478} タグで絞る:")
                        .size(theme::caption())
                        .color(p.weak),
                );
                for (tag, n) in counts {
                    let on = chosen.contains(&tag);
                    if crate::mylib_view::tag_chip(ui, p, &format!("{tag} {n}"), on).clicked() {
                        if on {
                            chosen.retain(|t| *t != tag);
                        } else {
                            chosen.push(tag);
                        }
                    }
                }
                if hidden > 0 && theme::subtle_button(ui, &format!("＋ ほか {hidden} 個")).clicked()
                {
                    with(|s| s.tags_open = true);
                }
                if open && total > TAGS_FOLDED && theme::subtle_button(ui, "▲ たたむ").clicked()
                {
                    with(|s| s.tags_open = false);
                }
            });
        }
        if has_articles {
            let mut articles = with(|s| s.articles);
            ui.checkbox(
                &mut articles,
                "ネット記事も出す（開いた回数は数えていないので、いつも出ます）",
            );
            with(|s| s.articles = articles);
        }
        if period != Period::All {
            ui.label(
                RichText::new(
                    "日ごとの回数は 2026-12-24 ごろから数えています。それより前の回数は、最後に開いた日にまとめて入れてあります",
                )
                .size(theme::caption())
                .color(p.weak),
            );
        }
    });
    with(|s| {
        s.period = period;
        s.max_opens = max_opens;
        s.tags = chosen.clone();
    });
    CleanupFilter {
        period,
        max_opens,
        query,
        tags: chosen,
    }
}

/// 「すべて選ぶ」と、選んだものを外すボタン。
fn select_bar(this: &SharedRef, ui: &mut egui::Ui, p: &Palette, target: Target, ids: &[&str]) {
    let (selected, busy, mut purge) = with(|s| (s.selected.clone(), s.busy, s.purge));
    let chosen = targets(&selected, ids);
    let mut all = !ids.is_empty() && chosen.len() == ids.len();
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(
                !ids.is_empty(),
                egui::Checkbox::new(&mut all, format!("すべて選ぶ（{} 件）", ids.len())),
            )
            .clicked()
        {
            let next = toggle_all(&selected, ids);
            with(|s| s.selected = next);
        }
        ui.label(
            RichText::new(format!("{} 件を選択中", chosen.len()))
                .size(theme::caption())
                .color(p.weak),
        );
        if busy {
            ui.spinner();
        }
    });
    if target == Target::Visited {
        ui.checkbox(
            &mut purge,
            "保存した本文と図も消す（ほかの人の分も消え、次に開くとき取り直します）",
        );
        with(|s| s.purge = purge);
    }
    let (label, note) = match target {
        Target::Visited => (
            "選んだ論文を一覧から外す",
            format!(
                "{} 件を見た論文から外します。付箋も消え、元に戻せません（メモ・タグ・マイライブラリ・PDF のファイルは残ります）。",
                chosen.len()
            ),
        ),
        Target::Mine => (
            "選んだ論文をマイライブラリから外す",
            format!(
                "{} 件をマイライブラリから外します。メモ・タグ・付箋・見た論文の記録は残ります。",
                chosen.len()
            ),
        ),
    };
    let too_many = chosen.len() > MAX_DELETE_PAPERS;
    if theme::confirm_delete_button(
        ui,
        "cleanup_delete",
        label,
        &note,
        !busy && !chosen.is_empty() && !too_many,
    ) && !chosen.is_empty()
    {
        match target {
            Target::Visited => delete(this, ui.ctx(), chosen, purge),
            Target::Mine => remove_mine(ui.ctx(), chosen),
        }
    }
    if too_many {
        ui.label(
            RichText::new(format!("一度に外せるのは {MAX_DELETE_PAPERS} 件までです"))
                .size(theme::caption())
                .color(p.error),
        );
    }
}

/// 1 件の行。`added_at` はマイライブラリに登録した時刻（見た論文の整理では None）。
fn row(
    ui: &mut egui::Ui,
    p: &Palette,
    paper: &RecentPaper,
    tags: &[String],
    period: Period,
    added_at: Option<i64>,
) {
    theme::card(ui, |ui| {
        let mut on = with(|s| s.selected.contains(&paper.id));
        let title = RichText::new(&paper.title)
            .size(theme::body())
            .strong()
            .color(p.strong);
        if ui.checkbox(&mut on, title).changed() {
            with(|s| {
                if on {
                    s.selected.insert(paper.id.clone());
                } else {
                    s.selected.remove(&paper.id);
                }
            });
        }
        let total = format!("全部で {} 回", paper.open_count);
        let count = match period {
            Period::All => total,
            _ => format!("直近 {} 回・{total}", opens_in(paper, period)),
        };
        let is_article = added_at.is_some() && !paper.source_url.is_empty();
        let mut meta = if is_article {
            format!(
                "\u{E288} {}",
                crate::mylib_view::article_host(&paper.source_url)
            )
        } else {
            let label = paper_reader_shared::pdf::paper_label(&paper.id);
            if paper.last_opened_at == 0 {
                format!("{label}・開いた記録なし")
            } else {
                let last = crate::app::format_time(paper.last_opened_at);
                format!("{label}・{count}・最後 {last}")
            }
        };
        if let Some(at) = added_at {
            meta.push_str(&format!("・登録 {}", crate::app::format_time(at)));
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(meta).size(theme::caption()).color(p.weak));
            if paper.bookmarked {
                ui.label(
                    RichText::new("\u{E3E2} 付箋あり")
                        .size(theme::caption())
                        .color(theme::BOOKMARK),
                );
            }
            for t in tags {
                theme::chip(ui, &format!("#{t}"), p.accent, p.accent_soft);
            }
        });
    });
}
