//! paper-reader の右ペイン（egui）。wasm32-unknown-unknown 専用。

#[cfg(target_arch = "wasm32")]
mod a11y;
mod account_view;
#[cfg(target_arch = "wasm32")]
mod agent_live;
#[cfg(target_arch = "wasm32")]
mod agent_policy_view;
mod agent_runs;
mod ai_import_view;
#[cfg(target_arch = "wasm32")]
mod api;
#[cfg(target_arch = "wasm32")]
mod app;
#[cfg(target_arch = "wasm32")]
mod app_chrome;
#[cfg(target_arch = "wasm32")]
mod ask_view;
#[cfg(target_arch = "wasm32")]
mod assist_stream;
#[cfg(target_arch = "wasm32")]
mod audit_view;
#[cfg(target_arch = "wasm32")]
mod biblio_view;
#[cfg(target_arch = "wasm32")]
mod cite_peek;
#[cfg(target_arch = "wasm32")]
mod cleanup_view;
#[cfg(target_arch = "wasm32")]
mod command_palette;
#[cfg(target_arch = "wasm32")]
mod commands;
#[cfg(target_arch = "wasm32")]
mod connect_view;
mod copilot_view;
#[cfg(target_arch = "wasm32")]
mod dashboard_view;
#[cfg(target_arch = "wasm32")]
mod discussion_view;
#[cfg(target_arch = "wasm32")]
mod doc_text;
#[cfg(target_arch = "wasm32")]
mod dom;
#[cfg(target_arch = "wasm32")]
#[cfg(target_arch = "wasm32")]
mod formula;
mod glossary_view;
#[cfg(target_arch = "wasm32")]
mod governance_view;
#[cfg(target_arch = "wasm32")]
mod graph_page;
#[cfg(target_arch = "wasm32")]
mod groups_view;
#[cfg(target_arch = "wasm32")]
mod hover_translate;
#[cfg(target_arch = "wasm32")]
mod image_viewer;
#[cfg(target_arch = "wasm32")]
mod issue_list_view;
#[cfg(target_arch = "wasm32")]
mod issue_qr_view;
mod issue_view;
mod jump_back;
#[cfg(target_arch = "wasm32")]
mod keyboard;
#[cfg(target_arch = "wasm32")]
mod layout_view;
#[cfg(target_arch = "wasm32")]
mod library_view;
mod lineage_marks_view;
mod lineage_view;
#[cfg(target_arch = "wasm32")]
mod list_search;
#[cfg(target_arch = "wasm32")]
mod local_llm;
#[cfg(target_arch = "wasm32")]
mod math_view;
#[cfg(target_arch = "wasm32")]
mod members_view;
#[cfg(target_arch = "wasm32")]
mod mylib_view;
#[cfg(target_arch = "wasm32")]
mod note_view;
mod obsidian_view;
#[cfg(target_arch = "wasm32")]
mod outbound;
mod paper_chat;
mod paper_graph_view;
#[cfg(target_arch = "wasm32")]
mod paper_qr;
#[cfg(target_arch = "wasm32")]
mod paper_tools;
#[cfg(target_arch = "wasm32")]
mod pdf_app;
#[cfg(target_arch = "wasm32")]
mod pdf_engine;
#[cfg(target_arch = "wasm32")]
mod pdf_guide;
#[cfg(target_arch = "wasm32")]
mod pdf_lens;
#[cfg(target_arch = "wasm32")]
mod pdf_reading;
#[cfg(target_arch = "wasm32")]
mod pdf_select;
#[cfg(target_arch = "wasm32")]
mod pdf_state;
#[cfg(target_arch = "wasm32")]
mod pdf_toc;
#[cfg(target_arch = "wasm32")]
mod pdf_touch;
#[cfg(target_arch = "wasm32")]
mod pdf_ui;
#[cfg(target_arch = "wasm32")]
mod pdf_view;
#[cfg(target_arch = "wasm32")]
mod publish_dialog;
#[cfg(target_arch = "wasm32")]
mod qr_scan;
mod quote_source;
#[cfg(target_arch = "wasm32")]
mod recent;
#[cfg(target_arch = "wasm32")]
mod recent_bar;
#[cfg(target_arch = "wasm32")]
mod research_view;
#[cfg(target_arch = "wasm32")]
mod search_input;
#[cfg(target_arch = "wasm32")]
mod selection_menu;
#[cfg(target_arch = "wasm32")]
mod sheaf_chat_view;
mod sheaf_detail;
#[cfg(target_arch = "wasm32")]
mod sheaf_draft_view;
#[cfg(target_arch = "wasm32")]
mod sheaf_links_view;
#[cfg(target_arch = "wasm32")]
mod sheaf_summary_view;
#[cfg(target_arch = "wasm32")]
mod sheaf_table_view;
#[cfg(target_arch = "wasm32")]
mod sheaf_view;
#[cfg(target_arch = "wasm32")]
mod slash_view;
#[cfg(target_arch = "wasm32")]
mod stage_view;
mod state;
#[cfg(target_arch = "wasm32")]
mod text_field;
#[cfg(target_arch = "wasm32")]
mod theme;
#[cfg(target_arch = "wasm32")]
mod toc;
#[cfg(target_arch = "wasm32")]
mod touch_select;
#[cfg(target_arch = "wasm32")]
mod trail_view;
#[cfg(target_arch = "wasm32")]
mod tree_bar;
#[cfg(target_arch = "wasm32")]
mod tree_png;
#[cfg(target_arch = "wasm32")]
mod vault;
mod watch_view;
#[cfg(target_arch = "wasm32")]
mod webmcp;
#[cfg(target_arch = "wasm32")]
mod words_view;

#[cfg(target_arch = "wasm32")]
fn main() {
    use wasm_bindgen::JsCast as _;

    eframe::WebLogger::init(log::LevelFilter::Info).ok();

    wasm_bindgen_futures::spawn_local(async {
        let Some(document) = web_sys::window().and_then(|w| w.document()) else {
            log::error!("document が取得できません");
            return;
        };
        let Some(canvas) = document
            .get_element_by_id("egui_canvas")
            .and_then(|e| e.dyn_into::<web_sys::HtmlCanvasElement>().ok())
        else {
            log::error!("#egui_canvas が見つかりません");
            return;
        };

        let result = eframe::WebRunner::new()
            .start(
                canvas,
                eframe::WebOptions::default(),
                Box::new(|cc| Ok(Box::new(app::PaperReaderApp::new(cc)))),
            )
            .await;
        if let Err(e) = result {
            log::error!("eframe の起動に失敗しました: {e:?}");
            dom::show_fatal_error(
                "解説パネルの起動に失敗しました。ブラウザが WebGL に対応しているか確認してください。",
            );
        }
    });
}

#[cfg(not(target_arch = "wasm32"))]
fn main() {
    eprintln!("このクレートは wasm 専用です。`trunk serve` でビルドしてください。");
}
