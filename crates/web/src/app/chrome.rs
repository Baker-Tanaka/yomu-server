//! PC の共通ヘッダーとアイコンバー（DOM。app_chrome.rs）を、解説ペインの状態とつなぐ。
//! ヘッダーの 📌・🔗 を押したら、解説ペインの右上に付箋・共有のメニュー（egui）を出す。

use eframe::egui;
use paper_reader_shared::chrome::{PaperKind, header_model};

use super::{HealthStatus, PaperReaderApp as App};
use crate::app_chrome::{self, ChromeAction, ChromeView, LlmLevel};
use crate::state::{self, Tab};
use crate::theme;

/// ヘッダーから開いたメニュー。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HeaderMenu {
    Bookmark,
    Share,
    Trail,
}

/// LLM の状態（色の段階・短い文言・詳しい説明）。スマホの見出しの表示と共通。
pub(crate) fn llm_summary(health: &HealthStatus) -> (LlmLevel, String, String) {
    match health {
        HealthStatus::Checking => (
            LlmLevel::Checking,
            "確認中".into(),
            "LLM の状態を確認しています".into(),
        ),
        HealthStatus::Error(e) => (
            LlmLevel::Error,
            "接続エラー".into(),
            format!("サーバーに接続できません: {e}"),
        ),
        HealthStatus::Ok(h) => match (h.llm, h.model_available) {
            (Some(true), Some(true)) => (
                LlmLevel::Ok,
                "LLM 連携".into(),
                format!("モデル: {}", h.model),
            ),
            (Some(true), _) => (
                LlmLevel::Error,
                "モデルなし".into(),
                format!(
                    "LLM は起動していますが、モデル「{}」がありません（ollama pull {}）",
                    h.model, h.model
                ),
            ),
            _ => (
                LlmLevel::Error,
                "LLM 停止中".into(),
                "LLM ランタイムに接続できません（Ollama が起動しているか確認してください）".into(),
            ),
        },
    }
}

impl App {
    /// 毎フレーム: 枠で押されたボタンを処理し、枠の表示を合わせる。
    pub(super) fn chrome_frame(&mut self, ctx: &egui::Context) {
        for action in app_chrome::take_actions() {
            self.chrome_action(ctx, action);
        }
        let view = self.chrome_view();
        if !view.model.bookmark && self.header_menu == Some(HeaderMenu::Bookmark)
            || !view.model.share && self.header_menu == Some(HeaderMenu::Share)
        {
            self.header_menu = None;
        }
        app_chrome::sync(&view);
    }

    fn chrome_action(&mut self, ctx: &egui::Context, action: ChromeAction) {
        let library_open = self.shared.borrow().library.open;
        match action {
            ChromeAction::Search => {
                if library_open {
                    crate::library_view::close(&self.shared, ctx);
                }
                state::show_tab(&self.shared, Tab::Search);
                self.focus_input = true;
            }
            ChromeAction::Library => {
                if library_open {
                    crate::library_view::close(&self.shared, ctx);
                } else {
                    crate::library_view::open(&self.shared, ctx);
                }
            }
            ChromeAction::Palette => {
                if let Some(open) = &self.open_palette {
                    open();
                }
            }
            ChromeAction::Feedback => state::request_feedback(&self.shared, ctx),
            ChromeAction::Theme => self.cycle_theme(ctx),
            ChromeAction::Settings => self.open_settings(),
            ChromeAction::FontDown => {
                app_chrome::step_font(-1);
            }
            ChromeAction::FontUp => {
                app_chrome::step_font(1);
            }
            ChromeAction::FontReset => {
                app_chrome::step_font(0);
            }
            ChromeAction::Bookmark => self.toggle_header_menu(HeaderMenu::Bookmark),
            ChromeAction::Share => self.toggle_header_menu(HeaderMenu::Share),
            ChromeAction::Llm => {
                state::refresh_health(&self.shared, ctx);
                crate::library_view::open_connect(&self.shared, ctx);
            }
            ChromeAction::Back => state::trail_back(&self.shared, ctx),
            ChromeAction::Trail => self.toggle_header_menu(HeaderMenu::Trail),
            ChromeAction::Translate => crate::hover_translate::toggle(),
        }
        ctx.request_repaint();
    }

    fn toggle_header_menu(&mut self, menu: HeaderMenu) {
        self.header_menu = if self.header_menu == Some(menu) {
            None
        } else {
            Some(menu)
        };
    }

    fn chrome_view(&self) -> ChromeView {
        let s = self.shared.borrow();
        let library_open = s.library.open;
        let paper = s.paper_ref();
        let is_pdf = paper
            .as_ref()
            .is_some_and(|(id, _)| paper_reader_shared::pdf::pdf_id_of(id).is_some());
        let kind = paper.as_ref().map(|_| {
            if is_pdf {
                PaperKind::Pdf
            } else {
                PaperKind::Html
            }
        });
        let mut model = header_model(library_open, kind);
        // PDF の共有は、共有のキーが分かるときだけ
        if is_pdf && s.current_pdf_share().is_none() {
            model.share = false;
        }
        let title = if library_open {
            "論文ライブラリ".to_string()
        } else {
            paper.map(|(_, title)| title).unwrap_or_default()
        };
        let (theme_icon, theme_tip) = self.theme_toggle_label();
        ChromeView {
            visible: !self.is_mobile() && self.account.borrow().logged_in(),
            title,
            model,
            bookmark_set: s.bookmark.is_some(),
            translating: crate::hover_translate::is_on(),
            llm: llm_summary(&s.health),
            search_active: !library_open && s.tab == Tab::Search,
            library_active: library_open,
            palette: self.open_palette.is_some(),
            feedback: matches!(&s.health, HealthStatus::Ok(h) if h.feedback),
            theme_icon,
            theme_tip,
            back_title: s.trail.parent().map(|n| n.title.clone()),
            trail_count: s.trail.nodes().len(),
        }
    }

    /// ヘッダーの 📌・🔗 で開いたメニューを、解説ペインの右上に出す（外を押す・Esc で閉じる）。
    pub(super) fn header_popup(&mut self, ctx: &egui::Context) {
        let Some(menu) = self.header_menu else {
            return;
        };
        let p = theme::palette(ctx);
        let anchor = ctx.content_rect().right_top() + egui::vec2(-10.0, 8.0);
        let mut close = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let area = egui::Area::new(egui::Id::unique("header_popup"))
            .order(egui::Order::Foreground)
            .pivot(egui::Align2::RIGHT_TOP)
            .fixed_pos(anchor)
            .constrain(true)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style())
                    .show(ui, |ui| match menu {
                        HeaderMenu::Bookmark => {
                            let (bookmark, error) = {
                                let s = self.shared.borrow();
                                (s.bookmark.clone(), s.bookmark_error.clone())
                            };
                            self.bookmark_body(ui, &p, &bookmark, &error)
                        }
                        HeaderMenu::Trail => {
                            ui.set_min_width(320.0);
                            ui.label(egui::RichText::new("\u{E39C} 読み進めた道すじ").strong());
                            crate::trail_view::legend(ui, &p);
                            ui.separator();
                            let clicked = egui::ScrollArea::vertical()
                                .max_height(360.0)
                                .show(ui, |ui| {
                                    let s = self.shared.borrow();
                                    crate::trail_view::tree(ui, &p, &s.trail, |_, _| {})
                                })
                                .inner;
                            if let Some(i) = clicked {
                                state::trail_jump(&self.shared, ui.ctx(), i);
                            }
                            clicked.is_some()
                        }
                        HeaderMenu::Share => {
                            let (pdf, message) = {
                                let s = self.shared.borrow();
                                (
                                    s.current_pdf_share().map(|(_, _, url)| url.is_some()),
                                    s.share_message.clone(),
                                )
                            };
                            self.share_body(ui, &p, pdf, &message)
                        }
                    })
                    .inner
            });
        close |= area.inner || area.response.clicked_elsewhere();
        if close {
            self.header_menu = None;
        }
    }
}
