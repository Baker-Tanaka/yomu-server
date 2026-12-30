//! ⚙ 設定の画面。Obsidian のように、左にカテゴリの一覧、右にその中身を出す（PC）。
//! スマホはカテゴリの一覧から選んで中に入り、「← 設定」で一覧に戻る。

use eframe::egui::{self, RichText};

use super::{HealthStatus, PaperReaderApp as App};
use crate::state;
use crate::theme::{self, Palette};

/// 設定の画面の中身の幅の上限（カテゴリの列 + 中身）
pub(super) const SETTINGS_WIDTH: f32 = 760.0;
/// 「アカウント管理」（左にメンバー・グループの一覧を出す）の幅の上限
pub(super) const SETTINGS_WIDE_WIDTH: f32 = 1040.0;
/// PC のカテゴリの列の幅
const NAV_WIDTH: f32 = 168.0;

/// 設定のカテゴリ。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub(super) enum SettingsPage {
    #[default]
    Account,
    Features,
    Display,
    Knowledge,
    Issue,
    Members,
    Experimental,
    About,
}

impl SettingsPage {
    fn title(self) -> &'static str {
        match self {
            Self::Account => "\u{E4C2} アカウント",
            Self::Features => "\u{E5D4} 機能",
            Self::Display => "\u{E6C8} 表示と操作",
            Self::Knowledge => "\u{E758} 知識（RAG）",
            Self::Issue => "\u{E5F4} 不具合・要望",
            Self::Members => "\u{E4D6} アカウント管理",
            Self::Experimental => "\u{E79E} 実験",
            Self::About => "\u{E2CE} このアプリについて",
        }
    }

    /// 一覧の見出し（自分・データ・管理・その他）
    fn group(self) -> &'static str {
        match self {
            Self::Account | Self::Display | Self::Features => "自分",
            Self::Knowledge | Self::Issue => "データ",
            Self::Members => "管理",
            Self::Experimental | Self::About => "その他",
        }
    }

    fn hint(self) -> &'static str {
        match self {
            Self::Account => "ログイン中の利用者・パスワード",
            Self::Features => "英語・数式・学術のオン・オフと優先順、自動で解説",
            Self::Display => "スラッシュリーディング・読み・単語のメモ・起動時の画面",
            Self::Knowledge => "解説から整理した用語と要点",
            Self::Issue => "GitHub・GitLab のアカウントと Issue の送り先",
            Self::Members => "メンバー・グループ（アドミンは、記録とバックアップも）",
            Self::Experimental => "端末の GPU で LLM を動かす",
            Self::About => "版・コマンドパレット",
        }
    }
}

impl App {
    /// このサーバーで出すカテゴリ（不具合・要望はサーバーで有効なときだけ）。
    fn settings_pages(&self) -> Vec<SettingsPage> {
        let feedback = matches!(&self.shared.borrow().health, HealthStatus::Ok(h) if h.feedback);
        // 知識は新しく登録しない（Sheaf の「質問」に代わった）。前に登録したものがある人にだけ、消す場所を残す
        let known = {
            let s = self.shared.borrow();
            s.knowledge
                .list
                .as_ref()
                .is_some_and(|l| !l.items.is_empty())
        };
        [
            SettingsPage::Account,
            SettingsPage::Display,
            SettingsPage::Features,
            SettingsPage::Knowledge,
            SettingsPage::Issue,
            SettingsPage::Members,
            SettingsPage::Experimental,
            SettingsPage::About,
        ]
        .into_iter()
        .filter(|p| *p != SettingsPage::Issue || feedback)
        .filter(|p| *p != SettingsPage::Knowledge || known)
        .collect()
    }

    pub(super) fn settings_body(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let unread = {
            let k = &self.shared.borrow().knowledge;
            k.list.is_none() && !k.loading && k.error.is_none()
        };
        if unread {
            crate::state::refresh_knowledge(&self.shared, ui.ctx());
        }
        let pages = self.settings_pages();
        if self.is_mobile() {
            self.settings_mobile(ui, p, &pages);
            return;
        }
        let current = self
            .settings_page
            .filter(|c| pages.contains(c))
            .unwrap_or_default();
        ui.horizontal_top(|ui| {
            // 左寄せの縦一列（メニューと同じく、幅いっぱいのボタンで文字は左に寄る）
            ui.allocate_ui_with_layout(
                egui::vec2(NAV_WIDTH, 0.0),
                egui::Layout::top_down_justified(egui::Align::Min),
                |ui| {
                    ui.set_width(NAV_WIDTH);
                    ui.spacing_mut().button_padding = egui::vec2(10.0, 6.0);
                    let mut group = "";
                    for page in &pages {
                        if page.group() != group {
                            group = page.group();
                            theme::nav_heading(ui, group);
                        }
                        let selected = *page == current;
                        let text = RichText::new(page.title())
                            .size(crate::theme::body())
                            .color(if selected { p.strong } else { p.text });
                        if ui
                            .add(egui::Button::selectable(selected, text))
                            .on_hover_text(page.hint())
                            .clicked()
                        {
                            self.settings_page = Some(*page);
                        }
                    }
                },
            );
            ui.separator();
            ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                self.settings_page_body(ui, p, current);
            });
        });
    }

    /// スマホ: カテゴリの一覧か、選んだカテゴリの中身。
    fn settings_mobile(&mut self, ui: &mut egui::Ui, p: &Palette, pages: &[SettingsPage]) {
        if let Some(page) = self.settings_page.filter(|c| pages.contains(c)) {
            if theme::subtle_button(ui, "← 設定").clicked() {
                self.settings_page = None;
                return;
            }
            ui.add_space(4.0);
            self.settings_page_body(ui, p, page);
            return;
        }
        let mut group = "";
        for page in pages {
            if page.group() != group {
                group = page.group();
                theme::nav_heading(ui, group);
            }
            let resp = theme::card_button(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        // 右の「›」の幅を空けて折り返す（文字が › にくっつかないように）
                        ui.set_max_width((ui.available_width() - 28.0).max(120.0));
                        ui.label(
                            RichText::new(page.title())
                                .size(crate::theme::body())
                                .color(p.strong),
                        );
                        ui.label(
                            RichText::new(page.hint())
                                .size(crate::theme::caption())
                                .color(p.weak),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new("›")
                                .size(crate::theme::heading())
                                .color(p.weak),
                        );
                    });
                });
            });
            if theme::named(resp, page.title()).clicked() {
                self.settings_page = Some(*page);
            }
            ui.add_space(6.0);
        }
    }

    /// カテゴリの中身（見出しつき）。
    fn settings_page_body(&mut self, ui: &mut egui::Ui, p: &Palette, page: SettingsPage) {
        ui.label(
            RichText::new(page.title())
                .size(crate::theme::title())
                .strong()
                .color(p.strong),
        );
        ui.add_space(6.0);
        match page {
            SettingsPage::Account => crate::account_view::settings_section(&self.account, ui, p),
            SettingsPage::Features => {
                self.features_settings(ui, p);
                ui.separator();
                self.auto_explain_setting(ui);
            }
            SettingsPage::Display => self.display_settings(ui),
            SettingsPage::Knowledge => self.knowledge_settings(ui, p),
            SettingsPage::Issue => self.issue_settings(ui, p),
            SettingsPage::Members => crate::members_view::page(&self.account, ui, p),
            SettingsPage::Experimental => self.experimental_settings(ui),
            SettingsPage::About => self.about_settings(ui),
        }
    }

    fn auto_explain_setting(&mut self, ui: &mut egui::Ui) {
        let mut s = self.shared.borrow_mut();
        let mut auto = s.auto_explain;
        let a = theme::switch_row(
            ui,
            &mut auto.sentences,
            "英文・数式を選んだら、すぐに解説する",
            None,
        )
        .changed();
        let b = theme::switch_row(
            ui,
            &mut auto.words,
            "単語を選んだら、AI の解説も始める",
            Some("辞書の訳はいつでもすぐ出ます。オンにすると AI の解説も毎回始めます"),
        )
        .changed();
        if a || b {
            s.set_auto_explain(auto);
        }
    }

    /// 表示と操作（英語の機能がオフなら、英語の表示の設定は出さない）。
    fn display_settings(&mut self, ui: &mut egui::Ui) {
        self.layout_settings(ui);
        let mut s = self.shared.borrow_mut();
        // 英語の機能がオフなら、英語の表示の設定（スラッシュリーディング・読み・単語のメモ）は出さない
        let english = s.features.english;
        let mut slash = s.show_slash;
        if english
            && theme::switch_row(
                ui,
                &mut slash,
                "スラッシュリーディングを表示する",
                Some("英文の解説に、意味のまとまりごとの区切り（/）と語順どおりの直訳を付けます"),
            )
            .changed()
        {
            s.set_show_slash(slash);
        }
        let mut kana = s.show_kana;
        if english
            && theme::switch_row(ui, &mut kana, "単語の読みをカタカナで表示する", Some("ローカル LLM が発音をカタカナで推定します（一度推定した語は単語帳に保存され、次からはすぐ出ます）")).changed()
        {
            s.set_show_kana(kana);
        }
        let mut recent = s.show_recent;
        if english
            && theme::switch_row(
                ui,
                &mut recent,
                "直近の単語のメモを表示する",
                Some("本文の上の 1 行に、最近引いた 10 語と訳を出します（このブラウザにだけ保存）"),
            )
            .changed()
        {
            s.set_show_recent(recent);
        }
        if english && !s.recent.is_empty() && ui.button("直近の単語のメモを消す").clicked()
        {
            s.recent.clear();
        }
        drop(s);
        if crate::touch_select::is_touch_device() {
            let mut app_select = crate::touch_select::setting();
            if theme::switch_row(ui, &mut app_select, "長押しはアプリのメニューだけ出す", Some("本文の長押しで単語を選び、ドラッグかつまみで範囲を広げます。端末標準の「コピー・調べる」のメニューは出ません。オフにすると端末標準の選択に戻ります")).changed()
            {
                crate::touch_select::set_setting(app_select);
            }
        }
        let mut start_library = crate::library_view::start_with_library();
        if theme::switch_row(ui, &mut start_library, "起動時に論文ライブラリを開く", Some("アプリを開いたときに、リーダーではなく論文ライブラリ（\u{E758}）の画面から始めます（このブラウザにだけ保存）。共有リンクで開いたときは論文を開きます")).changed()
        {
            crate::library_view::set_start_with_library(start_library);
        }
    }

    /// アイコンバーの位置（PC）と、論文の文字の大きさ（#70・#71）。
    fn layout_settings(&mut self, ui: &mut egui::Ui) {
        let p = crate::theme::palette(ui.ctx());
        if !self.is_mobile() {
            let mut side = crate::app_chrome::ribbon_side();
            ui.horizontal_wrapped(|ui| {
                ui.label("アイコンバーの位置");
                theme::segmented(
                    ui,
                    &mut side,
                    &[
                        (paper_reader_shared::chrome::RibbonSide::Left, "左"),
                        (paper_reader_shared::chrome::RibbonSide::Right, "右"),
                    ],
                );
            });
            if side != crate::app_chrome::ribbon_side() {
                crate::app_chrome::set_ribbon_side(side);
            }
        }
        if let Some(dir) = font_stepper(ui, "論文の文字の大きさ", crate::app_chrome::font_scale())
        {
            crate::app_chrome::step_font(dir);
        }
        ui.label(
            RichText::new(
                "arXiv などの HTML の論文に効きます（PDF は PDF の上の道具の行で拡大します）。この端末に保存します",
            )
            .small()
            .color(p.weak),
        );
        ui.add_space(4.0);
        if let Some(dir) = font_stepper(
            ui,
            "解説の文字の大きさ",
            crate::app_chrome::pane_font_scale(),
        ) {
            crate::app_chrome::step_pane_font(ui.ctx(), dir);
        }
        ui.label(
            RichText::new("解説・論文ライブラリ・設定の文字に効きます。この端末に保存します")
                .small()
                .color(p.weak),
        );
        ui.add_space(4.0);
        let mut on = crate::a11y::enabled();
        if theme::switch_row(
            ui,
            &mut on,
            "読み上げソフトに対応する",
            Some("VoiceOver などで解説・論文ライブラリ・設定を読めるようにします。使わないときはオフのほうが軽く動きます"),
        )
        .changed()
        {
            crate::a11y::set_enabled(on);
        }
        ui.separator();
    }

    /// 不具合・要望: Issue のアカウント・送り先と、書く画面への入口。
    fn issue_settings(&mut self, ui: &mut egui::Ui, p: &Palette) {
        if theme::primary_button(ui, "\u{E16C} 不具合・要望を書く…", true)
            .on_hover_text("自分のアカウントで、設定した送り先に Issue を作ります（送る前に内容を確認できます）")
            .clicked()
        {
            self.close_settings(false);
            state::request_feedback(&self.shared, ui.ctx());
            return;
        }
        ui.add_space(8.0);
        let admin = self.account.borrow().is_admin();
        crate::issue_view::settings_page(&self.account, ui, p, admin);
    }

    /// 実験: 端末の LLM（WebGPU）。
    fn experimental_settings(&mut self, ui: &mut egui::Ui) {
        let local_on = self.shared.borrow().local.enabled;
        let mut on = local_on;
        if theme::switch_row(ui, &mut on, "\u{E79E} 実験: 端末で LLM を動かす", Some("この端末の GPU（WebGPU）で小さな LLM を動かし、Mac の LLM と比べます。オンにするとモデル（数百 MB〜1.4 GB）を Mac からダウンロードします")).changed()
        {
            crate::local_llm::set_enabled(&self.shared, ui.ctx(), on);
        }
        if on {
            use crate::local_llm::LocalPhase;
            let status = match &self.shared.borrow().local.phase {
                LocalPhase::Off => String::new(),
                LocalPhase::Unsupported => "この端末は WebGPU に未対応です".into(),
                LocalPhase::Preparing => "準備しています…".into(),
                LocalPhase::Loading { progress, .. } => {
                    format!("モデルを読み込み中… {:.0}%", progress * 100.0)
                }
                LocalPhase::Ready { .. } => {
                    "準備完了（解説タブで単語・英文を選んで「端末で訳す」）".into()
                }
                LocalPhase::Error(e) => format!("エラー: {e}"),
            };
            if !status.is_empty() {
                ui.label(RichText::new(status).small().weak());
            }
        }
    }

    /// このアプリについて: コマンドパレットと版。
    fn about_settings(&mut self, ui: &mut egui::Ui) {
        if !self.is_mobile()
            && self.open_palette.is_some()
            && ui
                .button("\u{E2D8} コマンドパレット（⌘K / Ctrl+K）")
                .on_hover_text("操作・節・論文を文字で絞り込んで実行します")
                .clicked()
        {
            self.close_settings(true);
            if let Some(open) = &self.open_palette {
                open();
            }
        }
        self.version_info(ui);
    }

    /// 機能（英語・数式・学術）のオン・オフと優先順。アカウントごとに保存する。
    fn features_settings(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let (mut features, error) = {
            let s = self.shared.borrow();
            (s.features.clone(), s.features_error.clone())
        };
        ui.label(
            RichText::new("機能のオン・オフと優先順")
                .strong()
                .color(p.strong),
        );
        ui.label(
            RichText::new(
                "オフにした機能は、選択しても動きません（英語をオフにすると辞書も引かず、\
                 文法項目・単語帳のタブと英語の表示の設定も隠します）。\
                 1 つの選択に複数の機能が使えるとき（英文なら英語と学術、数式なら数式と学術）は、\
                 上にあるものを最初の解説にします。アカウントに保存するので、どの端末でも同じです",
            )
            .small()
            .color(p.weak),
        );
        let mut guided = features.guided;
        if theme::switch_row(
            ui,
            &mut guided,
            "\u{E63A} くわしい案内（補助輪モード）",
            Some("各画面に操作の案内を出し、単語も英文もすぐ解説します"),
        )
        .changed()
        {
            features.guided = guided;
            state::set_features(&self.shared, ui.ctx(), features.clone());
            return;
        }
        ui.add_space(10.0);
        let hints = [
            "単語の辞書・AI 訳と、語・英文の和訳・文構造・文法の解説",
            "数式の記号の意味と式の読み解き",
            "概念・背景・論文の中での位置づけの解説",
        ];
        let order = features.priority.clone();
        let mut changed = false;
        let mut moved: Option<(usize, usize)> = None;
        ui.label(
            RichText::new("左のつまみ（\u{EAE2}）をドラッグして、優先順を並べ替えます")
                .size(crate::theme::caption())
                .color(p.weak),
        );
        for (i, f) in order.iter().copied().enumerate() {
            let hint = match f {
                paper_reader_shared::Feature::English => hints[0],
                paper_reader_shared::Feature::Formula => hints[1],
                paper_reader_shared::Feature::Academic => hints[2],
            };
            let row = ui.horizontal(|ui| {
                let handle = ui
                    .dnd_drag_source(ui.make_persistent_id(("feature_order", i)), i, |ui| {
                        ui.label(
                            RichText::new(format!("\u{EAE2} {}.", i + 1))
                                .size(crate::theme::title())
                                .color(p.weak),
                        );
                    })
                    .response
                    .on_hover_cursor(egui::CursorIcon::Grab)
                    .on_hover_text("ドラッグして並べ替え");
                let mut on = features.enabled(f);
                if theme::switch_row(ui, &mut on, f.label(), Some(hint)).changed() {
                    features.set_enabled(f, on);
                    changed = true;
                }
                handle
            });
            // 行の上で指（マウス）を離したら、その位置へ動かす
            let over = row.response.union(row.inner);
            if let Some(from) = over.dnd_release_payload::<usize>() {
                moved = Some((*from, i));
            }
            if over
                .dnd_hover_payload::<usize>()
                .is_some_and(|from| *from != i)
            {
                ui.painter().hline(
                    over.rect.x_range(),
                    over.rect.top(),
                    egui::Stroke::new(2.0, p.accent),
                );
            }
        }
        if let Some((from, to)) = moved {
            features = features.with_priority_moved(from, to);
            changed = true;
        }
        ui.add_space(6.0);
        let mut search_llm = features.search_llm;
        if theme::switch_row(ui, &mut search_llm, "\u{E30C} 論文検索で LLM を使う", Some("論文ライブラリの AI 検索（検索キーワード作り）・自動サーチ・自動調査で LLM を使います")).changed()
        {
            features.search_llm = search_llm;
            changed = true;
        }
        ui.label(
            RichText::new(if search_llm {
                "論文ライブラリの検索で、LLM が検索キーワードを作り、自動調査で概要を読みます"
            } else {
                "LLM を使わずに検索します（入力した語でそのまま探し、自動サーチは題名で探します。自動調査は使えません）"
            })
            .small()
            .color(p.text),
        );
        if let Some(e) = error {
            ui.label(RichText::new(e).small().color(p.error));
        }
        if changed {
            state::set_features(&self.shared, ui.ctx(), features);
        }
    }
}

/// 文字の大きさを 1 段ずつ変える行（A− ・今の % ・A＋）。押したら変える向き（0 は既定に戻す）を返す。
fn font_stepper(ui: &mut egui::Ui, label: &str, scale: f32) -> Option<i32> {
    let mut dir = None;
    ui.horizontal_wrapped(|ui| {
        ui.label(label);
        let percent = format!("{}%", (scale * 100.0).round());
        for (text, name, step) in [
            ("A−", format!("{label}: 小さく"), -1),
            (
                percent.as_str(),
                format!("{label}: {percent}。押すと既定に戻す"),
                0,
            ),
            ("A＋", format!("{label}: 大きく"), 1),
        ] {
            if theme::named(theme::secondary_button(ui, text), &name)
                .on_hover_text(name)
                .clicked()
            {
                dir = Some(step);
            }
        }
    });
    dir
}
