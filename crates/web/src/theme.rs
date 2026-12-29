//! 解説ペイン（egui）の配色と、カード・チップ・ボタンなどの共通部品。
//!
//! 色は論文ペインの paper.css（--paper-bg など）となじむように合わせている。

use eframe::egui::{
    self, Color32, CornerRadius, FontId, Margin, RichText, Stroke, TextStyle, Theme, Vec2,
};
use paper_reader_shared::design::{self, TextSize};

/// 付箋の色（本文の paper.css の .pr-bookmark と同じ琥珀色。ライト・ダークのどちらでも読める）
pub const BOOKMARK: Color32 = Color32::from_rgb(0xe0, 0x8a, 0x00);

/// 配色。
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    /// ペインの背景
    pub bg: Color32,
    /// カードの背景
    pub card: Color32,
    pub card_stroke: Color32,
    pub text: Color32,
    pub strong: Color32,
    pub weak: Color32,
    /// 飾りの線・無効の部品（文字には使わない）
    pub faint: Color32,
    /// 部品の形を示す色（オフのスイッチの地など。3:1 以上）
    pub control: Color32,
    pub accent: Color32,
    /// アクセントの薄い背景（選択中のタブ、チップなど）
    pub accent_soft: Color32,
    /// アクセント色の上に置く文字
    pub on_accent: Color32,
    pub ok: Color32,
    pub error: Color32,
    pub error_soft: Color32,
    /// 注意（消えない・公開される など）
    pub warn: Color32,
    pub warn_soft: Color32,
    /// 単語・英文の色
    pub word: Color32,
    pub word_soft: Color32,
    pub sentence: Color32,
    pub sentence_soft: Color32,
}

const fn hex(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

/// shared が決めた色（系統図の系統・実機の印。SVG に書き出す色と同じにする）。
pub fn shared_rgb((r, g, b): (u8, u8, u8)) -> Color32 {
    Color32::from_rgb(r, g, b)
}

/// 暗くした PDF のページの地（shared の pdf_render::darken の地と同じ明るさ。描く前の空のページに使う）
pub const PDF_DARK_PAGE: Color32 = Color32::from_rgb(28, 28, 28);

/// shared の design の配色（0xRRGGBB）を egui の色にする。
const fn from_tokens(c: design::Colors) -> Palette {
    Palette {
        bg: hex(c.bg),
        card: hex(c.card),
        card_stroke: hex(c.card_stroke),
        text: hex(c.text),
        strong: hex(c.strong),
        weak: hex(c.weak),
        faint: hex(c.faint),
        control: hex(c.control),
        accent: hex(c.accent),
        accent_soft: hex(c.accent_soft),
        on_accent: hex(c.on_accent),
        ok: hex(c.ok),
        error: hex(c.error),
        error_soft: hex(c.error_soft),
        warn: hex(c.warn),
        warn_soft: hex(c.warn_soft),
        word: hex(c.word),
        word_soft: hex(c.word_soft),
        sentence: hex(c.sentence),
        sentence_soft: hex(c.sentence_soft),
    }
}

/// AI の作業台の色。糸の光が見えるように、配色の設定に関わらず暗くする。
pub struct StageColors {
    pub bg: Color32,
    pub panel: Color32,
    pub line: Color32,
    pub text: Color32,
    pub weak: Color32,
    pub accent: Color32,
    pub ok: Color32,
    pub warn: Color32,
    /// 値の入ったマスの地
    pub cell: Color32,
    pub warn_cell: Color32,
}

pub const STAGE: StageColors = StageColors {
    bg: hex(0x0e1120),
    panel: hex(0x171b2f),
    line: hex(0x2d3352),
    text: hex(0xeceefb),
    weak: hex(0xa0a7c9),
    accent: hex(0x8f9bff),
    ok: hex(0x4fd6a0),
    warn: hex(0xffb45c),
    cell: hex(0x232a52),
    warn_cell: hex(0x33260f),
};

pub const LIGHT: Palette = from_tokens(design::LIGHT);
pub const DARK: Palette = from_tokens(design::DARK);

thread_local! {
    /// スマホの表示か（set_mobile が決める。文字の段と押せる高さが変わる）
    static MOBILE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// 文字の倍率（設定の「解説の文字の大きさ」。1.0 = 既定）
    static TEXT_SCALE: std::cell::Cell<f32> = const { std::cell::Cell::new(1.0) };
}

pub(crate) fn is_mobile() -> bool {
    MOBILE.with(|m| m.get())
}

fn sized(size: TextSize) -> f32 {
    design::scaled_text_size(size, is_mobile(), text_scale())
}

/// 今の文字の倍率。文字に合わせて広げる幅・高さ（サイドバー・入力欄など）にも掛ける。
pub fn text_scale() -> f32 {
    TEXT_SCALE.get().min(design::max_pane_scale(is_mobile()))
}

/// egui の画面の文字の倍率を変える（論文の本文は CSS で別に決める）。
pub fn set_text_scale(ctx: &egui::Context, scale: f32) {
    TEXT_SCALE.set(scale);
    let mobile = is_mobile();
    ctx.all_styles_mut(|style| apply_text_styles(style, mobile));
}

/// 幅の決まった 1 行（スマホの見出し）など、大きくしすぎると入らない所だけ、倍率を `max` までにして描く。
pub fn with_text_scale_up_to<R>(max: f32, add: impl FnOnce() -> R) -> R {
    let scale = TEXT_SCALE.get();
    TEXT_SCALE.set(scale.min(max));
    let r = add();
    TEXT_SCALE.set(scale);
    r
}

/// 文字の段（shared の design::TextSize）。数字を直接書かず、ここの 5 つだけを使う。
pub fn caption() -> f32 {
    sized(TextSize::Caption)
}
pub fn body() -> f32 {
    sized(TextSize::Body)
}
pub fn title() -> f32 {
    sized(TextSize::Title)
}
pub fn heading() -> f32 {
    sized(TextSize::Heading)
}
pub fn display() -> f32 {
    sized(TextSize::Display)
}
/// 押せる部品の高さの下限
pub fn min_touch() -> f32 {
    design::min_touch(is_mobile())
}

/// ボタンの大きさの下限。スマホはアイコンだけのボタンも指で押せる幅にする
fn min_button() -> Vec2 {
    Vec2::new(if is_mobile() { min_touch() } else { 0.0 }, min_touch())
}

pub fn palette(ctx: &egui::Context) -> Palette {
    match ctx.theme() {
        Theme::Dark => DARK,
        Theme::Light => LIGHT,
    }
}

/// ライト・ダークの両方の見た目を設定する（どちらを使うかは ThemePreference で決まる）。
pub fn install(ctx: &egui::Context) {
    for (theme, p) in [(Theme::Light, LIGHT), (Theme::Dark, DARK)] {
        ctx.set_visuals_of(theme, visuals(theme, &p));
        ctx.style_mut_of(theme, |style| {
            style.spacing.item_spacing = Vec2::new(8.0, 7.0);
            style.spacing.button_padding = Vec2::new(10.0, 4.0);
            style.spacing.interact_size.y = design::min_touch(false);
            style.spacing.indent = 16.0;
            apply_text_styles(style, false);
        });
    }
}

/// PC 用とスマホ用で、文字の大きさと押せる範囲を切り替える。
/// スマホでは指で押しやすいよう、ボタンを高く・間隔を広く・文字を少し大きくする。
pub fn set_mobile(ctx: &egui::Context, mobile: bool) {
    MOBILE.with(|m| m.set(mobile));
    ctx.all_styles_mut(|style| {
        let sp = &mut style.spacing;
        if mobile {
            sp.item_spacing = Vec2::new(8.0, 9.0);
            sp.button_padding = Vec2::new(12.0, 8.0);
            sp.icon_width = 20.0;
            sp.icon_width_inner = 12.0;
        } else {
            sp.item_spacing = Vec2::new(8.0, 7.0);
            sp.button_padding = Vec2::new(10.0, 5.0);
            sp.icon_width = 16.0;
            sp.icon_width_inner = 9.0;
        }
        sp.interact_size.y = design::min_touch(mobile);
        // 説明の吹き出しが、スマホの画面からはみ出さない幅
        sp.tooltip_width = if mobile { 300.0 } else { 420.0 };
        apply_text_styles(style, mobile);
    });
}

fn apply_text_styles(style: &mut egui::Style, mobile: bool) {
    for (text_style, font) in style.text_styles.iter_mut() {
        font.size = design::scaled_text_size(
            match text_style {
                TextStyle::Heading => TextSize::Heading,
                TextStyle::Small => TextSize::Caption,
                _ => TextSize::Body,
            },
            mobile,
            text_scale(),
        );
    }
}

fn visuals(theme: Theme, p: &Palette) -> egui::Visuals {
    let mut v = match theme {
        Theme::Dark => egui::Visuals::dark(),
        Theme::Light => egui::Visuals::light(),
    };
    v.panel_fill = p.bg;
    v.window_fill = p.card;
    v.window_stroke = Stroke::new(1.0, p.card_stroke);
    v.window_corner_radius = CornerRadius::same(12);
    v.menu_corner_radius = CornerRadius::same(10);
    v.extreme_bg_color = p.card;
    v.faint_bg_color = p.card;
    v.code.bg_color = p.accent_soft;
    v.hyperlink_color = p.accent;
    v.error_fg_color = p.error;
    v.override_text_color = None;
    v.selection.bg_fill = p.accent.gamma_multiply(0.35);
    v.selection.stroke = Stroke::new(1.5, p.accent);

    let radius = CornerRadius::same(8);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = p.card;
    w.noninteractive.weak_bg_fill = p.card;
    // 区切り線などの飾りは faint（文字には使わない色）
    w.noninteractive.bg_stroke = Stroke::new(1.0, p.faint.gamma_multiply(0.45));
    w.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
    w.noninteractive.corner_radius = radius;

    let (inactive, hovered, active) = match theme {
        Theme::Dark => (hex(0x2c2f36), hex(0x353943), hex(0x40444f)),
        Theme::Light => (hex(0xebe8e2), hex(0xe2ded6), hex(0xd6d1c7)),
    };
    for (wv, fill) in [
        (&mut w.inactive, inactive),
        (&mut w.hovered, hovered),
        (&mut w.active, active),
        (&mut w.open, hovered),
    ] {
        wv.bg_fill = fill;
        wv.weak_bg_fill = fill;
        wv.corner_radius = radius;
        wv.expansion = 0.0;
    }
    // 素の ui.button() も副のボタンと同じ見た目（白地に枠）にする（灰色の塗りと混ざると強弱が分かりにくい）
    w.inactive.weak_bg_fill = p.card;
    w.inactive.bg_stroke = Stroke::new(1.0, p.card_stroke);
    w.inactive.fg_stroke = Stroke::new(1.0, p.text);
    w.hovered.bg_stroke = Stroke::new(1.0, p.accent.gamma_multiply(0.6));
    w.hovered.fg_stroke = Stroke::new(1.5, p.strong);
    w.active.bg_stroke = Stroke::new(1.0, p.accent);
    w.active.fg_stroke = Stroke::new(1.5, p.strong);
    v
}

/// 角丸のカード。
pub fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let p = palette(ui.ctx());
    card_with_stroke(ui, Stroke::new(1.0, p.card_stroke), add)
}

/// 枠の色・太さを変えたカード（選んでいる論文など）。
pub fn card_with_stroke<R>(
    ui: &mut egui::Ui,
    stroke: Stroke,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let p = palette(ui.ctx());
    egui::Frame::new()
        .fill(p.card)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// 押せる角丸のカード（カード全体が押せる。指の位置が分かるよう、ポインタの形を変える）。
pub fn card_button(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) -> egui::Response {
    let p = palette(ui.ctx());
    let response = egui::Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(1.0, p.card_stroke))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        })
        .response
        .interact(egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    // 名前は中の文字から取れるので、押せるボタンであることだけを伝える
    response.widget_info(|| egui::WidgetInfo::new(egui::Role::Button));
    response
}

/// 小さな角丸のラベル（「単語」「cs.CL」など）。
pub fn chip(ui: &mut egui::Ui, text: &str, fg: Color32, bg: Color32) -> egui::Response {
    // 折り返す並びで残りの幅に入らなければ、チップの中で折り返さず次の行に送る
    // （残りが狭いと 1 文字ずつ縦に折り返して潰れるため）
    let width = ui
        .painter()
        .layout_no_wrap(text.to_string(), FontId::proportional(caption()), fg)
        .size()
        .x
        + 14.0;
    let full = ui.max_rect().width();
    // 折り返す並びでは available_width() は行全体の幅を返すので、今の行に残っている幅で比べる
    let left = ui.available_size_before_wrap().x;
    if ui.layout().main_wrap && width > left && left < full - 1.0 {
        ui.end_row();
    }
    egui::Frame::new()
        .fill(bg)
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(7, 2))
        .show(ui, |ui| {
            // 1 行より長いものだけ折り返す
            ui.add(
                egui::Label::new(RichText::new(text).size(caption()).color(fg)).wrap_mode(
                    if width > full {
                        egui::TextWrapMode::Wrap
                    } else {
                        egui::TextWrapMode::Extend
                    },
                ),
            );
        })
        .response
}

/// セクションの見出し（小さめ・太字）。
pub fn section_title(ui: &mut egui::Ui, text: &str) {
    let p = palette(ui.ctx());
    ui.label(RichText::new(text).size(body()).strong().color(p.weak));
}

/// 主要な操作のボタン（アクセント色）。
pub fn primary_button(ui: &mut egui::Ui, text: &str, enabled: bool) -> egui::Response {
    let p = palette(ui.ctx());
    let button = egui::Button::new(RichText::new(text).color(p.on_accent).strong())
        .fill(p.accent)
        .corner_radius(CornerRadius::same(8))
        .min_size(min_button());
    ui.add_enabled(enabled, button)
}

/// 副のボタン（白地に枠線）。主のボタンの隣の、いくつ並べてもよい操作。
pub fn secondary_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    let p = palette(ui.ctx());
    ui.add(
        egui::Button::new(RichText::new(text).size(body()).color(p.text))
            .fill(p.card)
            .stroke(Stroke::new(1.0, p.card_stroke))
            .corner_radius(CornerRadius::same(8))
            .min_size(min_button()),
    )
}

/// 以前の名前（副のボタン）。
pub fn subtle_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    secondary_button(ui, text)
}

/// 控えめなボタン（文字だけ。押せることはポインタと、ホバーの地色で伝える）。
pub fn quiet_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    let p = palette(ui.ctx());
    ui.add(
        egui::Button::new(RichText::new(text).size(body()).color(p.accent))
            .frame_when_inactive(false)
            .corner_radius(CornerRadius::same(8))
            .min_size(min_button()),
    )
    .on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// 破壊的な操作のボタン（赤い文字）。「⋯」メニューと確認の中だけで使う。
pub fn danger_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    let p = palette(ui.ctx());
    ui.add(
        egui::Button::new(RichText::new(text).size(body()).color(p.error))
            .frame_when_inactive(false)
            .corner_radius(CornerRadius::same(8))
            .min_size(min_button()),
    )
}

/// アイコンだけのボタンに、読み上げとテスト用の名前を付ける（アイコンの文字は名前から外れるため）。
pub fn named(response: egui::Response, name: &str) -> egui::Response {
    let enabled = response.enabled();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, name));
    response
}

/// 押せる文字（論文の題名など）を、読み上げソフトに「ボタン」と伝える（名前は文字のまま）。
pub trait MarkButton {
    fn mark_button(self) -> Self;
}

impl MarkButton for egui::Response {
    fn mark_button(self) -> Self {
        self.widget_info(|| egui::WidgetInfo::new(egui::Role::Button));
        self
    }
}

/// カードの「…」（あまり使わない操作と、破壊的な操作をまとめる）。行の最後に置く。
pub fn more_menu(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    let p = palette(ui.ctx());
    let response = ui
        .menu_button(
            RichText::new("…").size(title()).strong().color(p.text),
            |ui| {
                ui.set_min_width(220.0);
                add(ui);
            },
        )
        .response;
    named(response, "ほかの操作").on_hover_text("ほかの操作");
}

/// 設定の 1 行（名前・説明・右端のスイッチ）。行のどこを押しても切り替わる。
/// 変わったら `changed()` が true の Response を返す。
pub fn switch_row(
    ui: &mut egui::Ui,
    on: &mut bool,
    label: &str,
    desc: Option<&str>,
) -> egui::Response {
    let p = palette(ui.ctx());
    let width = ui.available_width();
    let id = ui.next_auto_id();
    let mut response = egui::Frame::new()
        .inner_margin(Margin::symmetric(6, 6))
        .corner_radius(CornerRadius::same(8))
        .show(ui, |ui| {
            ui.set_width(width - 12.0);
            ui.set_min_height(min_touch() - 12.0);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_width((width - 80.0).max(120.0));
                    ui.label(RichText::new(label).size(body()).color(p.strong));
                    if let Some(d) = desc {
                        ui.label(RichText::new(d).size(caption()).color(p.weak));
                    }
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let (rect, _) =
                        ui.allocate_exact_size(Vec2::new(40.0, 24.0), egui::Sense::hover());
                    let t = ui.ctx().animate_bool(id.with("switch"), *on);
                    let track = if *on { p.accent } else { p.control };
                    ui.painter()
                        .rect_filled(rect, CornerRadius::same(12), track);
                    let x = egui::lerp(rect.left() + 12.0..=rect.right() - 12.0, t);
                    ui.painter()
                        .circle_filled(egui::pos2(x, rect.center().y), 9.0, p.card);
                });
            });
        })
        .response
        .interact(egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if response.hovered() {
        ui.painter().rect_filled(
            response.rect,
            CornerRadius::same(8),
            p.accent_soft.gamma_multiply(0.35),
        );
    }
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let state = *on;
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, state, label));
    response
}

/// 空の画面（アイコン・一文・次にすること）。ボタンが押されたら true。
pub fn empty_state(
    ui: &mut egui::Ui,
    icon: &str,
    title: &str,
    hint: &str,
    action: Option<&str>,
) -> bool {
    let p = palette(ui.ctx());
    let mut clicked = false;
    ui.add_space(20.0);
    ui.vertical_centered(|ui| {
        ui.set_max_width(440.0_f32.min(ui.available_width()));
        ui.label(RichText::new(icon).size(display() + 10.0).color(p.weak));
        ui.add_space(4.0);
        ui.label(
            RichText::new(title)
                .size(title_size())
                .strong()
                .color(p.strong),
        );
        if !hint.is_empty() {
            ui.label(RichText::new(hint).size(body()).color(p.weak));
        }
        if let Some(label) = action {
            ui.add_space(8.0);
            clicked = primary_button(ui, label, true).clicked();
        }
    });
    ui.add_space(20.0);
    clicked
}

fn title_size() -> f32 {
    title()
}

/// 初めて来た画面だけに出す説明（「わかった」で閉じると、この端末では二度と出さない）。
/// 補助輪モードのとき（`always`）は閉じるボタンを出さず、いつも出す。
pub fn first_time_tip(ui: &mut egui::Ui, key: &str, text: &str, always: bool) {
    let storage_key = format!("paper-reader.tip.{key}");
    if !always && crate::dom::load_bool(&storage_key, false) {
        return;
    }
    let p = palette(ui.ctx());
    egui::Frame::new()
        .fill(p.accent_soft)
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            // 文は幅いっぱいで折り返し、「わかった」はいつも下の行の左端に置く（位置がばらつかないように）
            ui.add(egui::Label::new(RichText::new(text).size(body()).color(p.text)).wrap());
            if !always && quiet_button(ui, "わかった").clicked() {
                crate::dom::save_bool(&storage_key, true);
            }
        });
    ui.add_space(8.0);
}

/// 注意の帯（消えない・公開される・設定が足りない など）。小さな灰色の文ではなく、色の付いた帯で出す。
pub fn notice(ui: &mut egui::Ui, text: &str) {
    let p = palette(ui.ctx());
    egui::Frame::new()
        .fill(p.warn_soft)
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(text).size(body()).color(p.warn));
        });
}

/// データを削除するボタン（2 段階）。1 回目で「本当に削除／やめる」と注意書きに変わり、「本当に削除」を押した回だけ true。
/// 一覧から外す・公開を取り消すなど、データを削除しない操作は [`confirm_button`] に確認の文言を渡す。
pub fn confirm_delete_button(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    label: &str,
    warning: &str,
    enabled: bool,
) -> bool {
    confirm_button(ui, id_salt, label, "本当に削除", warning, enabled)
}

/// 確認を挟むボタン（2 段階）。1 回目で `confirm_label` と「やめる」・注意書きに変わり、`confirm_label` を押した回だけ true。
/// 状態は egui のメモリに `id_salt` ごとに持つ。押すまで確認を出し続け、この部品を描かなくなったら（画面を離れる・
/// メニューを閉じる）元に戻す。折り返す行の中では、確認を 1 行使って出す（隣のボタンを押しつぶさない）。
pub fn confirm_button(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    label: &str,
    confirm_label: &str,
    warning: &str,
    enabled: bool,
) -> bool {
    let p = palette(ui.ctx());
    let id = ui.scope_id().with(("confirm_delete", id_salt));
    // 最後に描いた回を覚え、間が空いていたら確認をやめる
    let now = ui.ctx().cumulative_pass_nr();
    let armed = ui
        .ctx()
        .data(|d| d.get_temp::<u64>(id))
        .is_some_and(|last| now.saturating_sub(last) <= 2);
    ui.ctx().data_mut(|d| {
        if armed {
            d.insert_temp(id, now);
        } else {
            d.remove::<u64>(id);
        }
    });
    let wraps = ui.layout().is_horizontal() && ui.layout().main_wrap();
    let mut confirmed = false;
    if armed {
        if wraps {
            ui.end_row();
        }
        ui.horizontal_wrapped(|ui| {
            if !warning.is_empty() {
                ui.label(RichText::new(warning).size(body()).color(p.error));
            }
            if ui
                .add(
                    egui::Button::new(RichText::new(confirm_label).size(body()).color(p.on_accent))
                        .fill(p.error)
                        .corner_radius(CornerRadius::same(8)),
                )
                .clicked()
            {
                confirmed = true;
                ui.ctx().data_mut(|d| d.remove::<u64>(id));
            }
            if subtle_button(ui, "やめる").clicked() {
                ui.ctx().data_mut(|d| d.remove::<u64>(id));
            }
        });
        if wraps {
            ui.end_row();
        }
    } else if ui
        .add_enabled_ui(enabled, |ui| danger_button(ui, label))
        .inner
        .clicked()
    {
        ui.ctx().data_mut(|d| d.insert_temp(id, now));
    }
    confirmed
}

/// モーダルの見出し（題名と右上の ✕）。✕ が押されたら true。
/// モーダルのスクロールの外に置き、指でも押しやすいよう ✕ の当たり判定を大きくとる。
pub fn modal_header(
    ui: &mut egui::Ui,
    p: &Palette,
    title: &str,
    can_close: bool,
    hover: &str,
) -> bool {
    let mut close = false;
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(title)
                .size(heading())
                .strong()
                .color(p.strong),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let button = egui::Button::new(RichText::new("✕").size(heading()).color(p.weak))
                .frame(false)
                .min_size(Vec2::splat(min_touch().max(36.0)));
            close = ui
                .add_enabled(can_close, button)
                .on_hover_text(hover)
                .clicked();
        });
    });
    close
}

/// 横並びの切り替え（タブなど）。選ばれたものはアクセント色。
pub fn segmented<T: PartialEq + Copy>(
    ui: &mut egui::Ui,
    value: &mut T,
    options: &[(T, &str)],
) -> bool {
    let p = palette(ui.ctx());
    let mut changed = false;
    egui::Frame::new()
        .fill(match ui.ctx().theme() {
            Theme::Dark => hex(0x232529),
            Theme::Light => hex(0xe9e6df),
        })
        .corner_radius(CornerRadius::same(9))
        .inner_margin(Margin::same(3))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            // 狭い画面では折り返す（横に並べたままだと、画面より広くなって中身ごと右が切れる）
            ui.horizontal_wrapped(|ui| {
                for (opt, label) in options {
                    let selected = *value == *opt;
                    let text = if selected {
                        RichText::new(*label).strong().color(p.strong)
                    } else {
                        RichText::new(*label).color(p.weak)
                    };
                    let button = egui::Button::new(text)
                        .fill(if selected {
                            p.card
                        } else {
                            Color32::TRANSPARENT
                        })
                        .stroke(if selected {
                            Stroke::new(1.0, p.card_stroke)
                        } else {
                            Stroke::NONE
                        })
                        .corner_radius(CornerRadius::same(7))
                        .min_size(Vec2::new(0.0, 24.0));
                    if ui.add(button).clicked() && !selected {
                        *value = *opt;
                        changed = true;
                    }
                }
            });
        });
    changed
}

/// サイドバーの見出し（小さく弱い色の大文字の見出し。Teedy・Obsidian のサイドバーのように）。
pub fn nav_heading(ui: &mut egui::Ui, text: &str) {
    let p = palette(ui.ctx());
    ui.add_space(10.0);
    ui.label(RichText::new(text).size(caption()).strong().color(p.weak));
    ui.add_space(2.0);
}

/// サイドバーの 1 行（アイコン・名前・右端の件数）。選んでいる行は塗りとアクセント色にする。
pub fn nav_item(
    ui: &mut egui::Ui,
    icon: &str,
    label: &str,
    count: Option<usize>,
    selected: bool,
) -> egui::Response {
    let p = palette(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), (body() * 1.9).max(32.0)),
        egui::Sense::click(),
    );
    // 自前で描くので、役割と名前を AccessKit に伝える（読み上げと、名前で押すテスト用。egui_a11y_bridge）
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, label));
    let painter = ui.painter();
    if selected {
        painter.rect_filled(rect, CornerRadius::same(7), p.accent_soft);
    } else if response.hovered() {
        painter.rect_filled(rect, CornerRadius::same(7), p.card);
    }
    let color = if selected { p.accent } else { p.text };
    painter.text(
        rect.left_center() + Vec2::new(12.0, 0.0),
        egui::Align2::LEFT_CENTER,
        icon,
        FontId::proportional(body()),
        if selected { p.accent } else { p.weak },
    );
    painter.text(
        rect.left_center() + Vec2::new(22.0 + body(), 0.0),
        egui::Align2::LEFT_CENTER,
        label,
        FontId::proportional(body()),
        color,
    );
    if let Some(n) = count.filter(|&n| n > 0) {
        painter.text(
            rect.right_center() - Vec2::new(10.0, 0.0),
            egui::Align2::RIGHT_CENTER,
            n.to_string(),
            FontId::proportional(caption()),
            p.weak,
        );
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// 本文用のフォント。
pub fn body_font(size: f32) -> FontId {
    FontId::proportional(size)
}

/// 入力欄を置く。キーボードが出て隠れたら、見える位置まで送る（text_field.rs）。
pub fn add_text_edit(ui: &mut egui::Ui, edit: crate::text_field::TextField<'_>) -> egui::Response {
    ui.add(edit)
}

/// 入力中の部品が見えている範囲の外にあれば、見える位置までスクロールする。
pub fn keep_visible(ui: &egui::Ui, resp: &egui::Response) {
    if resp.has_focus() && !ui.clip_rect().contains_rect(resp.rect) {
        resp.scroll_to_me(Some(egui::Align::Center));
    }
}
