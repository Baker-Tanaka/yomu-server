//! 右ペインの「解説」タブ: 選んだ文の引用・辞書・AI の解説・チャット・端末の LLM（実験）。
//! 読んでいる間の主役なので、上から「選んだ文 → 解説 → 関連の操作」の順に並べる。

use super::*;

impl PaperReaderApp {
    // ───────────── 解説タブ ─────────────

    pub(super) fn explain_button_at_right(&mut self, ui: &mut egui::Ui) {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if theme::primary_button(ui, "解説する", true).clicked() {
                state::start_explain(&self.shared, ui.ctx(), false);
            }
        });
    }

    pub(super) fn explain_tab(&mut self, ui: &mut egui::Ui) {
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
            // 選んだ文は箱にせず、薄い地の引用として解説の上に置く（枠が 2 重にならないように）
            selection_quote(ui, &p, |ui| {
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
    pub(super) fn local_llm_card(
        &mut self,
        ui: &mut egui::Ui,
        p: &Palette,
        sel: &dom::SelectionInfo,
    ) {
        use crate::local_llm::{self, LocalPhase};
        let local = self.shared.borrow().local.clone();
        let ctx = ui.ctx().clone();
        theme::card(ui, |ui| {
            ui.horizontal(|ui| {
                theme::section_title(ui, "\u{E7A0} 端末の LLM（実験）");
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

    pub(super) fn explain_card(&mut self, ui: &mut egui::Ui, p: &Palette) {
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
                                "記号の意味と式の読み解きを出します"
                            }
                            ExplainStyle::Standard => "和訳・文構造・文法を出します",
                            ExplainStyle::Academic => "概念や背景を出します",
                        })
                        .size(crate::theme::body())
                        .color(p.weak),
                    );
                }
                ExplainPhase::Connecting => {
                    // 最初の文字が届くまで、これから出る形（見出しと 2 行）を先に見せる
                    explain_skeleton(ui, p, "解説を準備中…");
                }
                ExplainPhase::Queued => {
                    explain_skeleton(
                        ui,
                        p,
                        "順番待ち中…（LLM がほかの処理をしています。自動で始まります）",
                    );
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
                    "\u{E16C} 続けて質問する"
                } else {
                    "\u{E16C} 会話の続きを表示"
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
                    &mut auto.sentences,
                    RichText::new("選んだらすぐ解説").size(crate::theme::body()),
                )
                .on_hover_text(
                    "英文・数式を選んだら、押さなくても解説を始めます（\u{E272} でも変えられます）",
                )
                .changed()
            {
                self.shared.borrow_mut().set_auto_explain(auto);
            }
        });
    }

    /// 解説に添えた知識（RAG）の用語。
    pub(super) fn knowledge_used(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let terms: Vec<String> = {
            let s = self.shared.borrow();
            s.explain.knowledge.iter().map(|k| k.term.clone()).collect()
        };
        if terms.is_empty() {
            return;
        }
        ui.label(
            RichText::new(format!("\u{E758} 参考にした知識: {}", terms.join("、")))
                .size(crate::theme::caption())
                .color(p.weak),
        )
        .on_hover_text("登録した知識のうち、この対象に近いものを AI に添えました（\u{E272} の「知識」で確認・削除できます）");
    }

    /// 「📚 知識に登録」と、その結果。
    pub(super) fn knowledge_add_row(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let phase = self.shared.borrow().explain.knowledge_add.clone();
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| match &phase {
            state::KnowledgeAddPhase::Idle | state::KnowledgeAddPhase::Error(_) => {
                if theme::subtle_button(ui, "\u{E758} 知識に登録")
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
                    RichText::new(format!("\u{E758} 「{term}」を知識に登録しました"))
                        .size(crate::theme::caption())
                        .color(p.ok),
                );
            }
        });
    }

    /// 設定画面の、登録した知識の一覧。
    pub(super) fn knowledge_settings(&mut self, ui: &mut egui::Ui, p: &Palette) {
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
            // 見出し（知識（RAG））はこの上にあるので、ここは件数だけにする
            Some(l) => format!("登録した知識 {count} / {} 件", l.max),
            None => "登録した知識".to_string(),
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
                            "まだありません。解説の下の「\u{E758} 知識に登録」で、AI が用語と要点を整理して保存します",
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
    pub(super) fn markdown_with_math(&mut self, ui: &mut egui::Ui, markdown: &str) {
        CommonMarkViewer::new()
            .render_math_fn(Some(&math_view::show))
            .show(
                ui,
                &mut self.markdown_cache,
                &normalize_math_delimiters(markdown),
            );
    }

    /// 解説の本文。スラッシュリーディングの節は専用の表示にする（読み替えられない形なら Markdown のまま）。
    pub(super) fn explanation_view(
        &mut self,
        ui: &mut egui::Ui,
        p: &Palette,
        markdown: &str,
        running: bool,
    ) {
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
    pub(super) fn grammar_chips(&mut self, ui: &mut egui::Ui, p: &Palette) {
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
}

/// 選んだ文・語の引用（薄い地に左の線）。解説のカードの上に置く。
pub(super) fn selection_quote(ui: &mut egui::Ui, p: &Palette, add: impl FnOnce(&mut egui::Ui)) {
    let response = egui::Frame::new()
        .fill(p.accent_soft.gamma_multiply(0.55))
        .corner_radius(egui::CornerRadius::same(10))
        .inner_margin(egui::Margin {
            left: 16,
            right: 12,
            top: 10,
            bottom: 10,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        })
        .response;
    let r = response.rect;
    ui.painter().rect_filled(
        egui::Rect::from_min_max(
            r.left_top() + egui::vec2(0.0, 6.0),
            egui::pos2(r.left() + 3.0, r.bottom() - 6.0),
        ),
        egui::CornerRadius::same(2),
        p.accent,
    );
}

/// 解説の最初の文字が届くまでの骨組み（見出しと 2 行分の帯を、ゆっくり明滅させる）。
fn explain_skeleton(ui: &mut egui::Ui, p: &Palette, status: &str) {
    let t = ui.input(|i| i.time) as f32;
    let alpha = 0.55 + 0.25 * (t * 2.4).sin();
    let fill = p.card_stroke.gamma_multiply(alpha);
    let width = ui.available_width();
    for (i, w) in [0.28_f32, 0.92, 0.7].into_iter().enumerate() {
        let h = if i == 0 { 18.0 } else { 12.0 };
        let (rect, _) = ui.allocate_exact_size(egui::vec2(width * w, h), egui::Sense::hover());
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(4), fill);
        ui.add_space(if i == 0 { 8.0 } else { 4.0 });
    }
    ui.horizontal(|ui| {
        ui.spinner();
        ui.label(
            RichText::new(status)
                .size(crate::theme::caption())
                .color(p.weak),
        );
    });
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(60));
}
