//! egui の解説 UI。

use std::borrow::Cow;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use eframe::egui::{self, Margin, RichText};
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};
use paper_reader_shared::issue::IssueCreated;
use paper_reader_shared::{
    APP_VERSION, ChatRole, DictEntry, DictResponse, ExplainStyle, ExplainTag, FeedbackLabel,
    FeedbackMeta, GIT_HASH, GrammarTagInfo, GrammarTagsResponse, HistoryEntry,
    MAX_CHAT_QUESTION_CHARS, MAX_FEEDBACK_BODY_CHARS, MAX_FEEDBACK_TITLE_CHARS, Mode,
    ReadLaterItem, SLASH_READING_HEADING, TagGuide, WordSource, build_version_label,
    normalize_math_delimiters, paper_url_from_input, parse_slash_reading, plain_arrows, pos_groups,
    pos_summary, readable_math, tex_to_text, version_label, without_section,
};

use crate::dom;
use crate::math_view;

mod chrome;
mod settings;
use crate::search_input::Field;
use crate::slash_view;
use crate::state::{
    self, DictAiPhase, DictStatus, ExplainPhase, FeedbackStage, GrammarOrder, GrammarStatus,
    HealthStatus, HistoryScope, HistoryStatus, PaperStatus, PapersStatus, SearchView, Shared,
    SharedRef, Tab,
};
use crate::theme::{self, Palette};

/// タブの余白を詰める幅（これより狭いと、いつもの余白では 5 つのタブが入らない）
const NARROW_TABS_WIDTH: f32 = 340.0;
/// ヘッダーの副題（for arXiv）を出すのに要る、題名の右の残り幅
/// ⚙ のボタンの幅
const GEAR_WIDTH: f32 = 36.0;
const SUBTITLE_MIN_WIDTH: f32 = 56.0;
const LIBRARY_HINT: &str =
    "論文ライブラリ（AI 検索・論文グラフ・自動サーチ・見た論文）を全画面で開きます";
/// スマホ用の下端のタブの高さと、文字を小さくするタブの幅
const BOTTOM_TAB_HEIGHT: f32 = 38.0;
const NARROW_BOTTOM_TAB_WIDTH: f32 = 66.0;
/// スマホで選択中の英文を出す行数
const SELECTION_PREVIEW_ROWS: usize = 3;
/// 検索欄の案内文
const SEARCH_HINT: &str = "論文の URL・arXiv ID（キーワードは論文ライブラリで探します）";
/// チャットの質問欄の案内文
const CHAT_HINT: &str = "続けて質問する（Enter で送信）";
/// チャットを始めるときの質問の例
const CHAT_SUGGESTIONS: [&str; 3] = [
    "もっとやさしく説明して",
    "文法を詳しく説明して",
    "似た構文の例文を出して",
];
/// 数式の解説のあとの質問の例
const FORMULA_CHAT_SUGGESTIONS: [&str; 3] = [
    "もっとやさしく説明して",
    "具体的な数値の例で説明して",
    "この式がなぜ必要なのか教えて",
];
/// 論文を開く前の画面に出す「後で読む」の件数
const READ_LATER_PREVIEW: usize = 3;

pub struct PaperReaderApp {
    /// ログインして最初の画面（論文ライブラリ）を出したか
    started: bool,
    shared: SharedRef,
    input: String,
    markdown_cache: CommonMarkCache,
    theme: dom::ThemeChoice,
    /// フィードバックの画面の大きさ
    feedback_size: ModalSize,
    /// 設定画面で、知識（RAG）の一覧を開いているか
    knowledge_open: bool,
    /// 設定の画面を開いているか
    settings_open: bool,
    /// 設定の画面の大きさ
    settings_size: ModalSize,
    /// 設定で開いているカテゴリ（スマホで None ならカテゴリの一覧）
    settings_page: Option<settings::SettingsPage>,
    /// PC のヘッダーの 📌・🔗 で開いたメニュー
    header_menu: Option<chrome::HeaderMenu>,
    /// 設定を開く前のシートの高さ（スマホ。閉じたら戻す）
    settings_return: Option<dom::Sheet>,
    /// スマホ用レイアウトか（画面幅で決まる。変わったら文字の大きさなどを切り替える）
    mobile: Option<bool>,
    /// 次の描画で入力欄にフォーカスを移す（「別の論文を開く」を押したとき）
    focus_input: bool,
    /// この描画で重ねた HTML の入力欄。重ねなかった欄は隠す
    placed_inputs: Vec<Field>,
    /// コマンドパレットを開く（⚙ の設定から）
    open_palette: Option<crate::command_palette::Opener>,
    /// ログインしている利用者
    account: crate::account_view::AccountRef,
}

/// モーダルの大きさの測り直しに使う状態。
struct ModalSize {
    /// 中身が変わったか調べるための値（変わったら大きさを測り直す）
    layout: u64,
    /// 大きさを測り直す残りの描画回数
    resize_frames: u8,
    /// 前の描画で測った中身の高さ
    content_h: f32,
    /// 中身の幅の上限（設定はカテゴリの列を並べるので広い）
    max_width: f32,
}

impl Default for ModalSize {
    fn default() -> Self {
        Self {
            layout: 0,
            resize_frames: 0,
            content_h: 300.0,
            max_width: 520.0,
        }
    }
}

/// 設定を開くボタン。目立ちすぎないよう、枠のない弱い色にする。
fn gear_button(ui: &mut egui::Ui, p: &Palette) -> bool {
    ui.add(
        egui::Button::new(
            RichText::new("⚙")
                .size(crate::theme::heading())
                .color(p.weak),
        )
        .frame(false)
        .min_size(egui::vec2(GEAR_WIDTH, 28.0)),
    )
    .on_hover_text("設定（不具合・要望もここから書けます）")
    .clicked()
}

impl PaperReaderApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        install_fonts(&cc.egui_ctx);
        theme::install(&cc.egui_ctx);
        // ?a11y=1 のときだけ（テスト・AI エージェントがボタンを名前で押すため。ふだんは木を作らない）
        if crate::dom::a11y_requested()
            && let Err(e) = egui_a11y_bridge::web::expose(&cc.egui_ctx, "__egui_a11y")
        {
            log::error!("AccessKit の窓口を作れません: {e:?}");
        }

        let shared: SharedRef = Rc::new(RefCell::new(Shared::new()));
        // 共有リンク（/?paper=...）で開いたら、ログインしてから開く
        {
            let mut s = shared.borrow_mut();
            s.pending_share = dom::share_link();
            s.pending_pdf_share = dom::pdf_share_link();
        }

        let ctx = cc.egui_ctx.clone();
        let shared_for_dom = shared.clone();
        if let Err(e) = dom::watch_selection(move |info| {
            let text = info.text.clone();
            state::on_select(&shared_for_dom, &ctx, info);
            // シートの高さが変わったあとの本文の範囲に合わせて出す
            crate::selection_menu::show(&text);
        }) {
            log::error!("選択の監視を開始できません: {e}");
        }
        // 左ペインの PDF（pdf_app.rs。別の egui）で選んだら、本文の選択と同じように解説ペインへ渡す
        {
            let ctx = cc.egui_ctx.clone();
            let shared_for_pdf = shared.clone();
            let ctx2 = ctx.clone();
            let shared_for_keys = shared.clone();
            crate::pdf_app::set_hooks(crate::pdf_app::Hooks {
                main_ctx: ctx.clone(),
                on_select: Box::new(move |info| {
                    state::on_select(&shared_for_pdf, &ctx, info);
                    ctx.request_repaint();
                }),
                on_shortcut: Box::new(move |key| {
                    state::on_shortcut(&shared_for_keys, &ctx2, key);
                    ctx2.request_repaint();
                }),
            });
        }
        // PC の共通ヘッダーとアイコンバー（DOM）
        if let Err(e) = crate::app_chrome::init(&cc.egui_ctx) {
            log::error!("ヘッダーとアイコンバーを用意できません: {e}");
        }
        // 論文の図をクリックしたら拡大して見せる
        if let Err(e) = crate::image_viewer::init() {
            log::error!("図の拡大を用意できません: {e}");
        }
        let ctx = cc.egui_ctx.clone();
        let shared_for_menu = shared.clone();
        if let Err(e) = crate::selection_menu::init(move |action| {
            use crate::selection_menu::MenuAction;
            match action {
                MenuAction::Explain => {
                    state::on_shortcut(&shared_for_menu, &ctx, dom::Shortcut::Explain);
                }
                MenuAction::Bookmark => state::place_bookmark(&shared_for_menu, &ctx),
                MenuAction::Quote => state::copy_quote(
                    &shared_for_menu,
                    &ctx,
                    &crate::selection_menu::current_text(),
                    paper_reader_shared::share::CiteFormat::Plain,
                ),
            }
            ctx.request_repaint();
        }) {
            log::error!("選択のメニューを使えません: {e}");
        }
        let ctx = cc.egui_ctx.clone();
        let shared_for_keys = shared.clone();
        if let Err(e) = dom::watch_shortcuts(move |key| {
            state::on_shortcut(&shared_for_keys, &ctx, key);
        }) {
            log::error!("ショートカットを有効にできません: {e}");
        }
        let ctx = cc.egui_ctx.clone();
        let ctx_for_paste = cc.egui_ctx.clone();
        let shared_for_paste = shared.clone();
        if let Err(e) = dom::watch_paste(
            move || ctx_for_paste.egui_wants_keyboard_input(),
            move |text| state::on_paste(&shared_for_paste, &ctx, &text),
        ) {
            log::error!("貼り付けを受け取れません: {e}");
        }
        let ctx = cc.egui_ctx.clone();
        let shared_for_cites = shared.clone();
        if let Err(e) = crate::cite_peek::watch(move |action| {
            state::on_cite_action(&shared_for_cites, &ctx, action);
        }) {
            log::error!("引用の覗き見を有効にできません: {e}");
        }
        let ctx = cc.egui_ctx.clone();
        let shared_for_recent = shared.clone();
        if let Err(e) = crate::recent_bar::watch(move |word| {
            state::look_up_word(&shared_for_recent, &ctx, &word);
            ctx.request_repaint();
        }) {
            log::error!("直近の単語のメモを使えません: {e}");
        }
        if let Err(e) = crate::touch_select::init() {
            log::error!("本文の長押しの選択を使えません: {e}");
        }
        if let Err(e) = crate::toc::init() {
            log::error!("目次を使えません: {e}");
        }
        if let Err(e) = dom::init_splitter(&cc.egui_ctx) {
            log::error!("ペイン境界のドラッグを有効にできません: {e}");
        }
        state::refresh_health(&shared, &cc.egui_ctx);
        // 実験モード（端末の LLM）を前回オンにしていれば読み込む（既定はオフで、何も読まない）
        crate::local_llm::resume(&shared, &cc.egui_ctx);

        for (field, hint, max_len) in [
            (Field::Search, SEARCH_HINT, None),
            (Field::Chat, CHAT_HINT, Some(MAX_CHAT_QUESTION_CHARS)),
            (
                Field::Library,
                // スマホは幅が狭く例が途中で切れるので、短い案内にする
                if dom::is_mobile() {
                    crate::library_view::PROMPT_HINT_SHORT
                } else {
                    crate::library_view::PROMPT_HINT
                },
                Some(paper_reader_shared::library::MAX_LIBRARY_PROMPT_CHARS),
            ),
        ] {
            if let Err(e) = crate::search_input::init(&cc.egui_ctx, field, hint, max_len) {
                log::error!("入力欄を作れません: {e}");
            }
        }

        let ctx = cc.egui_ctx.clone();
        let shared_for_palette = shared.clone();
        let shared_for_items = shared.clone();
        let shared_for_guard = shared.clone();
        let palette_shared = shared.clone();
        let palette_ctx = cc.egui_ctx.clone();
        let open_palette = match crate::command_palette::init(
            // 不具合・要望の画面の上には出さない
            move || !shared_for_guard.borrow().feedback.open,
            move |query| {
                // 開いたときに、まだ読んでいない一覧があれば読み込む（次に打った文字から反映する）
                if palette_shared.borrow().papers_stale {
                    state::refresh_papers(&palette_shared, &palette_ctx);
                }
                crate::commands::items(&shared_for_items, query)
            },
            move |command| crate::commands::run(&shared_for_palette, &ctx, command),
        ) {
            Ok(open) => Some(open),
            Err(e) => {
                log::error!("コマンドパレットを使えません: {e}");
                None
            }
        };

        let theme = dom::load_theme();
        set_theme(&cc.egui_ctx, theme);

        let account = crate::account_view::Account::new();
        crate::account_view::check(&account, &cc.egui_ctx);

        Self {
            account,
            shared,
            input: String::new(),
            markdown_cache: CommonMarkCache::default(),
            theme,
            feedback_size: ModalSize::default(),
            knowledge_open: false,
            settings_open: false,
            settings_size: ModalSize {
                max_width: settings::SETTINGS_WIDTH,
                ..ModalSize::default()
            },
            settings_page: None,
            header_menu: None,
            settings_return: None,
            mobile: None,
            focus_input: false,
            placed_inputs: Vec::new(),
            open_palette,
            started: false,
        }
    }

    // ───────────── ヘッダー ─────────────

    fn is_mobile(&self) -> bool {
        self.mobile.unwrap_or(false)
    }

    /// 不具合・要望を書けるか（機能が有効で、ログインしている）。
    fn feedback_enabled(&self) -> bool {
        self.account.borrow().logged_in()
            && matches!(&self.shared.borrow().health, HealthStatus::Ok(h) if h.feedback)
    }

    fn header(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui.ctx());
        let mobile = self.is_mobile();
        // 道すじの「←」「🌿」まで並ぶと幅 393 の画面（iPhone 15）に収まらないので、スマホはロゴも省く（#75）
        let crowded = mobile && self.shared.borrow().trail.nodes().len() >= 2;
        // 右の操作を先に置き、題名は残りの幅に収める（狭い画面で重ならないように）
        let title = |ui: &mut egui::Ui| {
            if crowded {
                return;
            }
            logo(ui, &p);
            // スマホは右の操作で幅が足りず題名が途中で切れるので、ロゴだけにする
            if mobile {
                return;
            }
            ui.label(
                RichText::new("論文リーダー")
                    .size(crate::theme::title())
                    .strong()
                    .color(p.strong),
            );
            // 中途半端に省略するくらいなら出さない
            if !mobile && ui.available_width() >= SUBTITLE_MIN_WIDTH {
                ui.label(
                    RichText::new("for arXiv")
                        .size(crate::theme::caption())
                        .color(p.weak),
                );
            }
        };
        egui::Sides::new()
            .shrink_left()
            .truncate()
            .spacing(4.0)
            .show(ui, title, |ui| {
                // PC では、ライブラリ・テーマ・⚙ などアプリ全体の操作は左端のリボンに置き、
                // 見出しには読んでいる論文に関わるもの（付箋）と LLM の状態だけを残す
                if !mobile {
                    self.bookmark_menu(ui, &p);
                    self.share_menu(ui, &p);
                    self.llm_status(ui, &p);
                    return;
                }
                ui.spacing_mut().item_spacing.x = 4.0;
                let (icon, tip) = self.theme_toggle_label();
                if theme::subtle_button(ui, icon).on_hover_text(tip).clicked() {
                    self.cycle_theme(ui.ctx());
                }
                // スマホの ⚙ は、見出しを隠すときにも押せるように下のタブの右端に置く
                // 💬 も浮かぶボタンにせず見出しに置く（解説のシートを上げると中身に重なるため）
                if self.feedback_enabled() {
                    feedback_button(ui, &self.shared);
                }
                self.trail_buttons(ui, &p);
                self.bookmark_menu(ui, &p);
                self.share_menu(ui, &p);
                if theme::subtle_button(ui, "📚")
                    .on_hover_text(LIBRARY_HINT)
                    .clicked()
                {
                    crate::library_view::open(&self.shared, ui.ctx());
                }
                // 同じ理由で、LLM は色の丸だけにする
                self.llm_status_sized(ui, &p, crowded);
            });
    }

    /// スマホの見出しの、読み進めた道すじ（#72）の「←」（元の論文へ）と「🌿」（道すじ）。
    fn trail_buttons(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let (back, count) = {
            let s = self.shared.borrow();
            (
                s.trail.parent().map(|n| n.title.clone()),
                s.trail.nodes().len(),
            )
        };
        if count >= 2 {
            ui.menu_button(RichText::new("🌿").size(crate::theme::body()), |ui| {
                ui.set_min_width(280.0);
                ui.label(RichText::new("🌿 読み進めた道すじ").strong());
                crate::trail_view::legend(ui, p);
                ui.separator();
                let clicked = {
                    let s = self.shared.borrow();
                    crate::trail_view::tree(ui, p, &s.trail, |_, _| {})
                };
                if let Some(i) = clicked {
                    state::trail_jump(&self.shared, ui.ctx(), i);
                    ui.close();
                }
            })
            .response
            .on_hover_text("読み進めた道すじ");
        }
        if let Some(title) = back
            && theme::subtle_button(ui, "←")
                .on_hover_text(format!("元の論文に戻る: {title}"))
                .clicked()
        {
            state::trail_back(&self.shared, ui.ctx());
        }
    }

    /// テーマの切り替えボタンの記号と説明（押すと 自動 → ライト → ダーク → 自動）。
    fn theme_toggle_label(&self) -> (&'static str, &'static str) {
        match self.theme {
            dom::ThemeChoice::System => ("◐", "テーマ: 自動（OS の設定）。クリックでライトに"),
            dom::ThemeChoice::Light => ("☀", "テーマ: ライト。クリックでダークに"),
            dom::ThemeChoice::Dark => ("☾", "テーマ: ダーク。クリックで自動（OS の設定）に"),
        }
    }

    fn cycle_theme(&mut self, ctx: &egui::Context) {
        let next = match self.theme {
            dom::ThemeChoice::System => dom::ThemeChoice::Light,
            dom::ThemeChoice::Light => dom::ThemeChoice::Dark,
            dom::ThemeChoice::Dark => dom::ThemeChoice::System,
        };
        self.theme = next;
        dom::apply_theme(next);
        set_theme(ctx, next);
    }

    /// 論文ライブラリ（全画面のページ）。
    fn library_page(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui.ctx());
        let shared = self.shared.clone();
        let mut host = LibraryHost { app: self, p };
        crate::library_view::page(&shared, ui, &mut host);
    }

    fn open_settings(&mut self) {
        // 本文の上に残る操作メニューは閉じる
        crate::selection_menu::hide();
        // スマホは設定が収まるようシートを全体にする
        if self.is_mobile() {
            self.settings_return = Some(dom::sheet());
            dom::set_sheet(dom::Sheet::Full);
        }
        self.settings_open = true;
        // スマホは開くたびにカテゴリの一覧から（PC は前に見ていたカテゴリのまま）
        if self.is_mobile() {
            self.settings_page = None;
        }
    }

    /// 設定を閉じる。`restore` ならシートを開く前の高さに戻す。
    fn close_settings(&mut self, restore: bool) {
        self.settings_open = false;
        if let Some(sheet) = self.settings_return.take()
            && restore
        {
            dom::set_sheet(sheet);
        }
    }

    /// 設定（⚙）の画面。
    fn settings_modal(&mut self, ctx: &egui::Context) {
        let layout = {
            use std::hash::{Hash, Hasher};
            let s = self.shared.borrow();
            let mut h = std::collections::hash_map::DefaultHasher::new();
            s.recent.is_empty().hash(&mut h);
            s.local.enabled.hash(&mut h);
            std::mem::discriminant(&s.local.phase).hash(&mut h);
            std::mem::discriminant(&s.health).hash(&mut h);
            s.knowledge
                .list
                .as_ref()
                .map(|l| l.items.len())
                .hash(&mut h);
            s.knowledge.error.is_some().hash(&mut h);
            self.knowledge_open.hash(&mut h);
            self.settings_page.hash(&mut h);
            h.finish()
        };
        let mut size = std::mem::take(&mut self.settings_size);
        // 左に一覧を出す「アカウント管理」は広く使う
        size.max_width = if self.settings_page == Some(settings::SettingsPage::Members) {
            settings::SETTINGS_WIDE_WIDTH
        } else {
            settings::SETTINGS_WIDTH
        };
        let resp = self.app_modal(
            ctx,
            "settings_modal",
            layout,
            &mut size,
            Self::settings_header,
            Self::settings_body,
        );
        self.settings_size = size;
        let esc = resp.is_top_modal && ctx.input(|i| i.key_pressed(egui::Key::Escape));
        if self.settings_open && (esc || resp.backdrop_response.clicked()) {
            self.close_settings(true);
            ctx.request_repaint();
        }
    }

    fn settings_header(&mut self, ui: &mut egui::Ui, p: &Palette) {
        if theme::modal_header(ui, p, "設定", true, "閉じる") {
            self.close_settings(true);
            ui.ctx().request_repaint();
        }
        ui.separator();
    }

    /// 付箋（📌）。論文を開いているときだけ出す。
    fn bookmark_menu(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let (has_paper, bookmark, error) = {
            let s = self.shared.borrow();
            (
                // PDF の文字のレイヤーは段落の番号を持たないので、付箋は arXiv の論文だけ
                s.paper_ref()
                    .is_some_and(|(id, _)| paper_reader_shared::pdf::pdf_id_of(&id).is_none()),
                s.bookmark.clone(),
                s.bookmark_error.clone(),
            )
        };
        if !has_paper {
            return;
        }
        let icon = RichText::new("📌").size(crate::theme::body());
        let icon = if bookmark.is_some() {
            icon.color(theme::BOOKMARK)
        } else {
            icon.color(p.weak)
        };
        ui.menu_button(icon, |ui| {
            if self.bookmark_body(ui, p, &bookmark, &error) {
                ui.close();
            }
        })
        .response
        .on_hover_text(if bookmark.is_some() {
            "付箋（貼ってあります）"
        } else {
            "付箋を貼る"
        });
    }

    /// 付箋のメニューの中身（スマホの見出しの 📌 と、PC のヘッダーの 📌 で共通）。閉じてよければ true。
    pub(crate) fn bookmark_body(
        &mut self,
        ui: &mut egui::Ui,
        p: &Palette,
        bookmark: &Option<paper_reader_shared::Bookmark>,
        error: &Option<String>,
    ) -> bool {
        let mut close = false;
        ui.set_min_width(250.0);
        ui.label(RichText::new("付箋（どこまで読んだか）").strong());
        ui.separator();
        if let Some(b) = &bookmark {
            ui.label(
                RichText::new(format!("{}  {}…", format_time(b.updated_at), b.snippet))
                    .size(crate::theme::caption())
                    .color(p.weak),
            );
            if ui.button("↪ 付箋へ移動").clicked() {
                state::jump_to_bookmark(&self.shared);
                close = true;
            }
        }
        let label = if bookmark.is_some() {
            "📌 ここに貼り直す"
        } else {
            "📌 ここまで読んだ（付箋を貼る）"
        };
        if ui
            .button(label)
            .on_hover_text(
                "本文で選択している段落、無ければ画面のいちばん上の段落に貼ります。次に開くとそこから表示します",
            )
            .clicked()
        {
            state::place_bookmark(&self.shared, ui.ctx());
            close = true;
        }
        if bookmark.is_some() && ui.button("付箋をはがす").clicked() {
            state::remove_bookmark(&self.shared, ui.ctx());
            close = true;
        }
        if let Some(e) = &error {
            ui.add_space(4.0);
            ui.label(
                RichText::new(e)
                    .size(crate::theme::caption())
                    .color(p.error),
            );
        }
        close
    }

    /// 共有（🔗）。論文か PDF を開いているときだけ出す。リンクはクリップボードに入れる。
    fn share_menu(&mut self, ui: &mut egui::Ui, p: &Palette) {
        // PDF なら（論文の URL から開いたか）
        let (has_paper, pdf, message) = {
            let s = self.shared.borrow();
            let is_pdf = s
                .paper_ref()
                .is_some_and(|(id, _)| paper_reader_shared::pdf::pdf_id_of(&id).is_some());
            let pdf = s.current_pdf_share().map(|(_, _, url)| url.is_some());
            (
                // PDF は共有キーが分かるときだけ
                s.paper_ref().is_some() && (!is_pdf || pdf.is_some()),
                pdf,
                s.share_message.clone(),
            )
        };
        if !has_paper {
            return;
        }
        let icon = RichText::new("🔗").size(crate::theme::body()).color(p.weak);
        ui.menu_button(icon, |ui| {
            if self.share_body(ui, p, pdf, &message) {
                ui.close();
            }
        })
        .response
        .on_hover_text("共有（リンクをコピー）");
    }

    /// 共有のメニューの中身（スマホの見出しの 🔗 と、PC のヘッダーの 🔗 で共通）。閉じてよければ true。
    /// `pdf` は PDF なら Some（論文のサイトから取ってきた PDF なら true）。
    pub(crate) fn share_body(
        &mut self,
        ui: &mut egui::Ui,
        p: &Palette,
        pdf: Option<bool>,
        message: &Option<(bool, String)>,
    ) -> bool {
        let mut close = false;
        ui.set_min_width(260.0);
        ui.label(RichText::new("共有（リンクをコピー）").strong());
        ui.separator();
        let items: &[(state::ShareKind, &str, &str)] = match pdf {
            None => &[
                (
                    state::ShareKind::Position,
                    "📍 読んでいる位置のリンク",
                    "本文で選択している段落、無ければ画面のいちばん上の段落を開くリンク。このサーバーにログインできる人が開けます",
                ),
                (
                    state::ShareKind::Paper,
                    "📄 この論文のリンク",
                    "この論文をこのアプリで開くリンク。このサーバーにログインできる人が開けます",
                ),
                (
                    state::ShareKind::Source,
                    "🌐 元の論文の URL",
                    "arXiv などの論文のページの URL。アプリを使わない人にも送れます",
                ),
            ],
            // 論文のサイトから取ってきた PDF（ChemRxiv など）
            Some(true) => &[
                (
                    state::ShareKind::Position,
                    "📍 読んでいるページのリンク",
                    "画面のいちばん上のページを開くリンク。このサーバーにログインできる人が開け、開いた人の「📄 PDF」にも加わります",
                ),
                (
                    state::ShareKind::Paper,
                    "📄 この論文のリンク",
                    "この論文をこのアプリで開くリンク。このサーバーにログインできる人が開けます",
                ),
                (
                    state::ShareKind::Source,
                    "🌐 元の論文の URL",
                    "論文のページの URL。アプリを使わない人にも送れます",
                ),
            ],
            // アップロードした PDF
            Some(false) => &[
                (
                    state::ShareKind::Position,
                    "📍 読んでいるページのリンク",
                    "画面のいちばん上のページを開くリンク。リンクを開いた人（このサーバーにログインできる人）の「📄 PDF」にこの PDF が加わります",
                ),
                (
                    state::ShareKind::Paper,
                    "📄 この PDF のリンク",
                    "この PDF をこのアプリで開くリンク。リンクを開いた人（このサーバーにログインできる人）の「📄 PDF」にこの PDF が加わります",
                ),
            ],
        };
        if pdf == Some(false) {
            ui.label(
                RichText::new("リンクを渡した人は、この PDF を見られるようになります")
                    .size(crate::theme::caption())
                    .color(p.weak),
            );
        }
        for &(kind, label, hint) in items {
            if ui.button(label).on_hover_text(hint).clicked() {
                state::copy_share_link(&self.shared, ui.ctx(), kind);
            }
        }
        // 論文の QR（#95）: 論文のリンクを QR にして見せる（HTML の論文だけ。PDF はそのサーバーにしか無い）
        if pdf.is_none()
            && ui
                .button("📱 QR で見せる")
                .on_hover_text(
                    "この論文（ID・題名と、あなたのタグ・メモ）を QR にして見せます。別の Yomu の「論文」タブの「📷 QR で論文を開く」で読むと、その Yomu に登録できます",
                )
                .clicked()
        {
            state::show_paper_qr(&self.shared, ui.ctx());
            close = true;
        }
        self.quote_section(ui, p);
        ui.separator();
        // 公開の範囲（#101）: 入っているグループがあれば、全員かグループだけを選べる
        let (groups, scope_ok) = crate::members_view::share_scope(ui, p);
        if ui
            .add_enabled(scope_ok, egui::Button::new("👥 公開する"))
            .on_hover_text(
                "論文ライブラリの「共有された論文」に、あなたの名前で並べます。範囲に選んだ人（選ばなければこのサーバーにログインできる全員）が開けます。あとで取り消せます",
            )
            .clicked()
        {
            if let Some(mut req) = state::publish_request(&self.shared.borrow()) {
                req.groups = groups;
                crate::library_view::publish(&self.shared, ui.ctx(), req);
            }
            close = true;
        }
        if let Some((ok, m)) = &message {
            ui.add_space(4.0);
            ui.label(
                RichText::new(m)
                    .size(crate::theme::caption())
                    .color(if *ok { p.ok } else { p.error }),
            );
        }
        close
    }

    /// 共有の「✂ 選んだ所を引用」（#93）: 選んでいる文字があれば、その位置を開くリンクつきの引用を 3 つの形でコピーできる。
    fn quote_section(&self, ui: &mut egui::Ui, p: &Palette) {
        use paper_reader_shared::share::CiteFormat;
        let quote = crate::pdf_app::selected_quote()
            .map(|(_, text)| text)
            .or_else(|| {
                self.shared
                    .borrow()
                    .selection
                    .as_ref()
                    .map(|s| s.text.clone())
            });
        let Some(quote) = quote.filter(|q| !q.trim().is_empty()) else {
            return;
        };
        ui.separator();
        ui.label(RichText::new("✂ 選んだ所を引用（リンクつき）").strong());
        ui.label(
            RichText::new(format!(
                "「{}」",
                paper_reader_shared::tree_image::clip_title(&quote, 40)
            ))
            .size(crate::theme::caption())
            .color(p.weak),
        );
        let items = [
            (
                CiteFormat::Plain,
                "📋 引用文とリンク（Word・PowerPoint）",
                "“引用文” — 題名 と、選んだ所を開くリンクの 3 行をコピーします",
            ),
            (
                CiteFormat::Markdown,
                "📝 Markdown の引用",
                "> 引用文 と — [題名](リンク) をコピーします",
            ),
            (
                CiteFormat::Link,
                "🔗 選んだ所のリンクだけ",
                "開くと選んだ所へ移り、その文字に印を付けるリンクをコピーします",
            ),
        ];
        for (format, label, hint) in items {
            if ui.button(label).on_hover_text(hint).clicked() {
                state::copy_quote(&self.shared, ui.ctx(), &quote, format);
            }
        }
    }

    /// 画面（wasm）とサーバーのバージョン・Git ハッシュ。食い違っていたら再読み込みを促す。
    fn version_info(&self, ui: &mut egui::Ui) {
        let web = build_version_label();
        ui.label(RichText::new(format!("画面: {web}")).small().weak())
            .on_hover_text("この画面（ブラウザで動いている部分）をビルドしたバージョンとコミット");
        let s = self.shared.borrow();
        let HealthStatus::Ok(h) = &s.health else {
            return;
        };
        if h.version.is_empty() {
            return;
        }
        let server = version_label(&h.version, &h.git_hash, &h.git_date);
        ui.label(RichText::new(format!("サーバー: {server}")).small().weak())
            .on_hover_text("サーバーをビルドしたバージョンとコミット");
        let differs = h.version != APP_VERSION
            || (!h.git_hash.is_empty() && !GIT_HASH.is_empty() && h.git_hash != GIT_HASH);
        if differs {
            let warn = ui.visuals().warn_fg_color;
            ui.add(
                egui::Label::new(
                    RichText::new(
                        "画面とサーバーのバージョンが違います。ページを再読み込みしてください",
                    )
                    .small()
                    .color(warn),
                )
                .wrap(),
            );
        }
    }

    /// LLM の状態（丸と短い文言。詳しくはホバーで、クリックで再確認）。
    fn llm_status(&self, ui: &mut egui::Ui, p: &Palette) {
        self.llm_status_sized(ui, p, false);
    }

    /// `dot_only` なら色の丸だけにする（スマホの見出しにボタンが多くて幅が足りないとき）。
    fn llm_status_sized(&self, ui: &mut egui::Ui, p: &Palette, dot_only: bool) {
        let (level, text, detail) = chrome::llm_summary(&self.shared.borrow().health);
        let color = match level {
            crate::app_chrome::LlmLevel::Checking => p.weak,
            crate::app_chrome::LlmLevel::Ok => p.ok,
            crate::app_chrome::LlmLevel::Error => p.error,
        };
        // スマホでは短く「LLM」だけ（詳しくは押すと再確認、色で状態が分かる）
        let text = if dot_only {
            String::new()
        } else if self.is_mobile() {
            "LLM".to_string()
        } else {
            text
        };
        let name = if text.is_empty() {
            "LLM".to_string()
        } else {
            text.clone()
        };
        // 丸 + 文言の角丸ラベルを、内容の大きさぴったりに描く
        let galley =
            ui.painter()
                .layout_no_wrap(text, theme::body_font(crate::theme::caption()), p.text);
        let size = if dot_only {
            egui::vec2(26.0, 24.0)
        } else {
            egui::vec2(9.0 + 8.0 + 5.0 + galley.size().x + 10.0, 24.0)
        };
        let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
        let painter = ui.painter();
        painter.rect_filled(rect, 12.0, color.gamma_multiply(0.14));
        painter.circle_filled(egui::pos2(rect.left() + 13.0, rect.center().y), 4.0, color);
        painter.galley(
            egui::pos2(rect.left() + 22.0, rect.center().y - galley.size().y / 2.0),
            galley,
            p.text,
        );
        let resp = resp
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(format!("{detail}\nクリックで再確認"));
        if resp.clicked() {
            state::refresh_health(&self.shared, ui.ctx());
        }
    }

    /// スマホでシートを下げているときの、選んだ単語の小さな和訳（タップで詳しく）。
    fn word_strip(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let (word, dict, ai, show_kana) = {
            let s = self.shared.borrow();
            let Some(sel) = &s.selection else {
                return;
            };
            (
                sel.text.clone(),
                s.dict.clone(),
                s.dict_ai.clone(),
                s.show_kana,
            )
        };
        let mut expand = false;
        let r = match &dict {
            DictStatus::Loaded(r) => Some(r),
            _ => None,
        };
        let head = r
            .map(|r| r.headword.as_deref().unwrap_or(&r.query))
            .unwrap_or(&word);
        // 右のボタンを先に置き、見出し・読み・品詞は残りの幅で省略する（重ならないように）
        egui::Sides::new().shrink_left().truncate().show(
            ui,
            |ui| {
                ui.label(
                    RichText::new(head)
                        .size(crate::theme::heading())
                        .strong()
                        .color(p.strong),
                );
                speak_button(ui, p, head);
                // 品詞は短いので先に出し、長くなる読みを最後にする
                if let Some((head, meanings)) = r.map(entry_meanings) {
                    let summary = pos_summary(head, meanings);
                    if !summary.is_empty() {
                        let text = summary
                            .iter()
                            .map(|pos| pos.short())
                            .collect::<Vec<_>>()
                            .join("・");
                        ui.label(RichText::new(text).size(crate::theme::body()).color(p.word))
                            .on_hover_text(POS_HINT);
                    }
                }
                if let Some(kana) = r
                    .filter(|_| show_kana)
                    .and_then(|r| r.note.as_ref())
                    .and_then(|n| n.kana.as_deref())
                {
                    ui.label(RichText::new(kana).size(crate::theme::body()).color(p.weak));
                }
            },
            |ui| {
                expand = theme::subtle_button(ui, "詳しく").clicked();
                if r.is_some_and(|r| {
                    r.headword.is_none()
                        && r.note.as_ref().is_some_and(|n| {
                            !n.meanings.is_empty() && n.meanings_source == Some(WordSource::Llm)
                        })
                }) {
                    theme::chip(ui, "AI 訳", p.sentence, p.sentence_soft);
                }
            },
        );
        let (text, weak) = match (&dict, &ai) {
            (DictStatus::Loading, _) => ("辞書を検索中…".to_string(), true),
            (DictStatus::Error(e), _) => (format!("辞書: {e}"), true),
            (DictStatus::Loaded(r), ai) => match compact_meanings(r) {
                Some(m) => (m, false),
                None if *ai == DictAiPhase::Loading => ("AI で訳しています…".into(), true),
                None => ("辞書に見つかりませんでした".into(), true),
            },
            (DictStatus::Idle, _) => (String::new(), true),
        };
        let label = egui::Label::new(
            RichText::new(text)
                .size(crate::theme::body())
                .color(if weak { p.weak } else { p.text }),
        );
        if self.strip_line(ui, p, label) || expand {
            self.shared.borrow_mut().tab = Tab::Explain;
            dom::set_sheet(dom::Sheet::Half);
        }
    }

    /// スマホでシートを下げたまま英文を選んだときの小さな表示。
    /// 範囲を調整している本文を隠さず、解説を始める・開くボタンだけを出す。
    fn sentence_strip(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let (text, mode, phase) = {
            let s = self.shared.borrow();
            let Some(sel) = &s.selection else {
                return;
            };
            (sel.text.clone(), sel.mode, s.explain.phase.clone())
        };
        let status = match &phase {
            ExplainPhase::Idle if mode == Mode::Formula => "数式を選択中",
            ExplainPhase::Idle if mode == Mode::Word => "単語を選択中",
            ExplainPhase::Idle => "英文を選択中",
            ExplainPhase::Done => "解説ができました",
            ExplainPhase::Error(_) => "解説できませんでした",
            _ => "解説を生成中…",
        };
        let (mut explain, mut open) = (false, false);
        egui::Sides::new().shrink_left().truncate().show(
            ui,
            |ui| {
                mode_chip(ui, p, mode);
                if phase.is_running() {
                    ui.spinner();
                }
                ui.label(
                    RichText::new(status)
                        .size(crate::theme::body())
                        .color(p.weak),
                );
            },
            |ui| {
                if phase == ExplainPhase::Idle {
                    explain = theme::primary_button(ui, "解説する", true).clicked();
                    open = theme::subtle_button(ui, "開く").clicked();
                } else {
                    open = theme::primary_button(ui, "見る", true).clicked();
                }
            },
        );
        // 選べている範囲が分かるように、終わりの方を出す
        let label = egui::Label::new(
            RichText::new(selection_ends(&shown_selection(&text, mode)))
                .size(crate::theme::body())
                .color(p.text),
        );
        let line_clicked = self.strip_line(ui, p, label);
        if explain {
            self.shared.borrow_mut().tab = Tab::Explain;
            state::start_explain(&self.shared, ui.ctx(), false);
        } else if open || line_clicked {
            self.shared.borrow_mut().tab = Tab::Explain;
            dom::set_sheet(if phase == ExplainPhase::Idle {
                dom::Sheet::Half
            } else {
                dom::Sheet::Full
            });
        }
    }

    /// 小さな表示の 2 行目。右端には、下のタブと同じように ⚙ を置く。文が押されたら true。
    fn strip_line(&mut self, ui: &mut egui::Ui, p: &Palette, label: egui::Label) -> bool {
        let mut clicked = false;
        let mut settings = false;
        egui::Sides::new().shrink_left().truncate().show(
            ui,
            |ui| {
                clicked = ui
                    .add(label.truncate().sense(egui::Sense::click()))
                    .clicked();
            },
            |ui| settings = gear_button(ui, p),
        );
        if settings {
            self.open_settings();
        }
        clicked
    }

    /// 単語帳の上限の知らせを出すか（単語帳は英語の機能なので、英語がオフなら出さない）。
    fn store_warning_shown(&self) -> bool {
        let s = self.shared.borrow();
        s.store_warning.is_some() && s.features.english
    }

    /// 直近に引いた単語のメモを、本文の上の 1 行に反映する。
    fn sync_recent_bar(&self) {
        let s = self.shared.borrow();
        let active = s
            .selection
            .as_ref()
            .filter(|sel| sel.mode == Mode::Word)
            .map(|sel| sel.text.as_str());
        // 英語の機能がオフなら単語のメモも出さない
        let limit = if s.show_recent && s.features.english {
            usize::MAX
        } else {
            0
        };
        crate::recent_bar::render(s.recent.items().take(limit), active);
    }

    // ───────────── 入力欄と論文 ─────────────

    /// 検索欄とボタン。欄は canvas の上に重ねた HTML の入力欄で、egui 側は同じ場所に下地を描く
    /// （メニューやモーダルが重なるあいだは入力欄を隠し、下地に入力中の文字を見せる）。
    fn input_bar(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui.ctx());
        let loading = matches!(self.shared.borrow().paper, PaperStatus::Loading);
        self.input = crate::search_input::value(Field::Search);
        let is_paper = paper_url_from_input(&self.input).is_some();
        let label = if is_paper { "開く" } else { "探す" };
        let mut submit =
            crate::search_input::take_submitted(Field::Search) && !self.input.trim().is_empty();
        ui.horizontal(|ui| {
            let button_width = 64.0;
            let size = egui::vec2(ui.available_width() - button_width - 8.0, 34.0);
            let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
            let text = std::mem::take(&mut self.input);
            let placed = self.overlay_input(ui, &p, Field::Search, rect, &text, SEARCH_HINT);
            self.input = text;
            if placed && std::mem::take(&mut self.focus_input) {
                crate::search_input::focus(Field::Search);
            }
            ui.scope(|ui| {
                ui.set_min_size(egui::vec2(button_width, 34.0));
                let enabled = !self.input.trim().is_empty() && !(is_paper && loading);
                if theme::primary_button(ui, label, enabled)
                    .on_hover_text(if is_paper {
                        "この論文を開きます"
                    } else {
                        "論文ライブラリを開いて探します（読む画面では検索しません）"
                    })
                    .clicked()
                {
                    submit = true;
                }
            });
        });
        if submit && !(is_paper && loading) {
            state::submit_input(&self.shared, ui.ctx(), &self.input);
        }
    }

    /// `rect` に HTML の入力欄を重ねる。重ねたら true。
    /// メニューやモーダルが重なるあいだは重ねず、下地に入力中の文字（空なら案内文）を描く。
    fn overlay_input(
        &mut self,
        ui: &mut egui::Ui,
        p: &Palette,
        field: Field,
        rect: egui::Rect,
        text: &str,
        hint: &str,
    ) -> bool {
        let covered = {
            let s = self.shared.borrow();
            self.settings_open
                || s.feedback.open
                || s.store_warning.is_some()
                // PC のヘッダーの 📌・🔗・🌿 のメニュー（解説ペインの右上に出る）
                || self.header_menu.is_some()
                || egui::Popup::is_any_open(ui.ctx())
        };
        if covered {
            ui.painter().rect_filled(rect, 8.0, p.card);
            let (text, color) = if text.is_empty() {
                (hint, p.weak)
            } else {
                (text, p.text)
            };
            ui.painter().with_clip_rect(rect.shrink(10.0)).text(
                rect.left_center() + egui::vec2(10.0, 0.0),
                egui::Align2::LEFT_CENTER,
                text,
                theme::body_font(crate::theme::body()),
                color,
            );
            return false;
        }
        if !ui.is_rect_visible(rect) {
            return false;
        }
        crate::search_input::place(field, rect, ui.ctx().zoom_factor());
        self.placed_inputs.push(field);
        true
    }

    /// チャットの質問欄と送信ボタン（回答の生成中は停止ボタン）。
    fn chat_bar(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui.ctx());
        let ctx = ui.ctx().clone();
        let (running, restore, web_available, web_on) = {
            let mut s = self.shared.borrow_mut();
            let web = matches!(&s.health, HealthStatus::Ok(h) if h.web_search);
            let chat = &mut s.explain.chat;
            (
                chat.phase.is_running(),
                chat.restore_input.take(),
                web,
                chat.web_search,
            )
        };
        if let Some(text) = restore {
            crate::search_input::set_value(Field::Chat, &text);
        }
        let text = crate::search_input::value(Field::Chat);
        let mut submit = crate::search_input::take_submitted(Field::Chat);
        ui.horizontal(|ui| {
            // Web 検索の切り替え（サーバーに OLLAMA_API_KEY があるときだけ出す）
            if web_available {
                let toggle = ui
                    .add_sized(
                        [34.0, 34.0],
                        egui::Button::selectable(
                            web_on,
                            RichText::new("🌐").size(crate::theme::title()),
                        ),
                    )
                    .on_hover_text(if web_on {
                        "Web で調べて答える: オン（選んだ語と質問を ollama.com に送って検索します）"
                    } else {
                        "Web で調べて答える: オフ（タップでオン）"
                    });
                if toggle.clicked() {
                    self.shared.borrow_mut().explain.chat.web_search = !web_on;
                }
            }
            let button_width = 64.0;
            let size = egui::vec2(ui.available_width() - button_width - 8.0, 34.0);
            let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
            let placed = self.overlay_input(ui, &p, Field::Chat, rect, &text, CHAT_HINT);
            // スマホでは勝手にキーボードを出さない（会話が隠れるため）
            if placed
                && std::mem::take(&mut self.shared.borrow_mut().explain.chat.focus_input)
                && !self.is_mobile()
            {
                crate::search_input::focus(Field::Chat);
            }
            ui.scope(|ui| {
                ui.set_min_size(egui::vec2(button_width, 34.0));
                if running {
                    if theme::subtle_button(ui, "停止").clicked() {
                        state::stop_chat(&self.shared);
                    }
                } else if theme::primary_button(ui, "送信", !text.trim().is_empty()).clicked() {
                    submit = true;
                }
            });
        });
        // 生成中に Enter を押した質問は入力欄に残る
        if submit && state::send_chat(&self.shared, &ctx, &text) {
            crate::search_input::set_value(Field::Chat, "");
        }
    }

    /// チャットの会話。
    fn chat_card(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        let (turns, answer, phase, scroll, sources, pending, searching) = {
            let mut s = self.shared.borrow_mut();
            let web = matches!(&s.health, HealthStatus::Ok(h) if h.web_search);
            let chat = &mut s.explain.chat;
            (
                chat.turns.clone(),
                chat.answer.clone(),
                chat.phase.clone(),
                std::mem::take(&mut chat.scroll_to_question),
                chat.sources.clone(),
                chat.pending_sources.clone(),
                web && chat.web_search,
            )
        };
        let card_top = ui.cursor().top();
        let mut question_top = None;
        theme::card(ui, |ui| {
            let header = ui.horizontal(|ui| {
                theme::section_title(ui, "チャット");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::subtle_button(ui, "閉じる")
                        .on_hover_text("質問欄を閉じます（別の単語や英文を選ぶまで会話は残ります）")
                        .clicked()
                    {
                        state::close_chat(&self.shared);
                    }
                });
            });
            // 開いた直後は、解説の下にあるチャットまで送る
            if scroll && turns.is_empty() {
                header.response.scroll_to_me(Some(egui::Align::TOP));
            }
            if searching {
                ui.label(
                    RichText::new("🌐 Web 検索オン: 選んだ語と質問を ollama.com に送って検索し、出典つきで答えます")
                        .size(crate::theme::caption())
                        .color(p.weak),
                );
            }
            if turns.is_empty() {
                ui.label(
                    RichText::new("この解説について、続けて質問できます。")
                        .size(crate::theme::body())
                        .color(p.weak),
                );
                ui.horizontal_wrapped(|ui| {
                    let formula = self
                        .shared
                        .borrow()
                        .explain
                        .target
                        .as_ref()
                        .is_some_and(|(m, _)| *m == Mode::Formula);
                    let suggestions = if formula {
                        FORMULA_CHAT_SUGGESTIONS
                    } else {
                        CHAT_SUGGESTIONS
                    };
                    for q in suggestions {
                        if theme::subtle_button(ui, q).clicked() {
                            state::send_chat(&self.shared, &ctx, q);
                        }
                    }
                });
            }
            let last_question = turns.iter().rposition(|t| t.role == ChatRole::User);
            for (i, turn) in turns.iter().enumerate() {
                ui.add_space(6.0);
                match turn.role {
                    ChatRole::User => {
                        let r = question_bubble(ui, p, &turn.content);
                        if Some(i) == last_question {
                            question_top = Some(r.rect.top());
                            if scroll {
                                r.scroll_to_me(Some(egui::Align::TOP));
                            }
                        }
                    }
                    ChatRole::Assistant => {
                        self.answer_view(ui, i, &turn.content);
                        if let Some((_, list)) = sources.iter().find(|(n, _)| *n == i) {
                            sources_view(ui, p, list);
                        }
                    }
                }
            }
            if !answer.is_empty() {
                ui.add_space(6.0);
                self.answer_view(ui, turns.len(), &answer);
            }
            if phase.is_running() && !pending.is_empty() {
                sources_view(ui, p, &pending);
            }
            let waiting = match &phase {
                ExplainPhase::Connecting if searching && pending.is_empty() => {
                    Some("Web で検索しています…")
                }
                ExplainPhase::Connecting => Some("回答を準備中…"),
                ExplainPhase::Queued => Some("順番待ち中…（LLM がほかの処理をしています）"),
                ExplainPhase::Streaming => Some("生成中…"),
                ExplainPhase::Idle | ExplainPhase::Done => None,
                ExplainPhase::Error(msg) => {
                    notice(ui, p, msg);
                    if let Some(i) = last_question
                        && theme::subtle_button(ui, "再試行").clicked()
                    {
                        state::send_chat(&self.shared, &ctx, &turns[i].content);
                    }
                    None
                }
            };
            if let Some(text) = waiting {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(
                        RichText::new(text)
                            .size(crate::theme::caption())
                            .color(p.weak),
                    );
                });
            }
        });
        // 開いた直後のチャットや最後の質問を上端まで送れるよう下に余白を取る（回答はその余白に流れる）
        if let Some(top) = question_top.or_else(|| turns.is_empty().then_some(card_top)) {
            let below = ui.cursor().top() - top;
            ui.add_space((ui.clip_rect().height() - below - 24.0).max(0.0));
        }
    }

    /// AI の回答（左寄せの吹き出し）。
    fn answer_view(&mut self, ui: &mut egui::Ui, index: usize, markdown: &str) {
        let p = theme::palette(ui.ctx());
        let markdown = plain_arrows(markdown);
        let max_w = ui.available_width() * ANSWER_BUBBLE_WIDTH;
        egui::Frame::new()
            .fill(p.bg)
            .stroke(egui::Stroke::new(1.0, p.card_stroke))
            .corner_radius(egui::CornerRadius {
                nw: 4,
                ne: 14,
                sw: 14,
                se: 14,
            })
            .inner_margin(Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_max_width(max_w);
                ui.push_id(("chat-answer", index), |ui| {
                    self.markdown_with_math(ui, &markdown);
                });
            });
    }

    fn paper_card(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui.ctx());
        let paper = self.shared.borrow().paper.clone();
        match paper {
            PaperStatus::Empty => {}
            PaperStatus::Loading => {
                ui.add_space(8.0);
                theme::card(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new("論文を読み込み中…").color(p.weak));
                    });
                });
            }
            PaperStatus::Loaded {
                id,
                title,
                source_url,
            } => {
                // スマホでは出さない（題名は本文の先頭にあり、シートの高さを節約する）
                if self.is_mobile() {
                    let _ = (&id, &title, &source_url);
                    return;
                }
                ui.add_space(8.0);
                theme::card(ui, |ui| {
                    ui.horizontal(|ui| {
                        let is_pdf = paper_reader_shared::pdf::pdf_id_of(&id).is_some();
                        let chip = if is_pdf {
                            "PDF".to_string()
                        } else {
                            format!("arXiv:{id}")
                        };
                        theme::chip(ui, &chip, p.accent, p.accent_soft);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if !is_pdf {
                                ui.hyperlink_to(
                                    RichText::new("原文 ↗").size(crate::theme::caption()),
                                    source_url,
                                );
                            }
                            if theme::subtle_button(ui, "別の論文を開く")
                                .on_hover_text("「論文」タブに切り替えて、URL・ID の欄を出します")
                                .clicked()
                            {
                                self.shared.borrow_mut().tab = Tab::Search;
                                self.focus_input = true;
                            }
                        });
                    });
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new(title.clone())
                            .size(crate::theme::title())
                            .strong()
                            .color(p.strong),
                    );
                    // マイライブラリとタグ（#73。この画面で開ける論文だけ）
                    if paper_reader_shared::is_openable_paper_id(
                        paper_reader_shared::library::arxiv_base_id(&id).unwrap_or(&id),
                    ) {
                        ui.horizontal_wrapped(|ui| {
                            crate::mylib_view::mine_button(ui, &p, &id, &title, &[]);
                        });
                        let key = paper_reader_shared::library::arxiv_base_id(&id).unwrap_or(&id);
                        crate::mylib_view::tag_row(ui, &p, key);
                        crate::note_view::note_box(ui, &p, key, true);
                    }
                });
            }
            PaperStatus::Error(e) => {
                ui.add_space(8.0);
                notice(ui, &p, &e);
            }
        }
    }

    fn tabs(&mut self, ui: &mut egui::Ui) {
        let mut tab = self.shared.borrow().tab;
        let search_label = "論文";
        let english = self.shared.borrow().features.english;
        let tabs: Vec<(Tab, &str)> = [
            (Tab::Explain, "解説"),
            (Tab::Search, search_label),
            (Tab::History, "履歴"),
            (Tab::Grammar, "文法項目"),
            (Tab::Words, "単語帳"),
        ]
        .into_iter()
        .filter(|(t, _)| english || !t.needs_english())
        .collect();
        let changed = ui
            .scope(|ui| {
                // 狭い画面（iPhone の拡大表示など）では、タブが右にはみ出さないよう余白を詰める
                if ui.available_width() < NARROW_TABS_WIDTH {
                    ui.spacing_mut().button_padding.x = 4.0;
                }
                theme::segmented(ui, &mut tab, &tabs)
            })
            .inner;
        if changed {
            state::show_tab(&self.shared, tab);
        }
    }

    /// スマホ用のタブ。親指が届くようシートの下端に固定し、幅をタブの数で等分する。
    fn bottom_tabs(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui.ctx());
        let current = self.shared.borrow().tab;
        let search_label = "論文";
        let english = self.shared.borrow().features.english;
        let tabs: Vec<(Tab, &str)> = [
            (Tab::Explain, "解説"),
            (Tab::Search, search_label),
            (Tab::History, "履歴"),
            (Tab::Grammar, "文法項目"),
            (Tab::Words, "単語帳"),
        ]
        .into_iter()
        .filter(|(t, _)| english || !t.needs_english())
        .collect();
        let width = (ui.available_width() - GEAR_WIDTH) / tabs.len() as f32;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            for (tab, label) in tabs {
                let selected = tab == current;
                let (rect, resp) = ui.allocate_exact_size(
                    egui::vec2(width, BOTTOM_TAB_HEIGHT),
                    egui::Sense::click(),
                );
                resp.widget_info(|| {
                    egui::WidgetInfo::selected(egui::Role::Tab, true, selected, label)
                });
                let painter = ui.painter();
                if selected {
                    painter.rect_filled(rect.shrink2(egui::vec2(3.0, 2.0)), 10.0, p.accent_soft);
                }
                painter.text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    label,
                    theme::body_font(if width < NARROW_BOTTOM_TAB_WIDTH {
                        12.0
                    } else {
                        13.5
                    }),
                    if selected { p.accent } else { p.weak },
                );
                if resp.clicked() {
                    state::show_tab(&self.shared, tab);
                    // 小さくしているときにタブを押したら、中身が見える高さにする
                    dom::raise_sheet(dom::Sheet::Half);
                }
            }
            if gear_button(ui, &p) {
                self.open_settings();
            }
        });
    }

    // ───────────── 解説タブ ─────────────

    fn explain_button_at_right(&mut self, ui: &mut egui::Ui) {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if theme::primary_button(ui, "解説する", true).clicked() {
                state::start_explain(&self.shared, ui.ctx(), false);
            }
        });
    }

    fn explain_tab(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui.ctx());
        let (sel, has_paper) = {
            let s = self.shared.borrow();
            (s.selection.clone(), s.paper_ref().is_some())
        };
        let Some(sel) = sel else {
            let (features, jump_error) = {
                let s = self.shared.borrow();
                (s.features.clone(), s.share_jump_error.clone())
            };
            if let Some(e) = jump_error {
                ui.label(RichText::new(e).color(p.error));
                ui.add_space(6.0);
            }
            empty_explain(ui, &p, has_paper, self.is_mobile(), &features);
            if !has_paper {
                // 論文を開く前は、後で読む論文と最近見た論文からすぐ開けるようにする
                self.refresh_read_later_if_stale(ui.ctx());
                if !self.shared.borrow().read_later.items.is_empty() {
                    ui.add_space(10.0);
                    self.read_later_list(ui, &p, Some(READ_LATER_PREVIEW));
                }
                ui.add_space(10.0);
                self.recent_papers(ui, &p, Some(5));
            }
            return;
        };

        // スマホではすぐ押せるように、解説する前は上のカードにも「解説する」を出す
        let mobile = self.is_mobile();
        let can_explain = mobile && {
            let s = self.shared.borrow();
            s.explain.phase == ExplainPhase::Idle
        };
        // 辞書は英語の機能。オフならカードごと出さない
        let show_dict = sel.mode == Mode::Word && self.shared.borrow().features.english;
        // スマホで単語を選んだときは、見出し語が辞書にあるので「選択中」のカードを省き、訳を先頭に出す
        let dict_first = mobile && show_dict;
        if !dict_first {
            theme::card(ui, |ui| {
                ui.horizontal(|ui| {
                    mode_chip(ui, &p, sel.mode);
                    ui.label(
                        RichText::new("選択中")
                            .size(crate::theme::caption())
                            .color(p.weak),
                    );
                    if can_explain {
                        self.explain_button_at_right(ui);
                    }
                });
                ui.add_space(2.0);
                match sel.mode {
                    Mode::Word => {
                        ui.label(
                            RichText::new(&sel.text)
                                .size(crate::theme::display())
                                .strong()
                                .color(p.strong),
                        );
                    }
                    Mode::Sentence => {
                        let shown = readable_math(&sel.text);
                        let text = RichText::new(&*shown)
                            .size(crate::theme::title())
                            .color(p.strong);
                        if mobile {
                            // 長い英文で解説が画面の外に出ないよう、数行にまとめる
                            let mut job = egui::text::LayoutJob::simple(
                                shown.clone().into_owned(),
                                theme::body_font(crate::theme::title()),
                                p.strong,
                                ui.available_width(),
                            );
                            job.wrap.max_rows = SELECTION_PREVIEW_ROWS;
                            ui.label(job);
                        } else {
                            ui.label(text);
                        }
                    }
                    Mode::Formula => {
                        math_view::math(ui, &sel.text, false)
                            .on_hover_text(format!("元の LaTeX: {}", sel.text));
                    }
                }
                context_view(ui, &p, &sel);
            });
        }

        // 辞書
        if show_dict {
            if !dict_first {
                ui.add_space(10.0);
            }
            theme::card(ui, |ui| {
                ui.horizontal(|ui| {
                    theme::section_title(ui, "辞書");
                    if dict_first && can_explain {
                        self.explain_button_at_right(ui);
                    }
                });
                let retry = {
                    let s = self.shared.borrow();
                    dict_view(ui, &p, &s.dict, &s.dict_ai, s.show_kana)
                };
                if retry {
                    state::fetch_dict_ai(&self.shared, ui.ctx());
                }
                if dict_first {
                    context_view(ui, &p, &sel);
                }
            });
        }

        ui.add_space(10.0);
        self.explain_card(ui, &p);

        if self.shared.borrow().explain.chat.open {
            ui.add_space(10.0);
            self.chat_card(ui, &p);
        }

        if sel.mode != Mode::Formula && {
            let s = self.shared.borrow();
            s.local.enabled && s.features.english
        } {
            ui.add_space(10.0);
            self.local_llm_card(ui, &p, &sel);
        }
    }

    /// 実験モード: 端末の LLM の状態と、選択中のテキストの訳・計測値。
    fn local_llm_card(&mut self, ui: &mut egui::Ui, p: &Palette, sel: &dom::SelectionInfo) {
        use crate::local_llm::{self, LocalPhase};
        let local = self.shared.borrow().local.clone();
        let ctx = ui.ctx().clone();
        theme::card(ui, |ui| {
            ui.horizontal(|ui| {
                theme::section_title(ui, "🧪 端末の LLM（実験）");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::subtle_button(ui, "オフ")
                        .on_hover_text("実験モードをオフにして、モデルをメモリから外します（ダウンロードしたモデルは端末に残ります）")
                        .clicked()
                    {
                        local_llm::set_enabled(&self.shared, &ctx, false);
                    }
                });
            });

            // モデルの選択（サーバーにあるもの）
            if !local.models.is_empty() {
                let selected = local
                    .current_model()
                    .map(|m| m.label.clone())
                    .unwrap_or_default();
                let mut picked = None;
                ui.horizontal(|ui| {
                    egui::ComboBox::from_id_salt("local-llm-model")
                        .selected_text(selected)
                        .show_ui(ui, |ui| {
                            for m in &local.models {
                                let label = format!(
                                    "{}  {} · GPU {:.1} GB",
                                    m.label,
                                    format_bytes(m.bytes as i64),
                                    f64::from(m.vram_mb) / 1024.0
                                );
                                if ui
                                    .selectable_label(m.id == local.model_id, label)
                                    .on_hover_text(&m.note)
                                    .clicked()
                                {
                                    picked = Some(m.id.clone());
                                }
                            }
                        });
                    let loading = matches!(local.phase, LocalPhase::Loading { .. });
                    if !loading
                        && theme::subtle_button(ui, "削除")
                            .on_hover_text("このモデルを端末から消し、実験モードをオフにします")
                            .clicked()
                    {
                        local_llm::delete_model(&self.shared, &ctx);
                    }
                });
                if let Some(id) = picked {
                    local_llm::select_model(&self.shared, &ctx, &id);
                }
            }

            match &local.phase {
                LocalPhase::Off => {}
                LocalPhase::Unsupported => notice(
                    ui,
                    p,
                    "このブラウザは WebGPU に対応していないため、端末では動かせません",
                ),
                LocalPhase::Preparing => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new("準備しています…").color(p.weak));
                    });
                }
                LocalPhase::Loading { progress, text } => {
                    ui.add(
                        egui::ProgressBar::new(*progress)
                            .show_percentage()
                            .desired_height(14.0),
                    );
                    ui.label(
                        RichText::new(if text.is_empty() {
                            "モデルをダウンロードしています（初回のみ。次からは端末から読みます）"
                        } else {
                            text.as_str()
                        })
                        .size(crate::theme::caption())
                        .color(p.weak),
                    );
                }
                LocalPhase::Ready { load_secs } => {
                    ui.label(
                        RichText::new(format!("準備完了（読み込み {load_secs:.1} 秒）"))
                            .size(crate::theme::caption())
                            .color(p.ok),
                    );
                }
                LocalPhase::Error(e) => notice(ui, p, e),
            }

            if !matches!(local.phase, LocalPhase::Ready { .. }) {
                return;
            }
            let run = &local.run;
            let same_target = run
                .target
                .as_ref()
                .is_some_and(|(m, t)| *m == sel.mode && *t == sel.text);
            ui.horizontal(|ui| {
                if run.running {
                    ui.spinner();
                    if theme::subtle_button(ui, "停止").clicked() {
                        local_llm::interrupt();
                    }
                } else if theme::primary_button(
                    ui,
                    match sel.mode {
                        Mode::Word => "端末で訳す",
                        Mode::Sentence | Mode::Formula => "端末で和訳",
                    },
                    true,
                )
                .on_hover_text("この端末の LLM で訳し、速さを測ります（Mac の LLM は使いません）")
                .clicked()
                {
                    local_llm::translate(&self.shared, &ctx);
                }
            });
            if !same_target {
                return;
            }
            if !run.text.is_empty() {
                ui.label(
                    RichText::new(run.text.trim())
                        .size(crate::theme::body())
                        .color(p.text),
                );
            }
            if let Some(e) = &run.error {
                notice(ui, p, e);
            }
            if let Some(st) = &run.stats {
                ui.label(
                    RichText::new(format!(
                        "最初の文字 {:.1} 秒 · 合計 {:.1} 秒 · {} トークン · 生成 {:.1} トークン/秒 · 読み込み {:.0} トークン/秒",
                        st.ttft_ms / 1000.0,
                        st.total_ms / 1000.0,
                        st.tokens,
                        st.decode_tps,
                        st.prefill_tps
                    ))
                    .size(crate::theme::caption())
                    .color(p.weak),
                );
            }
        });
    }

    fn explain_card(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        let (phase, running, from_cache, markdown, is_sentence, show_slash, style, sel_mode) = {
            let s = self.shared.borrow();
            let style = s.explain.style;
            (
                s.explain.phase.clone(),
                s.explain.phase.is_running(),
                s.explain.from_cache,
                s.explain.markdown.clone(),
                // 和訳・文法項目・スラッシュリーディングは、英文の英語の解説のときだけ
                style == ExplainStyle::Standard
                    && s.explain
                        .target
                        .as_ref()
                        .is_some_and(|(m, _)| *m == Mode::Sentence),
                s.show_slash,
                style,
                s.selection.as_ref().map_or(Mode::Sentence, |sel| sel.mode),
            )
        };
        let (base_label, base_hint) = if sel_mode == Mode::Formula {
            ("数式", "記号の意味と式の読み解きを解説します")
        } else {
            ("英語", "和訳・文構造・文法を解説します")
        };
        let hint = match style {
            ExplainStyle::Standard => base_hint,
            ExplainStyle::Academic => ACADEMIC_HINT,
        };
        // スラッシュリーディングを表示しない設定なら、その節を隠す（生成し直さない）
        let markdown = if show_slash {
            markdown
        } else {
            without_section(&markdown, SLASH_READING_HEADING).into_owned()
        };
        let markdown = plain_arrows(&markdown).into_owned();
        // 表示する設定なのに付いていない解説（設定を変える前の解説）なら、付けて作り直せるようにする
        let missing_slash = show_slash
            && is_sentence
            && phase == ExplainPhase::Done
            && !markdown.contains(SLASH_READING_HEADING);

        let no_feature = self
            .shared
            .borrow()
            .features
            .default_style(sel_mode)
            .is_none();
        theme::card(ui, |ui| {
            ui.horizontal(|ui| {
                theme::section_title(ui, "AI 解説");
                // 解説の種類。オンの機能だけを、⚙ で決めた優先順に並べる（先頭が選択したときの既定）
                let options: Vec<(ExplainStyle, &str)> = self
                    .shared
                    .borrow()
                    .features
                    .available(sel_mode)
                    .into_iter()
                    .map(|f| {
                        let label = match f.style() {
                            ExplainStyle::Standard => base_label,
                            ExplainStyle::Academic => f.label(),
                        };
                        (f.style(), label)
                    })
                    .collect();
                let mut picked = style;
                if options.len() > 1 && theme::segmented(ui, &mut picked, &options) {
                    state::set_explain_style(&self.shared, &ctx, picked);
                } else if let [(_, label)] = options.as_slice() {
                    theme::chip(ui, label, p.weak, p.card_stroke);
                }
                if from_cache && phase == ExplainPhase::Done {
                    theme::chip(ui, "キャッシュ", p.weak, p.card_stroke)
                        .on_hover_text("保存済みの解説を表示しています");
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if running {
                        if theme::subtle_button(ui, "停止").clicked() {
                            state::stop_explain(&self.shared);
                        }
                    } else if phase == ExplainPhase::Done {
                        if theme::subtle_button(ui, "↻ 再生成")
                            .on_hover_text("キャッシュを使わずに解説を作り直します")
                            .clicked()
                        {
                            state::start_explain(&self.shared, &ctx, true);
                        }
                    } else if theme::primary_button(
                        ui,
                        if self.mobile == Some(true) {
                            "解説する"
                        } else {
                            "解説する  E"
                        },
                        true,
                    )
                    .on_hover_text(format!("{hint}（E キー）"))
                    .clicked()
                    {
                        state::start_explain(&self.shared, &ctx, false);
                    }
                });
            });

            self.knowledge_used(ui, p);
            if is_sentence && phase != ExplainPhase::Idle {
                self.grammar_chips(ui, p);
            }

            match &phase {
                ExplainPhase::Idle if no_feature => {
                    ui.label(
                        RichText::new(state::FEATURES_OFF_MESSAGE)
                            .size(crate::theme::body())
                            .color(p.weak),
                    );
                }
                ExplainPhase::Idle => {
                    ui.label(
                        RichText::new(match style {
                            ExplainStyle::Standard if sel_mode == Mode::Formula => {
                                "「解説する」を押すと、数式の解説がここに流れます。"
                            }
                            ExplainStyle::Standard => {
                                "「解説する」を押すと、和訳や文法の解説がここに流れます。"
                            }
                            ExplainStyle::Academic => {
                                "「解説する」を押すと、概念や背景の解説がここに流れます。"
                            }
                        })
                        .size(crate::theme::body())
                        .color(p.weak),
                    );
                }
                ExplainPhase::Connecting => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new("解説を準備中…").color(p.weak));
                    });
                }
                ExplainPhase::Queued => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(
                            RichText::new("順番待ち中…（LLM がほかの処理をしています）")
                                .color(p.weak),
                        );
                    });
                }
                ExplainPhase::Streaming | ExplainPhase::Done => {}
                ExplainPhase::Error(msg) => {
                    notice(ui, p, msg);
                    if theme::subtle_button(ui, "再試行").clicked() {
                        state::start_explain(&self.shared, &ctx, false);
                    }
                }
            }

            if !markdown.is_empty() {
                ui.add_space(2.0);
                self.explanation_view(ui, p, &markdown, running);
                if phase == ExplainPhase::Streaming {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(
                            RichText::new("生成中…")
                                .size(crate::theme::caption())
                                .color(p.weak),
                        );
                    });
                }
            }

            if missing_slash {
                ui.add_space(4.0);
                if theme::subtle_button(ui, "／ スラッシュリーディングを付けて解説し直す")
                    .on_hover_text("この解説はスラッシュリーディングなしで作られています")
                    .clicked()
                {
                    state::start_explain(&self.shared, &ctx, true);
                }
            }

            // 最後まで（または途中まで）読める解説があれば、続けて質問できる
            let can_chat = !running && !markdown.is_empty();
            let (chat_open, chat_turns) = {
                let s = self.shared.borrow();
                (s.explain.chat.open, s.explain.chat.turns.len())
            };
            if can_chat && !chat_open {
                ui.add_space(6.0);
                let label = if chat_turns == 0 {
                    "💬 続けて質問する"
                } else {
                    "💬 会話の続きを表示"
                };
                if theme::primary_button(ui, label, true)
                    .on_hover_text("この解説について、AI に続けて質問できます")
                    .clicked()
                {
                    state::open_chat(&self.shared);
                }
            }

            if phase == ExplainPhase::Done && !markdown.is_empty() {
                self.knowledge_add_row(ui, p);
            }

            ui.add_space(4.0);
            ui.separator();
            let mut slash = show_slash;
            if is_sentence
                && ui
                    .checkbox(
                        &mut slash,
                        RichText::new("スラッシュリーディング").size(crate::theme::body()),
                    )
                    .on_hover_text(
                        "意味のまとまりごとの区切り（/）と、語順どおりの直訳を表示します",
                    )
                    .changed()
            {
                self.shared.borrow_mut().set_show_slash(slash);
            }
            let mut auto = self.shared.borrow().auto_explain;
            if ui
                .checkbox(
                    &mut auto,
                    RichText::new("選択したら自動で解説").size(crate::theme::body()),
                )
                .changed()
            {
                self.shared.borrow_mut().auto_explain = auto;
            }
        });
    }

    /// 解説に添えた知識（RAG）の用語。
    fn knowledge_used(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let terms: Vec<String> = {
            let s = self.shared.borrow();
            s.explain.knowledge.iter().map(|k| k.term.clone()).collect()
        };
        if terms.is_empty() {
            return;
        }
        ui.label(
            RichText::new(format!("📚 参考にした知識: {}", terms.join("、")))
                .size(crate::theme::caption())
                .color(p.weak),
        )
        .on_hover_text("登録した知識のうち、この対象に近いものを AI に添えました（⚙ の「知識」で確認・削除できます）");
    }

    /// 「📚 知識に登録」と、その結果。
    fn knowledge_add_row(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let phase = self.shared.borrow().explain.knowledge_add.clone();
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| match &phase {
            state::KnowledgeAddPhase::Idle | state::KnowledgeAddPhase::Error(_) => {
                if theme::subtle_button(ui, "📚 知識に登録")
                    .on_hover_text(
                        "この解説から AI が用語と要点を整理して保存し、あとの解説・質問で近い内容のときに参考にします",
                    )
                    .clicked()
                {
                    state::add_knowledge(&self.shared, ui.ctx());
                }
                if let state::KnowledgeAddPhase::Error(e) = &phase {
                    ui.label(RichText::new(e).size(crate::theme::caption()).color(p.error));
                }
            }
            state::KnowledgeAddPhase::Adding => {
                ui.spinner();
                ui.label(
                    RichText::new("AI が知識を整理しています…")
                        .size(crate::theme::caption())
                        .color(p.weak),
                );
            }
            state::KnowledgeAddPhase::Added(term) => {
                ui.label(
                    RichText::new(format!("📚 「{term}」を知識に登録しました"))
                        .size(crate::theme::caption())
                        .color(p.ok),
                );
            }
        });
    }

    /// 設定画面の、登録した知識の一覧。
    fn knowledge_settings(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        let (stale, loading) = {
            let s = self.shared.borrow();
            (s.knowledge.stale, s.knowledge.loading)
        };
        if stale && !loading {
            state::refresh_knowledge(&self.shared, &ctx);
        }
        let (list, error) = {
            let s = self.shared.borrow();
            (s.knowledge.list.clone(), s.knowledge.error.clone())
        };
        let count = list.as_ref().map_or(0, |l| l.items.len());
        let header = match &list {
            Some(l) => format!("📚 知識（RAG） {count} / {} 件", l.max),
            None => "📚 知識（RAG）".to_string(),
        };
        let mut open = self.knowledge_open;
        let arrow = if open { "⏷" } else { "⏵" };
        if ui
            .selectable_label(false, format!("{arrow} {header}"))
            .on_hover_text("解説から登録した知識を確認・削除します")
            .clicked()
        {
            open = !open;
            self.knowledge_open = open;
        }
        if !open {
            return;
        }
        ui.indent("knowledge_settings", |ui| {
                if let Some(e) = &error {
                    notice(ui, p, e);
                }
                let Some(list) = list else {
                    ui.spinner();
                    return;
                };
                if list.embed_model.is_empty() {
                    ui.label(
                        RichText::new("サーバーの EMBED_MODEL が空のため、知識は使えません")
                            .size(crate::theme::caption())
                            .color(p.weak),
                    );
                    return;
                }
                if list.items.is_empty() {
                    ui.label(
                        RichText::new(
                            "まだありません。解説の下の「📚 知識に登録」で、AI が用語と要点を整理して保存します",
                        )
                        .size(crate::theme::caption())
                        .color(p.weak),
                    );
                    return;
                }
                let mut delete = None;
                egui::ScrollArea::vertical()
                    .id_salt("knowledge_list")
                    .max_height(260.0)
                    .show(ui, |ui| {
                        for item in &list.items {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(&item.term).strong().color(p.strong));
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if theme::confirm_delete_button(
                                            ui,
                                            ("knowledge", item.id),
                                            "削除",
                                            "",
                                            true,
                                        ) {
                                            delete = Some(item.id);
                                        }
                                    },
                                );
                            });
                            ui.label(RichText::new(&item.summary).size(crate::theme::caption()).color(p.text))
                                .on_hover_text(format!("登録したときの選択: {}", item.source_text));
                            ui.add_space(4.0);
                        }
                    });
                if let Some(id) = delete {
                    state::delete_knowledge(&self.shared, &ctx, id);
                }
            });
    }

    /// 解説の Markdown。`$…$` の数式は組んで描く。
    fn markdown_with_math(&mut self, ui: &mut egui::Ui, markdown: &str) {
        CommonMarkViewer::new()
            .render_math_fn(Some(&math_view::show))
            .show(
                ui,
                &mut self.markdown_cache,
                &normalize_math_delimiters(markdown),
            );
    }

    /// 解説の本文。スラッシュリーディングの節は専用の表示にする（読み替えられない形なら Markdown のまま）。
    fn explanation_view(&mut self, ui: &mut egui::Ui, p: &Palette, markdown: &str, running: bool) {
        let Some(mut slash) = parse_slash_reading(markdown, running) else {
            self.markdown_with_math(ui, markdown);
            return;
        };
        // 区切った英文と直訳は 1 行ずつの文字なので、数式は読める文字にする
        for chunk in &mut slash.chunks {
            if chunk.en.contains('$') || chunk.ja.contains('$') {
                chunk.en = readable_math(&chunk.en).into_owned();
                chunk.ja = readable_math(&chunk.ja).into_owned();
            }
        }
        let head = format!("{}{SLASH_READING_HEADING}", slash.before);
        ui.push_id("explain-head", |ui| {
            self.markdown_with_math(ui, &head);
        });
        ui.add_space(6.0);
        slash_view::show(ui, p, &slash.chunks);
        ui.add_space(6.0);
        if !slash.after.is_empty() {
            ui.push_id("explain-rest", |ui| {
                self.markdown_with_math(ui, slash.after);
            });
        }
    }

    /// 文法項目のチップと、選んだ項目の詳細。
    fn grammar_chips(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let (tags, received, selected, found, running) = {
            let s = self.shared.borrow();
            (
                s.explain.tags.clone(),
                s.explain.tags_received,
                s.explain.selected_tag,
                s.explain.highlight_found,
                s.explain.phase.is_running(),
            )
        };
        if !received {
            if running {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(
                        RichText::new("文法項目を判定中…")
                            .size(crate::theme::body())
                            .color(p.weak),
                    );
                });
            }
            return;
        }
        if tags.is_empty() {
            return;
        }
        ui.add_space(2.0);
        let mut clicked = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
            for (i, tag) in tags.iter().enumerate() {
                let is_selected = selected == Some(i);
                let button = egui::Button::new(
                    RichText::new(&tag.name)
                        .size(crate::theme::caption())
                        .color(p.accent),
                )
                .fill(p.accent_soft)
                .stroke(if is_selected {
                    egui::Stroke::new(1.5, p.accent)
                } else {
                    egui::Stroke::NONE
                })
                .corner_radius(egui::CornerRadius::same(13));
                if ui
                    .add(button)
                    .on_hover_text("クリックで本文の該当箇所と説明を表示")
                    .clicked()
                {
                    clicked = Some(i);
                }
            }
        });
        if let Some(i) = clicked {
            state::select_tag(&self.shared, i);
        }
        if let Some(tag) = selected.and_then(|i| tags.get(i)) {
            ui.add_space(4.0);
            tag_detail(ui, p, tag, found);
        }
        ui.add_space(4.0);
    }

    // ───────────── 文法項目タブ ─────────────

    fn grammar_tab(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui.ctx());
        let ctx = ui.ctx().clone();
        if self.shared.borrow().features.guided {
            guide_line(
                ui,
                &p,
                "解説した英文に出てきた文法（関係代名詞・分詞構文など）が、多い順に並びます。よく出るものから押さえましょう",
            );
        }
        let (stale, order) = {
            let s = self.shared.borrow();
            (s.grammar_stale, s.grammar_order)
        };
        if stale {
            state::refresh_grammar(&self.shared, &ctx);
        }
        let status = self.shared.borrow().grammar.clone();
        let g = match status {
            GrammarStatus::NotLoaded | GrammarStatus::Loading => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("文法項目を読み込み中…").color(p.weak));
                });
                return;
            }
            GrammarStatus::Error(e) => {
                notice(ui, &p, &format!("文法項目: {e}"));
                return;
            }
            GrammarStatus::Loaded(g) => g,
        };

        let mut new_order = order;
        theme::segmented(
            ui,
            &mut new_order,
            &[
                (GrammarOrder::Category, "カテゴリ順"),
                (GrammarOrder::Frequency, "よく出る順"),
            ],
        );
        // 切り替えの横に並べると、狭い画面で右にはみ出す
        let total: u64 = g.tags.iter().map(|t| t.count).sum();
        ui.label(
            RichText::new(format!("解説した英文での出現 計 {total} 回"))
                .size(crate::theme::caption())
                .color(p.weak),
        );
        if new_order != order {
            self.shared.borrow_mut().grammar_order = new_order;
        }
        ui.add_space(8.0);

        match new_order {
            GrammarOrder::Category => grammar_by_category(ui, &p, &g),
            GrammarOrder::Frequency => grammar_by_frequency(ui, &p, &g),
        }
    }

    // ───────────── 論文タブ（URL・ID で開く・後で読む・PDF。#87 でキーワード検索は論文ライブラリへ） ─────────────

    fn search_tab(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui.ctx());
        let ctx = ui.ctx().clone();
        self.refresh_read_later_if_stale(&ctx);

        let (view, later_count) = {
            let s = self.shared.borrow();
            (s.search_view, s.read_later.items.len())
        };
        let later_label = if later_count > 0 {
            format!("後で読む {later_count}")
        } else {
            "後で読む".to_string()
        };
        crate::paper_qr::received_card(&self.shared, ui, &p);
        if theme::subtle_button(ui, "📷 QR で論文を開く")
            .on_hover_text(
                "別の Yomu の共有（🔗）の「📱 QR で見せる」で出した QR を、カメラで続けて読みます。論文と、送った人のタグ・メモを受け取れます",
            )
            .clicked()
        {
            crate::qr_scan::start_paper(&ctx);
        }
        ui.add_space(6.0);
        let mut new_view = view;
        if theme::segmented(
            ui,
            &mut new_view,
            &[
                (SearchView::Later, later_label.as_str()),
                (SearchView::Pdf, "📄 PDF"),
            ],
        ) {
            let mut s = self.shared.borrow_mut();
            s.search_view = new_view;
            s.read_later.stale = true;
        }
        ui.add_space(8.0);
        if new_view == SearchView::Pdf {
            crate::pdf_view::list_ui(&self.shared, ui, &p);
            return;
        }
        if let Some(e) = self.shared.borrow().read_later.error.clone() {
            notice(ui, &p, &e);
            ui.add_space(6.0);
        }
        self.read_later_list(ui, &p, None);
    }

    fn refresh_read_later_if_stale(&self, ctx: &egui::Context) {
        let stale = self.shared.borrow().read_later.stale;
        if stale {
            state::refresh_read_later(&self.shared, ctx);
        }
    }

    /// 後で読む論文の一覧（後から積んだ順）。`limit` があれば先頭のその件数だけ出す。
    fn read_later_list(&mut self, ui: &mut egui::Ui, p: &Palette, limit: Option<usize>) {
        let ctx = ui.ctx().clone();
        let later = self.shared.borrow().read_later.clone();
        if limit.is_some() {
            theme::section_title(ui, &format!("後で読む（{} 件）", later.items.len()));
            ui.add_space(4.0);
        } else if let Some(e) = &later.load_error {
            notice(ui, p, &format!("後で読む: {e}"));
            if theme::subtle_button(ui, "再試行").clicked() {
                self.shared.borrow_mut().read_later.stale = true;
            }
            ui.add_space(6.0);
        }
        if later.items.is_empty() {
            if later.loaded {
                ui.label(
                    RichText::new(
                        "後で読む論文はありません。論文ライブラリの検索結果の「＋ 後で読む」で、ここに積めます。",
                    )
                    .color(p.weak),
                );
            } else if later.load_error.is_none() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("読み込み中…").color(p.weak));
                });
            }
            return;
        }

        // 文字で探す（#99。ホームの上の数件の表示では出さない）
        let query = if limit.is_none() {
            let q = crate::list_search::field(ui, p, "later", "題名・著者で探す");
            ui.add_space(4.0);
            q
        } else {
            String::new()
        };
        let matching: Vec<_> = later
            .items
            .iter()
            .filter(|i| {
                let authors = i.authors.join(" ");
                paper_reader_shared::listing::matches_query(&[&i.title, &authors, &i.id], &query)
            })
            .collect();
        if limit.is_none() {
            crate::list_search::count_label(ui, p, matching.len(), later.items.len());
            if matching.is_empty() {
                ui.label(
                    RichText::new("条件に合う論文はありません")
                        .size(crate::theme::body())
                        .color(p.weak),
                );
            }
        }
        let current = self.shared.borrow().paper_ref().map(|(id, _)| id);
        let mut action = None;
        for item in matching.into_iter().take(limit.unwrap_or(usize::MAX)) {
            // 表示中の論文の ID には版が付くことがある
            let is_open = current
                .as_deref()
                .is_some_and(|c| is_same_paper(c, &item.id));
            if let Some(a) = read_later_row(ui, p, item, is_open) {
                action = Some((a, item.id.clone()));
            }
            ui.add_space(6.0);
        }
        match action {
            Some((ReadLaterAction::Open, id)) => {
                state::open_paper(&self.shared, &ctx, paper_reader_shared::paper_open_url(&id));
            }
            Some((ReadLaterAction::Remove, id)) => {
                state::remove_read_later(&self.shared, &ctx, id);
            }
            None => {}
        }
    }

    // ───────────── 履歴タブ ─────────────

    /// 見た論文の一覧（最後に開いた順）。`limit` があればその件数だけ出す（使用量や管理の操作は出さない）。
    fn recent_papers(&mut self, ui: &mut egui::Ui, p: &Palette, limit: Option<usize>) {
        let ctx = ui.ctx().clone();
        if self.shared.borrow().papers_stale {
            state::refresh_papers(&self.shared, &ctx);
        }
        let status = self.shared.borrow().papers.clone();
        let resp = match status {
            PapersStatus::NotLoaded | PapersStatus::Loading => {
                if limit.is_none() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new("見た論文を読み込み中…").color(p.weak));
                    });
                }
                return;
            }
            PapersStatus::Error(e) => {
                if limit.is_none() {
                    notice(ui, p, &format!("見た論文: {e}"));
                }
                return;
            }
            PapersStatus::Loaded(r) => r,
        };
        if resp.papers.is_empty() {
            if limit.is_none() {
                ui.label(
                    RichText::new(
                        "まだ論文を開いていません。開いた論文はここに残り、次からはここから開けます。",
                    )
                    .color(p.weak),
                );
            }
            return;
        }

        if limit.is_some() {
            theme::section_title(ui, "最近見た論文");
        } else {
            let c = &resp.cache;
            ui.label(
                RichText::new(format!(
                    "{} 本 · Mac に保存: 本文 {} 本（{}）・図 {} 枚（{}）。保存した本文と図は自動では消しません",
                    resp.papers.len(),
                    c.papers,
                    format_bytes(c.html_bytes),
                    c.assets,
                    format_bytes(c.asset_bytes)
                ))
                .size(crate::theme::caption())
                .color(p.weak),
            );
        }
        ui.add_space(4.0);

        let current = self.shared.borrow().paper_ref().map(|(id, _)| id);
        let mut action = None;
        for paper in resp.papers.iter().take(limit.unwrap_or(usize::MAX)) {
            let is_open = current.as_deref() == Some(paper.id.as_str());
            if let Some(a) = paper_row(ui, p, paper, is_open, limit.is_none()) {
                action = Some(a);
            }
            ui.add_space(6.0);
        }
        match action {
            Some(PaperAction::Open(id)) => {
                state::open_paper(&self.shared, &ctx, paper_reader_shared::paper_open_url(&id));
            }
            Some(PaperAction::Remove { id, purge }) => {
                state::delete_recent_paper(&self.shared, &ctx, id, purge);
            }
            None => {}
        }
    }

    fn history_tab(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui.ctx());
        let ctx = ui.ctx().clone();
        let (scope, has_paper, stale) = {
            let s = self.shared.borrow();
            (s.history_scope, s.paper_ref().is_some(), s.history_stale)
        };
        if stale {
            state::refresh_history(&self.shared, &ctx);
        }

        let mut new_scope = scope;
        ui.horizontal(|ui| {
            theme::segmented(
                ui,
                &mut new_scope,
                &[
                    (HistoryScope::Papers, "見た論文"),
                    (HistoryScope::ThisPaper, "この論文"),
                    (HistoryScope::AllPapers, "すべて"),
                ],
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::subtle_button(ui, "↻ 更新").clicked() {
                    let mut s = self.shared.borrow_mut();
                    s.history_stale = true;
                    s.papers_stale = true;
                }
            });
        });
        if new_scope != scope {
            let mut s = self.shared.borrow_mut();
            s.history_scope = new_scope;
            s.history_stale = true;
        }
        ui.add_space(8.0);
        if new_scope == HistoryScope::Papers {
            self.recent_papers(ui, &p, None);
            return;
        }

        let status = self.shared.borrow().history.clone();
        let entries = match status {
            HistoryStatus::NotLoaded | HistoryStatus::Loading => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("履歴を読み込み中…").color(p.weak));
                });
                return;
            }
            HistoryStatus::Error(e) => {
                notice(ui, &p, &format!("履歴: {e}"));
                return;
            }
            HistoryStatus::Loaded(entries) => entries,
        };
        if entries.is_empty() {
            ui.label(
                RichText::new(match (scope, has_paper) {
                    (HistoryScope::ThisPaper, false) => {
                        "論文を開くと、その論文で調べた単語と解説した文がここに並びます。"
                    }
                    _ => "まだ履歴はありません。単語を選ぶか、英文を解説するとここに残ります。",
                })
                .color(p.weak),
            );
            return;
        }

        let current = self.shared.borrow().paper_ref().map(|(id, _)| id);
        let mut action = None;
        let mut last_paper: Option<&str> = None;
        for entry in &entries {
            if scope == HistoryScope::AllPapers && last_paper != Some(entry.paper_id.as_str()) {
                last_paper = Some(&entry.paper_id);
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(&entry.paper_title).strong().color(p.strong));
                    if current.as_deref() != Some(entry.paper_id.as_str())
                        && ui
                            .link(RichText::new("開く →").size(crate::theme::caption()))
                            .on_hover_text(format!("arXiv:{} を開きます", entry.paper_id))
                            .clicked()
                    {
                        action = Some(HistoryAction::OpenPaper(entry.paper_id.clone()));
                    }
                });
                ui.add_space(2.0);
            }
            if let Some(a) = history_row(ui, &p, entry) {
                action = Some(a);
            }
            ui.add_space(6.0);
        }

        match action {
            Some(HistoryAction::Show(entry)) => {
                state::show_history_entry(&self.shared, &ctx, &entry)
            }
            Some(HistoryAction::Delete(id)) => state::delete_history_entry(&self.shared, &ctx, id),
            Some(HistoryAction::OpenPaper(id)) => {
                state::open_paper(&self.shared, &ctx, paper_reader_shared::paper_open_url(&id));
            }
            None => {}
        }
    }
}

impl eframe::App for PaperReaderApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // 解説ペインにフォーカスがあるときのショートカット（論文ペイン側は dom::watch_shortcuts）
        let ctx = ui.ctx().clone();
        // PC 用 ⇄ スマホ用（画面幅で決まる）が変わったら、文字の大きさや押せる範囲を切り替える
        let mobile = dom::is_mobile();
        if self.mobile != Some(mobile) {
            self.mobile = Some(mobile);
            theme::set_mobile(&ctx, mobile);
        }
        // スマホでシートを「少し」にしているとき、見出しのメニュー（共有・付箋・道すじ）を開くと
        // canvas の高さが足りずに下が切れるので、シートを半分まで上げる（#75）
        if mobile && dom::sheet() == dom::Sheet::Peek && egui::Popup::is_any_open(&ctx) {
            dom::raise_sheet(dom::Sheet::Half);
            ctx.request_repaint();
        }
        // 選んでいるあいだは「少し」のシートを、見出しの下に和訳などの帯が入る高さにする（#77）
        dom::set_peek_selected(mobile && self.shared.borrow().selection.is_some());
        // スマホで文字を入力するときは、キーボードに隠れないようシートを全体まで上げる
        if mobile && ctx.egui_wants_keyboard_input() {
            dom::raise_sheet(dom::Sheet::Full);
        }
        let feedback_open = self.shared.borrow().feedback.open;
        if !feedback_open && !self.settings_open && !ctx.egui_wants_keyboard_input() {
            let (explain, clear) = ctx.input(|i| {
                (
                    i.key_pressed(egui::Key::E) && i.modifiers.is_none(),
                    i.key_pressed(egui::Key::Escape),
                )
            });
            if explain {
                state::on_shortcut(&self.shared, &ctx, dom::Shortcut::Explain);
            } else if clear {
                state::on_shortcut(&self.shared, &ctx, dom::Shortcut::ClearSelection);
            }
        }

        self.sync_recent_bar();
        let requested = self.shared.borrow_mut().requested_theme.take();
        if let Some(theme) = requested {
            self.theme = theme;
            dom::apply_theme(theme);
            set_theme(&ctx, theme);
        }
        let p = theme::palette(&ctx);
        self.placed_inputs.clear();
        // ログインしていなければ、ログイン（初期設定）の画面だけを出す
        crate::account_view::watch_auth_lost(&self.account);
        // ブラウザーの AI エージェント向けのツール（WebMCP。#111）: ログインしているあいだだけ登録する
        crate::webmcp::sync(&ctx, self.account.borrow().logged_in());
        // どの画面にも出す報告のボタン（機能が有効で、ログインしていて、報告・Issue 実装の画面を開いていないとき）
        let feedback_on = self.feedback_enabled();
        // スマホは見出しの 💬 から開く（浮かぶボタンは解説のシートの中身に重なるので出さない）
        crate::feedback_fab::sync_fab(&ctx, feedback_on && !feedback_open && !mobile);
        if feedback_on && crate::feedback_fab::take_tap() {
            // 設定などを開いていたら閉じてから報告の画面を開く
            self.close_settings(false);
            state::request_feedback(&self.shared, &ctx);
        }
        if !self.account.borrow().logged_in() {
            self.close_settings(false);
            if mobile && dom::sheet() != dom::Sheet::Full {
                dom::raise_sheet(dom::Sheet::Full);
            }
            egui::CentralPanel::default_margins()
                .frame(
                    egui::Frame::new()
                        .fill(p.bg)
                        .inner_margin(Margin::symmetric(16, 14)),
                )
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            crate::account_view::login_screen(&self.account, ui, &p);
                        });
                });
            crate::search_input::hide_unplaced(&self.placed_inputs);
            return;
        }
        // 機能のオン・オフと優先順はアカウントごとなので、ログインしてから読む
        state::ensure_features(&self.shared, &ctx);
        state::open_pending_share(&self.shared, &ctx);
        if !self.started {
            // 共有リンクで論文を開き始めていたら、論文ライブラリは出さない
            self.started = true;
            crate::library_view::open_on_start(&self.shared, &ctx);
        }
        {
            // 英語の機能をオフにしたら、英語のタブ（文法項目・単語帳）は出さない
            let mut s = self.shared.borrow_mut();
            if !s.features.english && s.tab.needs_english() {
                s.tab = Tab::Explain;
            }
        }
        let library_open = self.shared.borrow().library.open;

        // PC のアプリ全体の操作（リボン）と見出しは、画面の枠（DOM。app_chrome.rs）に出す
        self.chrome_frame(&ctx);
        if library_open {
            if !feedback_open
                && !self.settings_open
                && !ctx.egui_wants_keyboard_input()
                && !egui::Popup::is_any_open(&ctx)
                && ctx.input(|i| i.key_pressed(egui::Key::Escape))
            {
                crate::library_view::close(&self.shared, &ctx);
            }
            egui::CentralPanel::default_margins()
                .frame(egui::Frame::new().fill(p.bg).inner_margin(if mobile {
                    Margin::symmetric(14, 10)
                } else {
                    Margin::symmetric(24, 16)
                }))
                .show(ui, |ui| self.library_page(ui));
        }
        if !library_open {
            egui::CentralPanel::default_margins()
                .frame(egui::Frame::new().fill(p.bg).inner_margin(if mobile {
                    // つまみの下から始まるので上は詰める
                    Margin {
                        left: 14,
                        right: 14,
                        top: 2,
                        bottom: 8,
                    }
                } else {
                    Margin::symmetric(16, 14)
                }))
                .show(ui, |ui| {
                    let (tab, has_paper, selected) = {
                        let s = self.shared.borrow();
                        (
                            s.tab,
                            s.paper_ref().is_some(),
                            s.selection.as_ref().map(|sel| sel.mode),
                        )
                    };
                    // スマホの見出し（アイコンの行）は、シートの高さや選択に関係なくいつも一番上に出す（#77）。
                    // いつも同じ順で最初に描くので、見出しのボタン（メニュー）の ID もシートの状態で変わらない
                    if mobile {
                        self.header(ui);
                        ui.add_space(4.0);
                    }
                    // シートが「少し」のときは、見出しの下に選んだものの小さな表示だけを出す
                    // （単語は和訳、英文は「解説する」。選んでいるあいだはシートを少し高くする）。
                    // タブの中身は見えないので、タブはシートを上げたときに出す
                    if mobile && dom::sheet() == dom::Sheet::Peek && !dom::keyboard_open() {
                        if let Some(mode) = selected {
                            // 英語の機能がオフなら辞書は引かないので、単語も「解説する」の表示にする
                            if mode == Mode::Word && self.shared.borrow().features.english {
                                self.word_strip(ui, &p);
                            } else {
                                self.sentence_strip(ui, &p);
                            }
                        }
                        return;
                    }
                    // キーボードが出ているあいだは、下のタブを隠して入力欄と会話を広く見せる
                    if mobile && !dom::keyboard_open() {
                        egui::Panel::bottom("bottom-tabs")
                            .show_separator_line(false)
                            .frame(egui::Frame::new().fill(p.bg).inner_margin(Margin {
                                top: 2,
                                ..Margin::ZERO
                            }))
                            .show(ui, |ui| self.bottom_tabs(ui));
                        ui.add_space(4.0);
                    }
                    // 論文を読んでいる間は入力欄を隠す（読むモード）。「検索」タブで出す（検索モード）
                    if show_input_bar(has_paper, tab) {
                        self.input_bar(ui);
                    }
                    self.paper_card(ui);
                    if !mobile {
                        ui.add_space(12.0);
                        self.tabs(ui);
                        ui.add_space(10.0);
                    } else if show_input_bar(has_paper, tab) {
                        ui.add_space(8.0);
                    }
                    let (tab, chatting) = {
                        let s = self.shared.borrow();
                        (s.tab, s.selection.is_some() && s.explain.chat.open)
                    };
                    if tab == Tab::Explain && chatting {
                        // チャットのアプリと同じく、質問欄は会話の下端に置く
                        // （スマホでキーボードが出たら、dom.rs がレイアウトを見えている高さに縮める）
                        egui::Panel::bottom("chat-bar")
                            .show_separator_line(false)
                            .frame(egui::Frame::new().fill(p.bg).inner_margin(Margin {
                                top: 8,
                                bottom: if mobile { 6 } else { 0 },
                                ..Margin::ZERO
                            }))
                            .show(ui, |ui| self.chat_bar(ui));
                    }
                    egui::ScrollArea::vertical()
                        .id_salt(tab_salt(tab))
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            match tab {
                                Tab::Explain => self.explain_tab(ui),
                                Tab::Search => self.search_tab(ui),
                                Tab::History => self.history_tab(ui),
                                Tab::Grammar => self.grammar_tab(ui),
                                Tab::Words => crate::words_view::words_tab(&self.shared, ui),
                            }
                            ui.add_space(16.0);
                        });
                });
        }

        crate::search_input::hide_unplaced(&self.placed_inputs);

        if feedback_open {
            // コマンドパレットなどから開いたときは、設定を閉じる
            self.close_settings(false);
            self.feedback_modal(&ctx);
        } else if self.settings_open {
            self.settings_modal(&ctx);
        } else if self.store_warning_shown() {
            crate::words_view::store_warning_modal(&self.shared, &ctx);
        } else {
            self.header_popup(&ctx);
        }
        crate::paper_qr::show(&ctx, &p);
        crate::publish_dialog::show(&self.shared, &ctx, &p);
        // QR で読んだ論文: 論文の QR（#96）は「論文」タブのカードに、論文のリンクの QR はそのまま開く
        match crate::qr_scan::take_paper() {
            Some(crate::qr_scan::ScannedPaper::Packet(packet)) => {
                crate::paper_qr::receive(packet);
                state::show_tab(&self.shared, Tab::Search);
            }
            Some(crate::qr_scan::ScannedPaper::Link(target)) => {
                state::open_share_target(&self.shared, &ctx, target);
            }
            None => {}
        }
        toast(&self.shared, &ctx, &p);
    }
}

/// 補助輪モードの 1 行の案内（その画面で何ができるか）。
pub fn guide_line(ui: &mut egui::Ui, p: &Palette, text: &str) {
    egui::Frame::new()
        .fill(p.accent_soft)
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(format!("🔰 {text}"))
                    .size(crate::theme::body())
                    .color(p.text),
            );
        });
    ui.add_space(6.0);
}

/// 論文ライブラリの中で、アプリ本体が描くもの（検索欄の重ね置き・後で読む）。
struct LibraryHost<'a> {
    app: &'a mut PaperReaderApp,
    p: Palette,
}

impl crate::library_view::PageHost for LibraryHost<'_> {
    fn overlay(&mut self, ui: &mut egui::Ui, rect: egui::Rect, text: &str, hint: &str) -> bool {
        let p = self.p;
        self.app
            .overlay_input(ui, &p, Field::Library, rect, text, hint)
    }

    fn read_later(&mut self, ui: &mut egui::Ui) {
        let p = self.p;
        let ctx = ui.ctx().clone();
        self.app.refresh_read_later_if_stale(&ctx);
        if let Some(e) = self.app.shared.borrow().read_later.error.clone() {
            notice(ui, &p, &e);
            ui.add_space(6.0);
        }
        self.app.read_later_list(ui, &p, None);
    }

    fn is_admin(&self) -> bool {
        self.app.account.borrow().is_admin()
    }

    fn feedback_button(&mut self, ui: &mut egui::Ui) {
        if self.app.feedback_enabled() {
            feedback_button(ui, &self.app.shared);
        }
    }
}

/// スマホの見出しの 💬（不具合・要望を書く）。
fn feedback_button(ui: &mut egui::Ui, shared: &SharedRef) {
    if theme::subtle_button(ui, "💬")
        .on_hover_text("不具合・要望を書く（Issue にします）")
        .clicked()
    {
        state::request_feedback(shared, ui.ctx());
    }
}

/// 画面の下に、操作の失敗などを数秒だけ出す（`state::toast` で出す）。
fn toast(shared: &SharedRef, ctx: &egui::Context, p: &theme::Palette) {
    let now = ctx.input(|i| i.time);
    let msg = {
        let mut s = shared.borrow_mut();
        let Some(t) = s.toast.as_mut() else {
            return;
        };
        let until = *t.until.get_or_insert(now + 6.0);
        if now > until {
            s.toast = None;
            return;
        }
        t.clone()
    };
    egui::Area::new(egui::Id::unique("toast"))
        .anchor(egui::Align2::CENTER_BOTTOM, egui::vec2(0.0, -24.0))
        .order(egui::Order::Foreground)
        .interactable(true)
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(if msg.error { p.error_soft } else { p.card })
                .stroke(egui::Stroke::new(
                    1.0,
                    if msg.error { p.error } else { p.card_stroke },
                ))
                .corner_radius(egui::CornerRadius::same(10))
                .inner_margin(Margin::symmetric(14, 10))
                .show(ui, |ui| {
                    ui.set_max_width(520.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(&msg.text)
                                .size(crate::theme::body())
                                .color(if msg.error { p.error } else { p.text }),
                        );
                        if ui.small_button("✕").on_hover_text("閉じる").clicked() {
                            shared.borrow_mut().toast = None;
                        }
                    });
                });
        });
    ctx.request_repaint_after(std::time::Duration::from_millis(500));
}

impl PaperReaderApp {
    /// 画面の上寄せに出すモーダル。中身は収まらなければスクロールする。
    /// `header`（題名と閉じるボタン）はスクロールの外に置く（スクロールバーが ✕ に重なって押せなくならないように）。
    /// `layout` は中身が変わったかを調べるための値。
    fn app_modal(
        &mut self,
        ctx: &egui::Context,
        name: &'static str,
        layout: u64,
        size: &mut ModalSize,
        header: fn(&mut Self, &mut egui::Ui, &Palette),
        body: fn(&mut Self, &mut egui::Ui, &Palette),
    ) -> egui::ModalResponse<f32> {
        let p = theme::palette(ctx);
        // 枠の内側の幅（左右の余白 18 + 画面端からの 16 を引く）
        let mobile = self.is_mobile();
        let edge = if mobile { 8.0 } else { 16.0 };
        let width = (ctx.content_rect().width() - edge * 2.0 - 36.0).clamp(200.0, size.max_width);
        let id = egui::Id::unique(name);
        // 中央に置くと下半分しか使えず切れるので、上寄せにする
        let top = if mobile { 8.0 } else { 24.0 };
        let max_h = (ctx.content_rect().height() - top * 2.0 - 36.0).max(160.0);
        // Area は前の描画の大きさを中身の上限にするので、段階などが変わったら測り直す
        let layout = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            (layout, width as u32, max_h as u32).hash(&mut h);
            h.finish()
        };
        // 入力欄にフォーカスがあるあいだは測り直さない。測り直しの描画では中身が操作できない状態で描かれ、
        // egui がフォーカスを外すため（スマホではキーボードが閉じ、見えている高さが戻ってまた測り直す、を繰り返す）。
        // 測り直しは入力が終わってから行う（size.layout を古いままにしておく）
        let typing = ctx.memory(|m| m.focused().is_some());
        if layout != size.layout && !typing {
            size.layout = layout;
            size.resize_frames = 3;
        }
        let resize = size.resize_frames > 0;
        if resize {
            size.resize_frames -= 1;
            ctx.request_repaint();
        }
        let area = egui::Modal::default_area(id)
            .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, top))
            .default_size(egui::vec2(width + 36.0, max_h + 36.0))
            .sizing_pass(resize);
        // Modal の背景の暗幕は Area の範囲でしか塗られないので、画面全体を下の層で暗くする
        ctx.layer_painter(egui::LayerId::new(egui::Order::Middle, id.with("backdrop")))
            .rect_filled(
                ctx.content_rect(),
                0.0,
                egui::Color32::from_black_alpha(110),
            );
        let content_h = size.content_h;
        let resp = egui::Modal::new(id)
            .area(area)
            .backdrop_color(egui::Color32::TRANSPARENT)
            .frame(
                egui::Frame::new()
                    .fill(p.card)
                    .stroke(egui::Stroke::new(1.0, p.card_stroke))
                    .corner_radius(egui::CornerRadius::same(14))
                    .inner_margin(Margin::same(18)),
            )
            .show(ctx, |ui| {
                ui.set_width(width);
                let header_top = ui.cursor().top();
                header(self, ui, &p);
                let header_h = ui.cursor().top() - header_top;
                // 中身の高さ（前の描画で測ったもの）に合わせ、画面に収まらなければスクロールする
                let h = content_h.clamp(120.0, (max_h - header_h).max(120.0));
                egui::ScrollArea::vertical()
                    .min_scrolled_height(h)
                    .max_height(h)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        body(self, ui, &p);
                        ui.min_rect().height()
                    })
                    .inner
            });
        // 中身の高さは表示した描画でだけ測る（測り直しの描画では値がずれる）。変わったら測り直す
        let measured = resp.inner.ceil();
        if !resize && (measured - size.content_h).abs() > 1.0 {
            size.content_h = measured;
            // 入力中（本文が伸びたときなど）は高さだけ合わせ、測り直しの描画はしない（フォーカスを保つ）
            if !typing {
                size.resize_frames = 1;
            }
            ctx.request_repaint();
        }
        resp
    }

    /// 不具合・要望を書く画面（モーダル）。
    fn feedback_modal(&mut self, ctx: &egui::Context) {
        let layout = {
            use std::hash::{Hash, Hasher};
            let s = self.shared.borrow();
            let f = &s.feedback;
            let mut h = std::collections::hash_map::DefaultHasher::new();
            std::mem::discriminant(&f.stage).hash(&mut h);
            f.error.is_some().hash(&mut h);
            f.meta.as_ref().map(|m| m.can_issue).hash(&mut h);
            let issues = &f.issues;
            (issues.items.len(), issues.loading, issues.error.is_some()).hash(&mut h);
            (issues.filter, issues.has_next).hash(&mut h);
            h.finish()
        };
        let mut size = std::mem::take(&mut self.feedback_size);
        let resp = self.app_modal(
            ctx,
            "feedback_modal",
            layout,
            &mut size,
            Self::feedback_header,
            Self::feedback_body,
        );
        self.feedback_size = size;
        let busy = matches!(
            self.shared.borrow().feedback.stage,
            FeedbackStage::Labeling | FeedbackStage::Sending
        );
        // 背景のクリックでは閉じない（書きかけを失わないように）。Esc・✕・「閉じる」で閉じる
        let esc = resp.is_top_modal && ctx.input(|i| i.key_pressed(egui::Key::Escape));
        if esc && !busy {
            self.shared.borrow_mut().feedback.open = false;
        }
    }

    fn feedback_header(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let busy = matches!(
            self.shared.borrow().feedback.stage,
            FeedbackStage::Labeling | FeedbackStage::Sending
        );
        if theme::modal_header(
            ui,
            p,
            "不具合・要望を書く",
            !busy,
            "閉じる（書いた内容は残ります）",
        ) {
            self.shared.borrow_mut().feedback.open = false;
        }
    }

    fn feedback_body(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        let meta = self.shared.borrow().feedback.meta.clone();
        let no_tracker = meta
            .as_ref()
            .is_some_and(|m| m.tracker.is_none() && !m.store_db);
        if no_tracker {
            // 送れない理由は、小さな灰色の文ではなく注意の帯で先に伝える
            theme::notice(ui, &issue_destination(meta.as_ref()));
        } else {
            ui.label(
                RichText::new(issue_destination(meta.as_ref()))
                    .size(crate::theme::caption())
                    .color(p.weak),
            );
        }
        ui.add_space(6.0);

        let stage = self.shared.borrow().feedback.stage.clone();
        match stage {
            FeedbackStage::Edit => self.feedback_edit(ui, p, &ctx),
            FeedbackStage::Labeling => {
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(
                        RichText::new("AI がラベル（種類・機能の場所）とタイトルを付けています…")
                            .color(p.weak),
                    );
                });
                ui.add_space(12.0);
            }
            FeedbackStage::Review(preview) => {
                self.feedback_review(ui, p, &ctx, &preview, meta.as_ref())
            }
            FeedbackStage::Sending => {
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("Issue を作っています…").color(p.weak));
                });
                ui.add_space(12.0);
            }
            FeedbackStage::Done(created) => self.feedback_done(ui, p, &created),
        }

        if let Some(e) = self.shared.borrow().feedback.error.clone() {
            ui.add_space(6.0);
            notice(ui, p, &e);
        }

        if meta.as_ref().is_some_and(|m| m.tracker.is_some()) {
            ui.add_space(10.0);
            ui.separator();
            crate::issue_list_view::issue_list(&self.shared, ui, p, &ctx);
        }
        // DB に保存した Issue と、QR での書き出し・取り込み（#80）
        ui.add_space(10.0);
        ui.separator();
        let admin = self.account.borrow().is_admin();
        crate::issue_qr_view::section(ui, p, meta.as_ref(), admin);
    }

    fn feedback_edit(&mut self, ui: &mut egui::Ui, p: &Palette, ctx: &egui::Context) {
        // スマホは高さが足りず、下の「確認 →」が隠れるので内容の欄を低くする（書くと伸びる）
        let body_rows = if self.is_mobile() { 4 } else { 7 };
        let mut s = self.shared.borrow_mut();
        let f = &mut s.feedback;
        ui.label(
            RichText::new("タイトル（空欄なら AI が付けます）")
                .size(crate::theme::caption())
                .color(p.weak),
        );
        ui.add(
            egui::TextEdit::singleline(&mut f.title)
                .hint_text("例: iPhone で英文を選択できない")
                .char_limit(MAX_FEEDBACK_TITLE_CHARS)
                .desired_width(f32::INFINITY)
                .margin(Margin::symmetric(8, 6)),
        );
        ui.add_space(4.0);
        ui.label(
            RichText::new("内容")
                .size(crate::theme::caption())
                .color(p.weak),
        );
        ui.add(
            egui::TextEdit::multiline(&mut f.body)
                .hint_text(
                    "何が起きたか、どうしてほしいかを書いてください。\n\
                     不具合なら「操作の手順」「期待した動き」「実際の動き」があると助かります。",
                )
                .char_limit(MAX_FEEDBACK_BODY_CHARS)
                .desired_rows(body_rows)
                .desired_width(f32::INFINITY)
                .margin(Margin::symmetric(8, 6)),
        );
        ui.label(
            RichText::new(format!(
                "{} / {MAX_FEEDBACK_BODY_CHARS} 文字",
                f.body.chars().count()
            ))
            .size(crate::theme::caption())
            .color(p.weak),
        );
        ui.checkbox(
            &mut f.include_context,
            "状況を添付する（開いている論文・選択中のテキスト・ブラウザの種類）",
        );
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("AI 補完")
                    .size(crate::theme::caption())
                    .color(p.weak),
            );
            theme::segmented(
                ui,
                &mut f.rewrite,
                &[(true, "文章も整える"), (false, "ラベルだけ")],
            );
        });
        ui.label(
            RichText::new(if f.rewrite {
                "誤字や言い回しを直し、伝わりやすい文章にします。確認画面で元の文章にも戻せます"
            } else {
                "書いた文章はそのままで、ラベルとタイトルだけを付けます"
            })
            .size(crate::theme::caption())
            .color(p.weak),
        );
        ui.add_space(8.0);
        let can_go = !f.body.trim().is_empty();
        let go_label = if f.rewrite {
            "AI で整えて確認 →"
        } else {
            "AI でラベルを付けて確認 →"
        };
        drop(s);
        ui.horizontal(|ui| {
            if theme::primary_button(ui, go_label, can_go)
                .on_disabled_hover_text("本文を書くと押せます")
                .clicked()
            {
                state::preview_feedback(&self.shared, ctx);
            }
            if theme::subtle_button(ui, "閉じる").clicked() {
                self.shared.borrow_mut().feedback.open = false;
            }
        });
        if !can_go {
            // 押せない理由をボタンのすぐ下に出す（離れた所の説明では気づきにくい）
            ui.label(
                RichText::new("本文を書くと押せます")
                    .size(crate::theme::caption())
                    .color(p.weak),
            );
        }
    }

    fn feedback_review(
        &mut self,
        ui: &mut egui::Ui,
        p: &Palette,
        ctx: &egui::Context,
        preview: &paper_reader_shared::FeedbackPreview,
        meta: Option<&FeedbackMeta>,
    ) {
        let all_labels: Vec<FeedbackLabel> = meta.map(|m| m.labels.clone()).unwrap_or_default();
        {
            let mut s = self.shared.borrow_mut();
            let f = &mut s.feedback;
            ui.label(
                RichText::new("タイトル")
                    .size(crate::theme::caption())
                    .color(p.weak),
            );
            ui.add(
                egui::TextEdit::singleline(&mut f.title)
                    .char_limit(MAX_FEEDBACK_TITLE_CHARS)
                    .desired_width(f32::INFINITY)
                    .margin(Margin::symmetric(8, 6)),
            );
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("ラベル")
                        .size(crate::theme::caption())
                        .color(p.weak),
                );
                if preview.llm_labeled {
                    ui.label(
                        RichText::new("AI が選びました。押すと付け外しできます")
                            .size(crate::theme::caption())
                            .color(p.weak),
                    );
                } else {
                    ui.label(
                        RichText::new("AI がラベルを付けられませんでした（手で選べます）")
                            .size(crate::theme::caption())
                            .color(p.error),
                    );
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(5.0, 5.0);
                // 種類・場所のラベルと、いま付いている自動ラベル（needs-triage）
                let shown: Vec<&FeedbackLabel> = all_labels
                    .iter()
                    .filter(|l| l.kind != "meta" || f.labels.contains(&l.name))
                    .collect();
                for l in shown {
                    let on = f.labels.contains(&l.name);
                    let (fg, bg) = if on {
                        (p.on_accent, p.accent)
                    } else {
                        (p.weak, p.card_stroke)
                    };
                    let resp = ui
                        .add(
                            egui::Button::new(
                                RichText::new(&l.name)
                                    .size(crate::theme::caption())
                                    .color(fg),
                            )
                            .fill(bg)
                            .corner_radius(egui::CornerRadius::same(11)),
                        )
                        .on_hover_text(&l.description);
                    if resp.clicked() {
                        if on {
                            f.labels.retain(|x| x != &l.name);
                        } else {
                            f.labels.push(l.name.clone());
                        }
                    }
                }
            });
        }
        ui.add_space(8.0);
        let use_original = {
            let mut s = self.shared.borrow_mut();
            let f = &mut s.feedback;
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("保存する本文")
                        .size(crate::theme::caption())
                        .color(p.weak),
                );
                if preview.rewritten {
                    let mut original = f.use_original;
                    if theme::segmented(
                        ui,
                        &mut original,
                        &[(false, "AI が整えた文章"), (true, "元の文章")],
                    ) {
                        f.use_original = original;
                        f.body = if original {
                            f.original_body.clone()
                        } else {
                            preview.body.clone()
                        };
                    }
                } else if f.rewrite && preview.llm_labeled {
                    ui.label(
                        RichText::new(
                            "文章は書いたままです（AI が直すところは無いと判断しました）",
                        )
                        .size(crate::theme::caption())
                        .color(p.weak),
                    );
                }
            });
            preview.rewritten && f.use_original
        };
        let saved_body = if use_original {
            &preview.original_saved_body
        } else {
            &preview.saved_body
        };
        egui::Frame::new()
            .fill(p.bg)
            .corner_radius(egui::CornerRadius::same(8))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::ScrollArea::vertical()
                    .id_salt("feedback_preview_body")
                    .max_height(220.0)
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(saved_body)
                                .monospace()
                                .size(crate::theme::caption())
                                .color(p.text),
                        );
                    });
            });
        ui.add_space(8.0);
        let can_issue = meta.is_some_and(|m| m.can_issue);
        if !can_issue {
            theme::notice(ui, &cannot_issue_reason(meta));
        }
        ui.horizontal(|ui| {
            let title_ok = !self.shared.borrow().feedback.title.trim().is_empty();
            let label = if meta.is_some_and(|m| m.store_db) {
                "このサーバーに保存する".to_string()
            } else {
                meta.and_then(|m| m.tracker.as_ref())
                    .map_or("Issue を作る".to_string(), |t| {
                        format!("{} に Issue を作る", t.provider.label())
                    })
            };
            if theme::primary_button(ui, &label, title_ok && can_issue).clicked() {
                state::submit_feedback(&self.shared, ctx);
            }
            if theme::subtle_button(ui, "← 戻って直す").clicked() {
                self.shared.borrow_mut().feedback.stage = FeedbackStage::Edit;
            }
        });
    }

    fn feedback_done(&mut self, ui: &mut egui::Ui, p: &Palette, created: &IssueCreated) {
        ui.add_space(6.0);
        theme::card(ui, |ui| {
            // URL が無いのは、このサーバーの DB に保存したとき（#80）
            let head = if created.url.is_empty() {
                format!("Issue #{} をこのサーバーに保存しました", created.number)
            } else {
                format!("Issue #{} を作りました", created.number)
            };
            ui.label(
                RichText::new(head)
                    .size(crate::theme::title())
                    .strong()
                    .color(p.ok),
            );
            if created.url.is_empty() {
                ui.label(
                    RichText::new("下の「このサーバーに保存した Issue」から QR で書き出せます")
                        .size(crate::theme::caption())
                        .color(p.weak),
                );
            } else {
                ui.hyperlink_to(
                    RichText::new(format!("Issue #{} を開く ↗", created.number))
                        .size(crate::theme::body()),
                    &created.url,
                );
            }
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if theme::primary_button(ui, "もう 1 件書く", true).clicked() {
                self.shared.borrow_mut().feedback.stage = FeedbackStage::Edit;
            }
            if theme::subtle_button(ui, "閉じる").clicked() {
                let mut s = self.shared.borrow_mut();
                s.feedback.open = false;
                s.feedback.stage = FeedbackStage::Edit;
            }
        });
    }
}

/// 💬 の画面の頭に出す、送り先の説明。
fn issue_destination(meta: Option<&FeedbackMeta>) -> String {
    if meta.is_some_and(|m| m.store_db) {
        return "このサーバーの DB に保存します（送り先には送りません）。保存した Issue は下の一覧から QR で書き出し、\
                別の Yomu サーバーで取り込んで GitHub・GitLab に送れます。"
            .into();
    }
    match meta.and_then(|m| m.tracker.as_ref()) {
        Some(t) => format!(
            "{} の Issue にします（送り先: {}）。あなたが登録した {} のアカウントで作ります。\
             公開リポジトリなら本文が公開されます。",
            t.provider.label(),
            t.repo_url(),
            t.provider.label()
        ),
        None if meta.is_some() => {
            "Issue の送り先が設定されていません（Webアプリのアドミンが ⚙ で設定します）。".into()
        }
        None => "Issue の送り先を確かめています…".into(),
    }
}

/// Issue を作れないわけ（確認画面で、送るボタンの上に出す）。
fn cannot_issue_reason(meta: Option<&FeedbackMeta>) -> String {
    match meta.and_then(|m| m.tracker.as_ref()) {
        Some(t) => format!(
            "Issue を作るには、⚙ のアカウントで自分の {} のアカウントを登録してください",
            t.provider.label()
        ),
        None => {
            "Issue の送り先が設定されていないので送れません（Webアプリのアドミンが ⚙ で設定します）"
                .into()
        }
    }
}

/// 論文の URL・検索の入力欄を出すか。論文を開く前と「検索」タブでだけ出し、
/// 論文を読んでいる間（ほかのタブ）は隠して本文と解説に場所を使う。
fn show_input_bar(has_paper: bool, tab: Tab) -> bool {
    !has_paper || tab == Tab::Search
}

fn tab_salt(tab: Tab) -> &'static str {
    match tab {
        Tab::Explain => "explain_scroll",
        Tab::Search => "search_scroll",
        Tab::History => "history_scroll",
        Tab::Grammar => "grammar_scroll",
        Tab::Words => "words_scroll",
    }
}

/// ロゴ（アクセント色の角丸に「読」）。
fn logo(ui: &mut egui::Ui, p: &Palette) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(26.0, 26.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 7.0, p.accent);
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        "読",
        theme::body_font(crate::theme::body()),
        p.on_accent,
    );
}

/// エラーなどのお知らせ（赤みのある帯）。
pub(crate) fn notice(ui: &mut egui::Ui, p: &Palette, text: &str) {
    egui::Frame::new()
        .fill(p.error_soft)
        .corner_radius(egui::CornerRadius::same(10))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(text).color(p.error));
        });
}

/// 選んだ内容を画面に出す形（数式の LaTeX は読める文字にする）。
fn shown_selection(text: &str, mode: Mode) -> Cow<'_, str> {
    match mode {
        Mode::Word => Cow::Borrowed(text),
        Mode::Sentence => readable_math(text),
        Mode::Formula => Cow::Owned(tex_to_text(text)),
    }
}

/// 選択の種類の札。
/// 学術的な解説の説明（切り替えとボタンのヒント）。
const ACADEMIC_HINT: &str = "概念・背景・論文の中での位置づけを解説します";

fn mode_chip(ui: &mut egui::Ui, p: &Palette, mode: Mode) {
    match mode {
        Mode::Word => theme::chip(ui, "単語", p.word, p.word_soft),
        Mode::Sentence => theme::chip(ui, "英文", p.sentence, p.sentence_soft),
        Mode::Formula => theme::chip(ui, "数式", p.accent, p.accent_soft),
    };
}

/// 選択前の案内。
fn empty_explain(
    ui: &mut egui::Ui,
    p: &Palette,
    has_paper: bool,
    mobile: bool,
    features: &paper_reader_shared::FeatureSettings,
) {
    theme::card(ui, |ui| {
        ui.add_space(4.0);
        if has_paper && features.guided && features.english {
            // 補助輪モード: まず 1 つだけ、いちばん簡単な操作を大きく案内する
            egui::Frame::new()
                .fill(p.accent_soft)
                .corner_radius(egui::CornerRadius::same(8))
                .inner_margin(Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(
                        RichText::new("🔰 まずはここから")
                            .size(crate::theme::body())
                            .strong()
                            .color(p.accent),
                    );
                    ui.label(
                        RichText::new(if mobile {
                            "分からない英単語を長押ししてみましょう。意味がすぐ出ます"
                        } else {
                            "分からない英単語をダブルクリックしてみましょう。意味がすぐ出ます"
                        })
                        .size(crate::theme::body())
                        .strong()
                        .color(p.strong),
                    );
                    ui.label(
                        RichText::new(if mobile {
                            "慣れたら、つまみで英文 1 文に広げると、和訳と文の構造（主語・動詞など）を解説します"
                        } else {
                            "慣れたら、英文 1 文をドラッグで選ぶと、和訳と文の構造（主語・動詞など）を解説します"
                        })
                        .size(crate::theme::body())
                        .color(p.text),
                    );
                });
            ui.add_space(8.0);
        }
        if has_paper {
            ui.label(
                RichText::new("テキストを選んで読み解く")
                    .size(crate::theme::title())
                    .strong()
                    .color(p.strong),
            );
        } else {
            ui.label(
                RichText::new("まずは論文を開きましょう")
                    .size(crate::theme::title())
                    .strong()
                    .color(p.strong),
            );
            ui.label(
                RichText::new(
                    "上の欄に arXiv の URL・ID（例: 1706.03762）か、キーワードを入れてください。",
                )
                .color(p.weak),
            );
        }
        ui.add_space(8.0);
        // オフの機能の説明は出さない（英語がオフなら辞書・和訳の代わりに学術的な解説を案内する）
        let academic = features.academic;
        let word = if features.english {
            Some("単語 → 辞書の訳と AI の解説")
        } else {
            academic.then_some("単語 → 学術的な解説")
        };
        let sentence = if features.english {
            Some("英文 → 和訳・文構造・文法")
        } else {
            academic.then_some("英文 → 学術的な解説")
        };
        let formula = if features.formula {
            Some("記号の意味と式の読み解き")
        } else {
            academic.then_some("数式の学術的な解説")
        };
        let steps: Vec<(&str, &str)> = if mobile {
            vec![
                ("長押し", word),
                ("つまみで範囲を広げる", sentence),
                ("数式をタップ", formula),
                ("解説する", Some("このパネルのボタンで解説")),
                (
                    "つまみ",
                    Some("上下に動かすかタップで、パネルの大きさを変える"),
                ),
            ]
        } else {
            vec![
                ("ダブルクリック", word),
                ("ドラッグ", sentence),
                ("数式をクリック", formula),
                ("E", Some("選択中のテキストを解説")),
                ("Esc", Some("選択を解除")),
            ]
        }
        .into_iter()
        .filter_map(|(key, text)| Some((key, text?)))
        .collect();
        for (key, text) in steps {
            ui.horizontal_wrapped(|ui| {
                theme::chip(ui, key, p.accent, p.accent_soft);
                ui.label(RichText::new(text).size(crate::theme::body()).color(p.text));
            });
        }
        ui.add_space(4.0);
        ui.label(
            RichText::new(if mobile {
                "パネルは下の 3 段階（少し・半分・全体）で止まります。"
            } else {
                "iPhone などでは長押しで選択できます。"
            })
            .size(crate::theme::caption())
            .color(p.weak),
        );
    });
}

/// チャットの自分の質問。
/// 吹き出しの幅の上限（会話の幅に対する割合）
const QUESTION_BUBBLE_WIDTH: f32 = 0.82;
const ANSWER_BUBBLE_WIDTH: f32 = 0.94;

/// チャットの回答の下に出す Web 検索の出典（番号は回答の [1] などと対応）。リンクは新しいタブで開く。
fn sources_view(ui: &mut egui::Ui, p: &Palette, sources: &[paper_reader_shared::WebSource]) {
    ui.add_space(2.0);
    ui.label(
        RichText::new("🌐 Web 検索の出典")
            .size(crate::theme::caption())
            .color(p.weak),
    );
    for (i, src) in sources.iter().enumerate() {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(format!("[{}]", i + 1))
                    .size(crate::theme::caption())
                    .color(p.weak),
            );
            ui.add(
                egui::Hyperlink::from_label_and_url(
                    RichText::new(&src.title).size(crate::theme::caption()),
                    &src.url,
                )
                .open_in_new_tab(true),
            )
            .on_hover_text(&src.url);
        });
    }
}

/// 自分の質問（右寄せの吹き出し）。
fn question_bubble(ui: &mut egui::Ui, p: &Palette, text: &str) -> egui::Response {
    let max_w = ui.available_width() * QUESTION_BUBBLE_WIDTH;
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
        egui::Frame::new()
            .fill(p.accent_soft)
            .corner_radius(egui::CornerRadius {
                nw: 14,
                ne: 4,
                sw: 14,
                se: 14,
            })
            .inner_margin(Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_max_width(max_w);
                ui.add(
                    egui::Label::new(
                        RichText::new(text)
                            .size(crate::theme::body())
                            .color(p.strong),
                    )
                    .wrap(),
                );
            })
            .response
    })
    .inner
}

/// 長い選択は、最初と最後の数語だけにする（どこからどこまで選べたかが分かるように）。
fn selection_ends(text: &str) -> String {
    const HEAD: usize = 2;
    const TAIL: usize = 3;
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.len() <= HEAD + TAIL + 1 {
        return text.to_string();
    }
    format!(
        "{} … {}",
        words[..HEAD].join(" "),
        words[words.len() - TAIL..].join(" ")
    )
}

/// 選択を含む段落（開くと読める）。
fn context_view(ui: &mut egui::Ui, p: &Palette, sel: &dom::SelectionInfo) {
    if sel.context == sel.text {
        return;
    }
    ui.add_space(2.0);
    egui::CollapsingHeader::new(
        RichText::new("段落（文脈）")
            .size(crate::theme::caption())
            .color(p.weak),
    )
    .id_salt("context")
    .default_open(false)
    .show(ui, |ui| {
        ui.label(
            RichText::new(&sel.context)
                .size(crate::theme::body())
                .color(p.text),
        );
    });
}

enum ReadLaterAction {
    Open,
    Remove,
}

/// `current`（版が付くことがある）が、版なしの ID `base` の論文か。
fn is_same_paper(current: &str, base: &str) -> bool {
    current.strip_prefix(base).is_some_and(|rest| {
        rest.is_empty()
            || rest
                .strip_prefix('v')
                .is_some_and(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
    })
}

/// 後で読む論文 1 件。タイトルか「開く」で開く。
fn read_later_row(
    ui: &mut egui::Ui,
    p: &Palette,
    item: &ReadLaterItem,
    is_open: bool,
) -> Option<ReadLaterAction> {
    let mut action = None;
    theme::card(ui, |ui| {
        let title = ui
            .add(
                egui::Label::new(
                    RichText::new(&item.title)
                        .size(crate::theme::body())
                        .strong()
                        .color(p.strong),
                )
                .sense(egui::Sense::click()),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if title.clicked() && !is_open {
            action = Some(ReadLaterAction::Open);
        }
        ui.label(
            RichText::new(authors_line(&item.authors))
                .size(crate::theme::caption())
                .color(p.text),
        );
        ui.label(
            RichText::new(format!(
                "arXiv:{} · {} に追加",
                item.id,
                format_time(item.added_at)
            ))
            .size(crate::theme::caption())
            .color(p.weak),
        );
        ui.horizontal(|ui| {
            if is_open {
                theme::chip(ui, "表示中", p.ok, p.ok.gamma_multiply(0.15));
            } else if theme::primary_button(ui, "開く", true).clicked() {
                action = Some(ReadLaterAction::Open);
            }
            // #82: 後で読む論文をマイライブラリに登録する
            crate::mylib_view::mine_button(ui, p, &item.id, &item.title, &item.authors);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::subtle_button(ui, "外す")
                    .on_hover_text("後で読むから外します")
                    .clicked()
                {
                    action = Some(ReadLaterAction::Remove);
                }
            });
        });
    });
    action
}

/// "A, B, C ほか 5 名"
pub(crate) fn authors_line(authors: &[String]) -> String {
    const SHOW: usize = 3;
    match authors.len() {
        0 => "著者不明".into(),
        n if n <= SHOW => authors.join(", "),
        n => format!("{} ほか {} 名", authors[..SHOW].join(", "), n - SHOW),
    }
}

/// 12345 → "12,345"
pub(crate) fn group_digits(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

enum HistoryAction {
    Show(HistoryEntry),
    Delete(i64),
    OpenPaper(String),
}

/// 履歴の 1 行。クリックで再表示、× で削除。
fn history_row(ui: &mut egui::Ui, p: &Palette, entry: &HistoryEntry) -> Option<HistoryAction> {
    let mut action = None;
    theme::card(ui, |ui| {
        ui.horizontal(|ui| {
            mode_chip(ui, p, entry.mode);
            ui.label(
                RichText::new(format_time(entry.updated_at))
                    .size(crate::theme::caption())
                    .color(p.weak),
            );
            if entry.has_explanation {
                ui.label(
                    RichText::new("✓ 解説あり")
                        .size(crate::theme::caption())
                        .color(p.ok),
                );
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add(egui::Button::new(RichText::new("×").color(p.weak)).frame(false))
                    .on_hover_text("履歴から削除")
                    .clicked()
                {
                    action = Some(HistoryAction::Delete(entry.id));
                }
            });
        });
        let shown = shown_selection(&entry.text, entry.mode);
        let preview: String = shown.chars().take(160).collect();
        let preview = if preview.len() < shown.len() {
            format!("{preview}…")
        } else {
            preview
        };
        let text = match entry.mode {
            Mode::Word => RichText::new(preview)
                .size(crate::theme::title())
                .strong()
                .color(p.strong),
            Mode::Sentence => RichText::new(preview)
                .size(crate::theme::body())
                .color(p.text),
            Mode::Formula => RichText::new(preview)
                .size(crate::theme::body())
                .color(p.text),
        };
        let resp = ui
            .add(egui::Label::new(text).sense(egui::Sense::click()))
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("クリックで再表示");
        if resp.clicked() {
            action = Some(HistoryAction::Show(entry.clone()));
        }
    });
    action
}

/// UNIX 秒をローカル時刻の "11/24 09:15" にする。
pub(crate) fn format_time(secs: i64) -> String {
    let d = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(secs as f64 * 1000.0));
    format!(
        "{}/{} {:02}:{:02}",
        d.get_month() + 1,
        d.get_date(),
        d.get_hours(),
        d.get_minutes()
    )
}

/// 辞書の結果（見出し語と訳のリスト）。辞書に無い語は AI 訳を出す。
/// AI の「再試行」が押されたら true。
fn dict_view(
    ui: &mut egui::Ui,
    p: &Palette,
    status: &DictStatus,
    ai: &DictAiPhase,
    show_kana: bool,
) -> bool {
    let mut retry = false;
    match status {
        DictStatus::Idle => {}
        DictStatus::Loading => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("辞書を検索中…").color(p.weak));
            });
        }
        DictStatus::Error(e) => notice(ui, p, &format!("辞書: {e}")),
        DictStatus::Loaded(r) => {
            let note = r.note.as_ref();
            let kana = note
                .filter(|_| show_kana)
                .and_then(|n| n.kana.as_deref().map(|k| (k, n.kana_source)));
            let headword = r.headword.as_deref().unwrap_or(&r.query);
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(headword)
                        .size(crate::theme::display())
                        .strong()
                        .color(p.strong),
                );
                speak_button(ui, p, headword);
                if let Some((kana, source)) = kana {
                    // 語の途中で折り返さず、入らなければまとめて次の行に送る
                    let resp = ui.add(
                        egui::Label::new(
                            RichText::new(kana).size(crate::theme::body()).color(p.text),
                        )
                        .extend(),
                    );
                    if source == Some(WordSource::Llm) {
                        resp.on_hover_text(
                            "読みはローカル LLM の推定です（正確な発音とは異なることがあります）",
                        );
                        theme::chip(ui, "読みは AI 推定", p.text, p.accent_soft);
                    }
                }
                if r.headword.as_deref().is_some_and(|h| h != r.query) {
                    ui.label(
                        RichText::new(format!("{} の原形", r.query))
                            .size(crate::theme::caption())
                            .color(p.weak),
                    );
                }
            });
            let note_meanings = note.map(|n| n.meanings.as_slice()).unwrap_or_default();
            let user_meanings = note.is_some_and(|n| n.meanings_source == Some(WordSource::User));
            if r.headword.is_some() {
                meanings_list(ui, p, headword, &r.meanings);
                if user_meanings && !note_meanings.is_empty() {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("自分で登録した訳")
                            .size(crate::theme::caption())
                            .color(p.weak),
                    );
                    meanings_list(ui, p, headword, note_meanings);
                }
                for entry in &r.related {
                    related_view(ui, p, entry);
                }
            } else if !note_meanings.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    if user_meanings {
                        theme::chip(ui, "自分で登録した訳", p.accent, p.accent_soft);
                    } else {
                        theme::chip(ui, "AI 訳", p.sentence, p.sentence_soft);
                        ui.label(
                            RichText::new("辞書に無い語のため、ローカル LLM が訳しました（誤りを含むことがあります）")
                                .size(crate::theme::caption())
                                .color(p.weak),
                        );
                    }
                });
                meanings_list(ui, p, headword, note_meanings);
            } else if *ai != DictAiPhase::Loading {
                let checked = note.is_some_and(|n| n.ai_checked);
                ui.label(
                    RichText::new(if checked {
                        format!(
                            "「{}」は辞書に見つからず、AI でも訳せませんでした。",
                            r.query
                        )
                    } else {
                        format!("「{}」は辞書に見つかりませんでした。", r.query)
                    })
                    .color(p.weak),
                );
            }
            match ai {
                DictAiPhase::Idle => {}
                DictAiPhase::Loading => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(
                            RichText::new(if r.needs_ai_meanings() {
                                "辞書に無いため、AI で訳しています…"
                            } else {
                                "読みを推定中…"
                            })
                            .size(crate::theme::body())
                            .color(p.weak),
                        );
                    });
                }
                DictAiPhase::Error(e) => {
                    ui.add_space(4.0);
                    notice(ui, p, &format!("AI: {e}"));
                    retry = theme::subtle_button(ui, "再試行").clicked();
                }
            }
        }
    }
    retry
}

/// 発音を再生するボタン（🔊）。ブラウザの音声合成を使うので、対応していなければ出さない。
fn speak_button(ui: &mut egui::Ui, p: &Palette, word: &str) {
    if !dom::can_speak() {
        return;
    }
    // スマホでは指で押しやすいよう大きめに
    let size = if dom::is_mobile() { 19.0 } else { 16.0 };
    if ui
        .add(egui::Button::new(RichText::new("🔊").size(size).color(p.accent)).frame(false))
        .on_hover_text("発音を聞く（端末の音声合成）")
        .clicked()
    {
        dom::speak(word);
    }
}

/// 表示に使う見出しと訳（辞書にあれば辞書の訳、無ければ単語帳の訳）。
fn entry_meanings(r: &DictResponse) -> (&str, &[String]) {
    match &r.headword {
        Some(head) => (head, &r.meanings),
        None => (
            &r.query,
            r.note
                .as_ref()
                .map(|n| n.meanings.as_slice())
                .unwrap_or_default(),
        ),
    }
}

/// 品詞の表示に添える説明。
const POS_HINT: &str = "品詞は訳語の形と英語の語尾から推定しています（誤ることがあります）";

/// 小さな表示用の訳（最初の 3 つを「；」でつなぐ。『』や《》の注記は外す）。
fn compact_meanings(r: &DictResponse) -> Option<String> {
    let (_, meanings) = entry_meanings(r);
    let parts: Vec<String> = meanings
        .iter()
        .take(3)
        .map(|m| strip_dict_notes(m))
        .filter(|m| !m.is_empty())
        .collect();
    (!parts.is_empty()).then(|| parts.join("；"))
}

/// EJDict の注記（《...》と『』）を外し、訳語の区切り（`,` `;`）を「、」にそろえる（日本語として読みやすく）。
pub(crate) fn strip_dict_notes(m: &str) -> String {
    let mut out = String::new();
    let mut depth: u32 = 0;
    for c in m.chars() {
        match c {
            '《' => depth += 1,
            '》' => depth = depth.saturating_sub(1),
            '『' | '』' => {}
            ',' | ';' | '，' if depth == 0 => {
                if !out.ends_with('、') {
                    out.push('、');
                }
            }
            ' ' if depth == 0 && out.ends_with('、') => {}
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out.trim().trim_matches('、').to_string()
}

fn related_view(ui: &mut egui::Ui, p: &Palette, entry: &DictEntry) {
    ui.add_space(8.0);
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("原形の候補")
                .size(crate::theme::caption())
                .color(p.weak),
        );
        ui.label(
            RichText::new(&entry.headword)
                .size(crate::theme::title())
                .strong()
                .color(p.strong),
        );
    });
    meanings_list(ui, p, &entry.headword, &entry.meanings);
}

/// 訳を品詞ごとにまとめ、番号付きで並べる。元データの『』で囲まれた重要な訳は強調する。
fn meanings_list(ui: &mut egui::Ui, p: &Palette, headword: &str, meanings: &[String]) {
    let font = theme::body_font(crate::theme::body());
    for (pos, range) in pos_groups(headword, meanings) {
        if let Some(pos) = pos {
            ui.add_space(3.0);
            theme::chip(ui, pos.label(), p.word, p.word_soft).on_hover_text(POS_HINT);
        }
        for i in range {
            meaning_row(ui, p, &font, i, &meanings[i]);
        }
    }
}

fn meaning_row(ui: &mut egui::Ui, p: &Palette, font: &egui::FontId, i: usize, meaning: &str) {
    let mut job = egui::text::LayoutJob::default();
    job.append(
        &format!("{}  ", i + 1),
        0.0,
        egui::TextFormat::simple(font.clone(), p.accent),
    );
    for (text, emphasized) in split_emphasis(meaning) {
        let mut format =
            egui::TextFormat::simple(font.clone(), if emphasized { p.strong } else { p.text });
        if emphasized {
            format.background = p.accent_soft;
        }
        // 訳語の区切り（`,` `;`）は「、」にそろえる
        let text = text.replace([',', ';', '，'], "、");
        job.append(&text, 0.0, format);
    }
    ui.label(job);
}

/// "『走る』,駆ける" → [("走る", true), (",駆ける", false)]
fn split_emphasis(s: &str) -> Vec<(&str, bool)> {
    let mut out = Vec::new();
    let mut rest = s;
    while let Some(start) = rest.find('『') {
        if start > 0 {
            out.push((&rest[..start], false));
        }
        let after = &rest[start + '『'.len_utf8()..];
        match after.find('』') {
            Some(end) => {
                out.push((&after[..end], true));
                rest = &after[end + '』'.len_utf8()..];
            }
            None => {
                rest = after;
                break;
            }
        }
    }
    if !rest.is_empty() {
        out.push((rest, false));
    }
    out
}

/// egui の配色を切り替える（System なら OS の設定に従う）。
fn set_theme(ctx: &egui::Context, theme: dom::ThemeChoice) {
    ctx.set_theme(match theme {
        dom::ThemeChoice::System => egui::ThemePreference::System,
        dom::ThemeChoice::Light => egui::ThemePreference::Light,
        dom::ThemeChoice::Dark => egui::ThemePreference::Dark,
    });
}

/// Noto Sans JP を追加して日本語を表示できるようにする。
pub(crate) fn install_fonts(ctx: &egui::Context) {
    const NAME: &str = "noto_sans_jp";
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        NAME.to_owned(),
        Arc::new(egui::FontData::from_static(include_bytes!(
            "../assets/fonts/NotoSansJP-Regular.otf"
        ))),
    );
    // 既定の欧文フォントの次に置き、和文はこちらで表示する
    if let Some(list) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
        list.insert(1.min(list.len()), NAME.to_owned());
        // 数式の記号（⟨ ∼ ⊤ など）は、同梱の等幅フォントにだけあるものがある
        list.push("Hack".to_owned());
    }
    if let Some(list) = fonts.families.get_mut(&egui::FontFamily::Monospace) {
        list.push(NAME.to_owned());
    }
    ctx.set_fonts(fonts);
}

/// 選んだ文法項目の説明。
fn tag_detail(ui: &mut egui::Ui, p: &Palette, tag: &ExplainTag, found: bool) {
    egui::Frame::new()
        .fill(p.accent_soft.gamma_multiply(0.6))
        .corner_radius(egui::CornerRadius::same(10))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(&tag.name)
                        .size(crate::theme::body())
                        .strong()
                        .color(p.strong),
                );
                theme::chip(ui, &tag.category, p.accent, p.card);
            });
            if !tag.span.is_empty() {
                ui.label(
                    RichText::new(format!("該当箇所: “{}”", tag.span))
                        .size(crate::theme::body())
                        .italics()
                        .color(p.text),
                );
                if !found {
                    ui.label(
                        RichText::new("（本文の中では見つかりませんでした）")
                            .size(crate::theme::caption())
                            .color(p.weak),
                    );
                }
            }
            ui.add_space(2.0);
            if tag.guide.summary.is_empty() {
                ui.label(
                    RichText::new(&tag.hint)
                        .size(crate::theme::body())
                        .color(p.text),
                );
            } else {
                ui.label(
                    RichText::new(&tag.guide.summary)
                        .size(crate::theme::body())
                        .color(p.strong),
                );
                guide_body(ui, p, &tag.guide);
            }
        });
}

/// 文法項目の解説のうち、要約より下（形・例文・TOEIC・注意）。空の欄は出さない。
fn guide_body(ui: &mut egui::Ui, p: &Palette, guide: &TagGuide) {
    guide_section(ui, p, "形", &guide.form);
    if !guide.examples.is_empty() {
        guide_heading(ui, p, "例文");
        for example in &guide.examples {
            ui.label(
                RichText::new(&example.en)
                    .size(crate::theme::body())
                    .color(p.strong),
            );
            ui.label(
                RichText::new(&example.ja)
                    .size(crate::theme::caption())
                    .color(p.weak),
            );
        }
    }
    guide_section(ui, p, "TOEIC では", &guide.toeic);
    guide_section(ui, p, "注意", &guide.caution);
}

fn guide_section(ui: &mut egui::Ui, p: &Palette, title: &str, body: &str) {
    if !body.is_empty() {
        guide_heading(ui, p, title);
        ui.label(RichText::new(body).size(crate::theme::body()).color(p.text));
    }
}

fn guide_heading(ui: &mut egui::Ui, p: &Palette, title: &str) {
    ui.add_space(5.0);
    ui.label(
        RichText::new(title)
            .size(crate::theme::caption())
            .strong()
            .color(p.accent),
    );
}

/// カテゴリ → タグ。
fn grammar_by_category(ui: &mut egui::Ui, p: &Palette, g: &GrammarTagsResponse) {
    for cat in &g.categories {
        let tags: Vec<&GrammarTagInfo> = g.tags.iter().filter(|t| &t.category == cat).collect();
        if tags.is_empty() {
            continue;
        }
        let total: u64 = tags.iter().map(|t| t.count).sum();
        theme::card(ui, |ui| {
            egui::CollapsingHeader::new(
                RichText::new(format!("{cat}   出現 {total}"))
                    .strong()
                    .color(p.strong),
            )
            // 出現回数が 0 から増えたら開き直すよう、有無を ID に含める
            .id_salt(("grammar-cat", cat, total > 0))
            .default_open(total > 0)
            .show(ui, |ui| {
                for tag in tags {
                    grammar_tag_row(ui, p, tag, false);
                }
            });
        });
        ui.add_space(6.0);
    }
}

/// 出現回数の多い順（出てきたものだけ）。
fn grammar_by_frequency(ui: &mut egui::Ui, p: &Palette, g: &GrammarTagsResponse) {
    let mut tags: Vec<&GrammarTagInfo> = g.tags.iter().filter(|t| t.count > 0).collect();
    if tags.is_empty() {
        ui.label(
            RichText::new("まだ英文を解説していません。英文を解説すると、出てきた文法項目がここに数えられます。")
                .color(p.weak),
        );
        return;
    }
    tags.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.name.cmp(&b.name)));
    theme::card(ui, |ui| {
        ui.label(
            RichText::new("よく出る項目ほど、復習の優先度が高い項目です。")
                .size(crate::theme::caption())
                .color(p.weak),
        );
        for tag in tags {
            ui.separator();
            grammar_tag_row(ui, p, tag, true);
        }
    });
}

fn grammar_tag_row(ui: &mut egui::Ui, p: &Palette, tag: &GrammarTagInfo, with_category: bool) {
    ui.horizontal_wrapped(|ui| {
        let (fg, bg) = if tag.count > 0 {
            (p.on_accent, p.accent)
        } else {
            (p.weak, p.card_stroke)
        };
        theme::chip(ui, &format!("×{}", tag.count), fg, bg);
        ui.label(
            RichText::new(&tag.name)
                .size(crate::theme::body())
                .color(p.strong),
        )
        .on_hover_text(&tag.hint);
        if with_category {
            theme::chip(ui, &tag.category, p.accent, p.accent_soft);
        }
    });
    if tag.guide.summary.is_empty() {
        return;
    }
    ui.indent(("grammar-guide", &tag.id), |ui| {
        ui.label(
            RichText::new(&tag.guide.summary)
                .size(crate::theme::body())
                .color(p.text),
        );
        // 項目が多いので、要約より下は畳んでおく
        egui::CollapsingHeader::new(
            RichText::new("くわしく")
                .size(crate::theme::caption())
                .color(p.accent),
        )
        .id_salt(("grammar-more", &tag.id))
        .show(ui, |ui| guide_body(ui, p, &tag.guide));
    });
}

enum PaperAction {
    Open(String),
    Remove { id: String, purge: bool },
}

/// 見た論文 1 件。タイトルか「開く」で開く。`manage` なら一覧から外す操作も出す。
fn paper_row(
    ui: &mut egui::Ui,
    p: &Palette,
    paper: &paper_reader_shared::RecentPaper,
    is_open: bool,
    manage: bool,
) -> Option<PaperAction> {
    let mut action = None;
    theme::card(ui, |ui| {
        let title = ui
            .add(
                egui::Label::new(
                    RichText::new(&paper.title)
                        .size(crate::theme::body())
                        .strong()
                        .color(p.strong),
                )
                .sense(egui::Sense::click()),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if title.clicked() && !is_open {
            action = Some(PaperAction::Open(paper.id.clone()));
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(format!("arXiv:{}", paper.id))
                    .size(crate::theme::caption())
                    .color(p.weak),
            );
            ui.label(
                RichText::new(format!(
                    "{} · {} 回",
                    format_time(paper.last_opened_at),
                    paper.open_count
                ))
                .size(crate::theme::caption())
                .color(p.weak),
            );
            if paper.word_count > 0 {
                theme::chip(
                    ui,
                    &format!("単語 {}", paper.word_count),
                    p.word,
                    p.word_soft,
                );
            }
            if paper.sentence_count > 0 {
                theme::chip(
                    ui,
                    &format!("英文 {}", paper.sentence_count),
                    p.sentence,
                    p.sentence_soft,
                );
            }
        });
        ui.horizontal(|ui| {
            if is_open {
                theme::chip(ui, "表示中", p.ok, p.ok.gamma_multiply(0.15));
            } else if theme::primary_button(ui, "開く", true).clicked() {
                action = Some(PaperAction::Open(paper.id.clone()));
            }
            // #82: 見た論文をマイライブラリに登録する（この画面で開ける論文だけ）
            if manage
                && paper_reader_shared::is_openable_paper_id(
                    paper_reader_shared::library::arxiv_base_id(&paper.id).unwrap_or(&paper.id),
                )
            {
                crate::mylib_view::mine_button(ui, p, &paper.id, &paper.title, &[]);
            }
            if paper.bookmarked {
                ui.label(
                    RichText::new("📌 付箋あり")
                        .size(crate::theme::caption())
                        .color(theme::BOOKMARK),
                )
                .on_hover_text("開くと付箋の位置から表示します");
            }
            if paper.cached {
                ui.label(RichText::new("✓ Mac に保存済み").size(crate::theme::caption()).color(p.ok))
                    .on_hover_text("arXiv にアクセスせずに開けます（図は一度表示したものを保存）");
            }
            if manage {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.menu_button(RichText::new("…").color(p.weak), |ui| {
                        if ui.button("一覧から外す").clicked() {
                            action = Some(PaperAction::Remove {
                                id: paper.id.clone(),
                                purge: false,
                            });
                            ui.close();
                        }
                        if theme::confirm_delete_button(
                            ui,
                            ("purge", &paper.id),
                            "一覧から外して、保存した本文と図も削除",
                            "保存した本文と図を消します（ほかの人の分も消え、次に開くとき取り直します）。",
                            true,
                        ) {
                            action = Some(PaperAction::Remove {
                                id: paper.id.clone(),
                                purge: true,
                            });
                            ui.close();
                        }
                        ui.label(
                            RichText::new("調べた単語・英文の履歴は残ります")
                                .size(crate::theme::caption())
                                .color(p.weak),
                        );
                    });
                });
            }
        });
    });
    action
}

/// 1234567 → "1.2 MB"
pub(crate) fn format_bytes(n: i64) -> String {
    let n = n.max(0) as f64;
    if n >= 1024.0 * 1024.0 {
        format!("{:.1} MB", n / 1024.0 / 1024.0)
    } else if n >= 1024.0 {
        format!("{:.0} KB", n / 1024.0)
    } else {
        format!("{n:.0} B")
    }
}
