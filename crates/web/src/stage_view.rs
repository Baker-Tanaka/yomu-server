//! AI の作業台（#127）: 読んだ論文から糸が 1 本ずつ伸び、左で束になり、結論で結ばれるまでを 1 枚で見せる。
//!
//! - 描くのは本当に起きたこと（agent_runs.rs の記録）だけ。待っているときは、待っていると書く
//! - 箱や枠は使わず、文字と細い罫線だけで組む。動かすのは「読む（題名に線を引く）→ 値が罫線を伝う → 束ねる」だけ
//! - 「動きを減らす」の設定では、動かさずに今の姿を出す

use std::sync::Arc;

use eframe::egui::{
    self, Align, Color32, CornerRadius, Galley, Layout, Painter, Pos2, Rect, RichText, Sense,
    Shape, Stroke, Vec2,
};
use paper_reader_shared::agent_run::{PaperState, Stage, StageCell, StagePaper, lead, stage};
use paper_reader_shared::sheaf::SheafInfo;
use paper_reader_shared::sheaf_body::DraftState;

use crate::agent_runs::Scene;
use crate::theme::{self, Palette};

/// 糸が束まで伸びる・値が罫線を伝う・値が現れる・結ばれる時間（ミリ秒）
const STRAND_MS: f64 = 900.0;
const TRAVEL_MS: f64 = 380.0;
const REVEAL_MS: f64 = 320.0;
const TIE_MS: f64 = 800.0;
/// 書いた値の色が、ふつうの文字の色に戻るまで
const COOL_MS: f64 = 1_400.0;
/// 読んでいるあいだ、糸を光が 1 回通る時間（秒）
const PULSE_SECS: f64 = 1.9;
/// これより狭ければ、値を題名の下に置く
const WIDE: f32 = 620.0;
/// 束を結ぶ所の高さ
const TIE_HEIGHT: f32 = 58.0;

/// 見せたあとの、利用者の操作。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Shown {
    /// 台を出している（下書きの知らせは台が兼ねる）
    pub visible: bool,
    /// 「下書きを確かめる」が押された
    pub review: bool,
}

fn ease(t: f64) -> f32 {
    let t = t.clamp(0.0, 1.0);
    (1.0 - (1.0 - t).powi(4)) as f32
}

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let f = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t) as u8;
    Color32::from_rgb(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
}

/// 作業台を出す（出すものが無ければ何もしない）。
pub fn show(ui: &mut egui::Ui, p: &Palette, info: &SheafInfo, draft: Option<&DraftState>) -> Shown {
    let ctx = ui.ctx().clone();
    let Some(scene) = crate::agent_runs::scene(&ctx, info.id) else {
        return Shown::default();
    };
    let now = stage(
        &scene.timeline,
        scene.cursor.min(f64::from(u32::MAX)) as u32,
    );
    ui.add_space(6.0);
    let review = head(ui, p, &scene, &now, draft);
    ui.add_space(22.0);
    if now.lanes().next().is_some() {
        sheet(ui, p, &scene, &now);
    }
    if now.cells.iter().any(|c| !c.sure) {
        ui.add_space(4.0);
        ui.label(
            RichText::new("点線の値は、引用を原文で確かめられていません")
                .size(theme::caption())
                .color(p.weak),
        );
    }
    skipped(ui, p, &now);
    ui.add_space(24.0);
    let reading = now.papers.iter().any(|x| x.state == PaperState::Reading);
    if scene.playing {
        ctx.request_repaint();
    } else if scene.live && reading && !crate::pdf_guide::reduced_motion() {
        ctx.request_repaint_after(std::time::Duration::from_millis(33));
    }
    Shown {
        visible: true,
        review,
    }
}

/// だれが・どこまで・いま何を。右端に、いまできる操作を 1 つだけ置く。
fn head(
    ui: &mut egui::Ui,
    p: &Palette,
    scene: &Scene,
    now: &Stage,
    draft: Option<&DraftState>,
) -> bool {
    let mut review = false;
    let (done, all) = now.progress();
    // 狭い画面では、名前と本数に重なるので、ボタンを文の下に置く
    let narrow = ui.available_width() < WIDE;
    let ready = draft.is_some() && !scene.playing && !scene.live;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 14.0;
        ui.label(
            RichText::new(&scene.ai)
                .size(theme::title())
                .strong()
                .color(p.strong),
        );
        if all > 0 {
            let text = if done < all {
                format!("{all} 本のうち {done} 本")
            } else {
                format!("{all} 本")
            };
            ui.label(RichText::new(text).size(theme::caption()).color(p.weak));
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if scene.live {
                if scene.inside
                    && theme::quiet_button(ui, "止める")
                        .on_hover_text("ここで止めます。そこまでの下書きは残ります")
                        .clicked()
                {
                    crate::agent_runs::stop(ui.ctx());
                }
                return;
            }
            if theme::quiet_button(ui, "閉じる").clicked() {
                crate::agent_runs::close_stage();
            }
            if ready && !narrow {
                review = theme::primary_button(ui, "下書きを確かめる", true).clicked();
            }
        });
    });
    let summary = draft
        .filter(|_| now.ready && !scene.live)
        .map(|d| d.draft.summary.as_str())
        .filter(|s| !s.is_empty());
    ui.add(
        egui::Label::new(
            RichText::new(if now.ready && draft.is_none() {
                "この回の下書きは、もう片づいています"
            } else {
                summary.unwrap_or(&now.now)
            })
            .size(theme::body())
            .color(p.text),
        )
        .wrap(),
    );
    if ready && narrow {
        ui.add_space(4.0);
        review = theme::primary_button(ui, "下書きを確かめる", true).clicked();
    }
    review
}

/// 1 本の論文の行。
struct Row {
    /// `Stage::papers` の番号
    paper: usize,
    rect: Rect,
    title: Arc<Galley>,
}

/// 表の組み方（すべて画面の座標）。
struct Sheet {
    wide: bool,
    /// 糸の束を置く幅
    gutter: f32,
    left: f32,
    right: f32,
    title_w: f32,
    col_w: f32,
    columns: usize,
}

impl Sheet {
    fn new(rect: Rect, columns: usize, lanes: usize) -> Self {
        let wide = rect.width() >= WIDE;
        let gutter = if wide {
            (28.0 + lanes as f32 * 4.0).clamp(56.0, 96.0)
        } else {
            30.0
        };
        let left = rect.left() + gutter;
        let width = rect.right() - left;
        let title_w = if wide && columns > 0 {
            (width * 0.32).clamp(180.0, 300.0)
        } else {
            width
        };
        let (space, per_line) = if wide {
            (width - title_w - 20.0, columns)
        } else {
            (width, 2)
        };
        Self {
            wide,
            gutter,
            left,
            right: rect.right(),
            title_w,
            col_w: space / per_line.max(1) as f32,
            columns,
        }
    }

    fn value_x(&self, col: usize) -> f32 {
        if self.wide {
            self.left + self.title_w + 20.0 + col as f32 * self.col_w
        } else {
            self.left + (col % 2) as f32 * self.col_w
        }
    }

    /// 狭い画面で、値 1 段の高さ（列の名前と値）。
    fn line_h() -> f32 {
        theme::caption() + theme::body() + 14.0
    }

    /// 束の中での、`k` 本目の糸の位置。上の行ほど外側を通すので、糸どうしは交わらない。
    fn strand_x(&self, k: usize, n: usize) -> f32 {
        let gap = ((self.gutter - 22.0) / n.max(1) as f32).min(4.0);
        self.left - self.gutter + 5.0 + k as f32 * gap
    }
}

fn fit(
    ui: &egui::Ui,
    text: &str,
    size: f32,
    color: Color32,
    width: f32,
    rows: usize,
) -> Arc<Galley> {
    let mut job =
        egui::text::LayoutJob::simple(text.to_string(), theme::body_font(size), color, width);
    job.wrap.max_rows = rows;
    job.wrap.break_anywhere = false;
    ui.painter().layout_job(job)
}

fn sheet(ui: &mut egui::Ui, p: &Palette, scene: &Scene, now: &Stage) {
    let lanes: Vec<(usize, &StagePaper)> = now.lanes().collect();
    let avail = ui.available_rect_before_wrap();
    let sheet = Sheet::new(avail, now.columns.len(), lanes.len());
    let age = |at: u32| scene.cursor - f64::from(at);
    let top = avail.top();
    let head_h = if sheet.wide && sheet.columns > 0 {
        theme::caption() + 14.0
    } else {
        0.0
    };

    // 行の高さを決める
    let mut y = top + head_h;
    let mut rows: Vec<Row> = Vec::with_capacity(lanes.len());
    for (i, paper) in &lanes {
        let color = if paper.read_at.is_some() {
            p.strong
        } else {
            p.weak
        };
        let title = fit(ui, &paper.title, theme::body(), color, sheet.title_w, 2);
        let filled = now.cells.iter().filter(|c| c.row == *i).count();
        let below = if sheet.wide {
            0.0
        } else {
            filled.div_ceil(2) as f32 * Sheet::line_h()
        };
        let min = theme::body() * 2.0 + 24.0;
        let h = (title.size().y + 20.0 + below).max(if sheet.wide { min } else { 0.0 });
        let rect = Rect::from_min_max(Pos2::new(sheet.left, y), Pos2::new(sheet.right, y + h));
        rows.push(Row {
            paper: *i,
            rect,
            title,
        });
        y += h;
    }
    let table_bottom = y;

    // 結論
    let concluded = !now.conclusion.is_empty();
    let text = lead(&now.conclusion);
    let measure = (sheet.right - sheet.left).min(theme::title() * 38.0);
    let words = concluded.then(|| fit(ui, &text, theme::title(), p.strong, measure, 8));
    let below = words
        .as_ref()
        .map_or(10.0, |g| (g.size().y + 34.0).max(TIE_HEIGHT + 12.0));
    let size = Vec2::new(avail.width(), table_bottom - top + below);
    let (rect, area) = ui.allocate_exact_size(size, Sense::hover());
    // 読み上げでは、表を 1 つの長い文にしない（中身は「比較表」で 1 マスずつ読める）
    let (done, all) = now.progress();
    let label = if concluded {
        format!("結論の下書き: {text}")
    } else {
        format!(
            "論文 {all} 本のうち {done} 本を読みました。値 {} 個",
            now.cells.len()
        )
    };
    area.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &label));
    let painter = ui.painter_at(rect.expand(4.0));

    for (j, name) in now.columns.iter().enumerate().filter(|_| sheet.wide) {
        let g = fit(ui, name, theme::caption(), p.weak, sheet.col_w - 14.0, 1);
        painter.galley(Pos2::new(sheet.value_x(j), top), g, p.weak);
    }
    let time = ui.input(|i| i.time);
    let tie = if concluded {
        ease((age(now.conclusion_at) - 100.0) / TIE_MS)
    } else {
        0.0
    };
    for (k, row) in rows.iter().enumerate() {
        let paper = &now.papers[row.paper];
        line(&painter, p, row.rect, paper, age(paper.at));
        title(&painter, p, row, paper, &age);
        let path = strand(&sheet, row, k, rows.len(), table_bottom, tie);
        let look = Look {
            grown: paper.read_at.map(|at| ease(age(at) / STRAND_MS)),
            pulse: (paper.state == PaperState::Reading && scene.live)
                .then(|| ((time / PULSE_SECS).fract()) as f32)
                .filter(|_| !crate::pdf_guide::reduced_motion()),
            color: mix(
                p.accent,
                p.strong,
                0.55 * k as f32 / rows.len().max(2) as f32,
            ),
        };
        draw_strand(&painter, p, &path, &look);
        let mut cells: Vec<&StageCell> = now.cells.iter().filter(|c| c.row == row.paper).collect();
        cells.sort_by_key(|c| c.col);
        for (slot, c) in cells.iter().enumerate() {
            value(ui, &painter, p, &sheet, row, c, slot, now, age(c.at));
        }
    }
    if tie > 0.0 {
        knot(&painter, p, &sheet, rows.len(), table_bottom, tie);
    }
    if let Some(g) = words {
        let shown = ease((age(now.conclusion_at) - TIE_MS * 0.7) / 700.0);
        let at = Pos2::new(sheet.left, table_bottom + 24.0 + (1.0 - shown) * 8.0);
        painter.galley_with_override_text_color(at, g, p.strong.gamma_multiply(shown));
    }
    hover(area, &sheet, &rows, now);
}

/// 行の上の罫線。論文が台に出たとき、左から引く。
fn line(painter: &Painter, p: &Palette, r: Rect, _paper: &StagePaper, age: f64) {
    let t = ease(age / 500.0);
    painter.hline(
        r.left()..=(r.left() + r.width() * t),
        r.top(),
        Stroke::new(1.0, p.card_stroke),
    );
}

/// 題名。読んでいるあいだは、蛍光ペンで線を引く。
fn title(painter: &Painter, p: &Palette, row: &Row, paper: &StagePaper, age: &impl Fn(u32) -> f64) {
    let at = Pos2::new(row.rect.left(), row.rect.top() + 10.0);
    if paper.state == PaperState::Reading {
        let mut left = ease(age(paper.read_at.unwrap_or(paper.at)) / 700.0);
        let lines = row.title.rows.len() as f32;
        for r in &row.title.rows {
            // 1 行目から順に引く
            let t = (left * lines).clamp(0.0, 1.0);
            left -= 1.0 / lines;
            let r = r.rect().translate(at.to_vec2());
            let mark = Rect::from_min_max(
                Pos2::new(r.left() - 3.0, r.top() + 1.0),
                Pos2::new(r.left() - 3.0 + (r.width() + 6.0) * t, r.bottom() - 1.0),
            );
            painter.rect_filled(mark, CornerRadius::same(2), p.accent_soft);
        }
    }
    let shown = ease(age(paper.at) / 400.0);
    let color = if paper.read_at.is_some() {
        p.strong
    } else {
        p.weak
    };
    painter.galley_with_override_text_color(at, row.title.clone(), color.gamma_multiply(shown));
}

/// 論文から束の下までの、糸の通り道。`tie` は結ばれ具合（0〜1）。
fn strand(sheet: &Sheet, row: &Row, k: usize, n: usize, bottom: f32, tie: f32) -> Vec<Pos2> {
    let start = Pos2::new(
        row.rect.left() - 9.0,
        row.rect.top() + 10.0 + theme::body() * 0.6,
    );
    let x = sheet.strand_x(k, n);
    let r = (start.x - x).clamp(2.0, 14.0);
    let mut out = vec![start, Pos2::new(x + r, start.y)];
    // 角を丸く曲げる
    for i in 1..=8 {
        let a = i as f32 / 8.0 * std::f32::consts::FRAC_PI_2;
        out.push(Pos2::new(x + r - r * a.sin(), start.y + r - r * a.cos()));
    }
    out.push(Pos2::new(x, bottom.max(start.y + r)));
    if tie > 0.0 {
        let to = knot_x(sheet) + (k as f32 - (n as f32 - 1.0) / 2.0) * (16.0 / n as f32).min(1.3);
        for i in 1..=16 {
            let u = i as f32 / 16.0;
            let s = u * u * (3.0 - 2.0 * u);
            out.push(Pos2::new(
                x + (to - x) * s * tie,
                bottom + TIE_HEIGHT * 0.6 * u * tie,
            ));
        }
        // 結び目の先は、少しだけ広がる
        let spread = (k as f32 - (n as f32 - 1.0) / 2.0) * (26.0 / n as f32).min(3.0);
        out.push(Pos2::new(
            x + (to - x) * tie + spread * tie,
            bottom + TIE_HEIGHT * tie,
        ));
    }
    out
}

fn knot_x(sheet: &Sheet) -> f32 {
    sheet.left - sheet.gutter + (sheet.gutter - 16.0) / 2.0
}

struct Look {
    /// 伸びた割合（まだ読んでいなければ None）
    grown: Option<f32>,
    /// 光の位置（読んでいるあいだだけ）
    pulse: Option<f32>,
    color: Color32,
}

/// 道のりの `from`〜`to`（0〜1）の部分。
fn part(path: &[Pos2], from: f32, to: f32) -> Vec<Pos2> {
    let total: f32 = path.windows(2).map(|w| w[0].distance(w[1])).sum();
    let (from, to) = (from.max(0.0) * total, to.min(1.0) * total);
    let mut out = Vec::new();
    let mut walked = 0.0;
    for w in path.windows(2) {
        let d = w[0].distance(w[1]);
        let (a, b) = (walked, walked + d);
        walked = b;
        if d <= 0.0 || b < from || a > to {
            continue;
        }
        let at = |s: f32| w[0].lerp(w[1], ((s - a) / d).clamp(0.0, 1.0));
        if out.is_empty() {
            out.push(at(from));
        }
        out.push(at(to));
    }
    out
}

fn draw_strand(painter: &Painter, p: &Palette, path: &[Pos2], look: &Look) {
    let Some(grown) = look.grown else {
        painter.circle_stroke(path[0], 2.5, Stroke::new(1.0, p.control));
        return;
    };
    painter.circle_filled(path[0], 2.5, look.color);
    let body = part(path, 0.0, grown);
    let quiet = if look.pulse.is_some() { 0.45 } else { 0.85 };
    painter.add(Shape::line(
        body,
        Stroke::new(1.3, look.color.gamma_multiply(quiet)),
    ));
    if let Some(at) = look.pulse.filter(|_| grown >= 1.0) {
        // 光の尾。先へ行くほど明るい
        const TAIL: f32 = 0.22;
        const STEPS: usize = 6;
        let head = at * (1.0 + TAIL);
        for i in 0..STEPS {
            let (a, b) = (i as f32 / STEPS as f32, (i + 1) as f32 / STEPS as f32);
            let seg = part(path, head - TAIL * (1.0 - a), head - TAIL * (1.0 - b));
            if seg.len() > 1 && head - TAIL * (1.0 - a) < 1.0 {
                painter.add(Shape::line(
                    seg,
                    Stroke::new(2.0, look.color.gamma_multiply(b)),
                ));
            }
        }
    }
}

/// 束を結ぶ 2 本の線。
fn knot(painter: &Painter, p: &Palette, sheet: &Sheet, n: usize, bottom: f32, tie: f32) {
    let t = ((tie - 0.7) / 0.3).clamp(0.0, 1.0);
    let half = ((n as f32 * 1.3).min(16.0) / 2.0 + 4.0) * t;
    let (x, y) = (knot_x(sheet), bottom + TIE_HEIGHT * 0.6);
    for dy in [-2.0, 2.0] {
        painter.hline((x - half)..=(x + half), y + dy, Stroke::new(1.6, p.strong));
    }
}

/// 値。光が罫線を伝って列に届いてから、左から現れる。
#[allow(clippy::too_many_arguments)]
fn value(
    ui: &egui::Ui,
    painter: &Painter,
    p: &Palette,
    sheet: &Sheet,
    row: &Row,
    c: &StageCell,
    slot: usize,
    now: &Stage,
    age: f64,
) {
    let ink = if c.sure { p.strong } else { p.text };
    let x = sheet.value_x(if sheet.wide { c.col } else { slot });
    if sheet.wide && age < TRAVEL_MS {
        let t = ease(age / TRAVEL_MS);
        let from = row.rect.left();
        let head = from + (x + 24.0 - from) * t;
        painter.hline(
            (head - 70.0).max(from)..=head,
            row.rect.top(),
            Stroke::new(1.6, if c.sure { p.accent } else { p.warn }),
        );
    }
    let start = if sheet.wide { TRAVEL_MS * 0.8 } else { 0.0 };
    let shown = ease((age - start) / REVEAL_MS);
    if shown <= 0.0 {
        return;
    }
    let width = sheet.col_w - 14.0;
    let mut at = Pos2::new(x, row.rect.top() + 10.0);
    if !sheet.wide {
        at.y += row.title.size().y + 6.0 + (slot / 2) as f32 * Sheet::line_h();
        let name = fit(ui, &now.columns[c.col], theme::caption(), p.weak, width, 1);
        painter.galley_with_override_text_color(at, name, p.weak.gamma_multiply(shown));
        at.y += theme::caption() + 4.0;
    }
    let rows = if sheet.wide { 2 } else { 1 };
    let g = fit(ui, &c.value, theme::body(), ink, width, rows);
    let r = Rect::from_min_size(at, g.size());
    let warm = (1.0 - (age - start) / COOL_MS).clamp(0.0, 1.0) as f32;
    let color = mix(ink, if c.sure { p.accent } else { p.warn }, warm);
    let clip = Rect::from_min_max(
        r.min - Vec2::splat(2.0),
        Pos2::new(r.left() + (r.width() + 4.0) * shown, r.bottom() + 5.0),
    );
    let clipped = painter.with_clip_rect(clip.intersect(painter.clip_rect()));
    clipped.galley_with_override_text_color(at, g, color);
    if !c.sure {
        // 色だけに頼らず、確かめられていない値には点線を引く
        clipped.extend(Shape::dashed_line(
            &[
                Pos2::new(r.left(), r.bottom() + 2.0),
                Pos2::new(r.right(), r.bottom() + 2.0),
            ],
            Stroke::new(1.0, p.warn.gamma_multiply(0.8)),
            2.0,
            3.0,
        ));
    }
}

fn hover(area: egui::Response, sheet: &Sheet, rows: &[Row], now: &Stage) {
    let Some(at) = area.hover_pos() else { return };
    let Some(row) = rows.iter().find(|r| r.rect.contains(at)) else {
        return;
    };
    let title = &now.papers[row.paper].title;
    let cell = now.cells.iter().find(|c| {
        let x = sheet.value_x(c.col);
        sheet.wide && c.row == row.paper && (x..x + sheet.col_w).contains(&at.x)
    });
    match cell {
        Some(c) => {
            let mark = if c.sure {
                "引用が原文と一致しました"
            } else {
                "引用を原文で確かめられていません"
            };
            area.on_hover_text(format!(
                "{title}\n{}: {}\n{mark}",
                now.columns[c.col], c.value
            ));
        }
        None => {
            area.on_hover_text(title);
        }
    }
}

/// 見送った論文は 1 行にまとめ、開くと理由を出す。
fn skipped(ui: &mut egui::Ui, p: &Palette, now: &Stage) {
    let n = now.skipped().count();
    if n == 0 {
        return;
    }
    ui.add_space(8.0);
    egui::CollapsingHeader::new(
        RichText::new(format!("見送った論文 {n} 本"))
            .size(theme::caption())
            .color(p.weak),
    )
    .id_salt("stage_skipped")
    .show(ui, |ui| {
        for x in now.skipped() {
            ui.add(
                egui::Label::new(RichText::new(&x.title).size(theme::body()).color(p.text)).wrap(),
            );
            if !x.reason.is_empty() {
                ui.add(
                    egui::Label::new(
                        RichText::new(&x.reason)
                            .size(theme::caption())
                            .color(p.weak),
                    )
                    .wrap(),
                );
            }
            ui.add_space(6.0);
        }
    });
}
