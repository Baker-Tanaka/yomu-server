//! AI の作業台（#127）: 論文から表へ根拠の糸が伸び、値が埋まり、結論になるまでを 1 枚で見せる。
//!
//! - 描くのは本当に起きたこと（agent_runs.rs の記録）だけ。待っているときは、待っていると書く
//! - 終わった作業は、つまみで巻き戻して見直せる。「動きを減らす」の設定では、動かさずに今の姿を出す

use eframe::egui::{
    self, Align2, Color32, CornerRadius, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Vec2,
};
use paper_reader_shared::agent_run::{PaperState, RunPhase, Stage, StageCell, stage};

use paper_reader_shared::sheaf::SheafInfo;

use crate::agent_runs::Scene;
use crate::theme::{self, STAGE};

/// 糸が伸びきるまで・札が出きるまで（ミリ秒）
const THREAD_MS: f64 = 420.0;
const APPEAR_MS: f64 = 260.0;
/// 書いた直後に光らせておく時間
const GLOW_MS: f64 = 900.0;
/// 結論を 1 秒に出す文字数
const CHARS_PER_SEC: f64 = 45.0;
const WIDE: f32 = 620.0;

fn ease(t: f64) -> f32 {
    let t = t.clamp(0.0, 1.0);
    (1.0 - (1.0 - t).powi(3)) as f32
}

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let f = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t) as u8;
    Color32::from_rgb(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
}

/// 作業台を出す（出すものが無ければ何もしない）。
pub fn show(ui: &mut egui::Ui, info: &SheafInfo) {
    let ctx = ui.ctx().clone();
    let Some(scene) = crate::agent_runs::scene(&ctx, info.id) else {
        return;
    };
    let now = stage(
        &scene.timeline,
        scene.cursor.min(f64::from(u32::MAX)) as u32,
    );
    egui::Frame::new()
        .fill(STAGE.bg)
        .corner_radius(CornerRadius::same(12))
        .inner_margin(egui::Margin::symmetric(18, 16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            // 台はいつも暗い。中の部品も暗い配色で描く
            ui.visuals_mut().override_text_color = Some(STAGE.text);
            head(ui, &scene);
            ui.add_space(10.0);
            phases(ui, &now);
            ui.add_space(14.0);
            if !now.papers.is_empty() {
                field(ui, &scene, &now);
            }
            conclusion(ui, &scene, &now);
            foot(ui, &scene, &now);
        });
    ui.add_space(12.0);
    let reading = now.papers.iter().any(|p| p.state == PaperState::Reading);
    if scene.playing {
        ctx.request_repaint();
    } else if scene.live && reading && !crate::pdf_guide::reduced_motion() {
        // 読んでいるあいだの、ゆっくりした明るさの変化
        ctx.request_repaint_after(std::time::Duration::from_millis(40));
    }
}

fn button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(text).size(theme::body()).color(STAGE.text))
            .fill(STAGE.panel)
            .stroke(Stroke::new(1.0, STAGE.line))
            .corner_radius(CornerRadius::same(7))
            .min_size(Vec2::new(0.0, theme::min_touch().max(28.0))),
    )
}

fn head(ui: &mut egui::Ui, scene: &Scene) {
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new(&scene.ai)
                .size(theme::title())
                .strong()
                .color(STAGE.text),
        );
        let time = format!("{} 分 {:02} 秒", scene.took / 60, scene.took % 60);
        ui.label(
            RichText::new(if scene.live {
                "作業中".to_string()
            } else {
                time
            })
            .size(theme::caption())
            .color(STAGE.weak),
        );
        ui.add_space(8.0);
        if scene.live {
            if scene.inside
                && button(ui, "止める")
                    .on_hover_text("ここで止めます。そこまでの下書きは残ります")
                    .clicked()
            {
                crate::agent_runs::stop(ui.ctx());
            }
        } else {
            if button(ui, "はじめから見る").clicked() {
                crate::agent_runs::replay(scene.run);
            }
            if button(ui, "閉じる").clicked() {
                crate::agent_runs::close_stage();
            }
        }
    });
}

/// 通った段階・いまの段階。
fn phases(ui: &mut egui::Ui, now: &Stage) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(6.0);
        for phase in RunPhase::ALL {
            let current = phase == now.phase && !now.reached.is_empty();
            let done = now.reached.contains(&phase) && !current;
            let (fill, line, text) = if current {
                (STAGE.accent, STAGE.accent, STAGE.bg)
            } else if done {
                (Color32::TRANSPARENT, STAGE.ok, STAGE.ok)
            } else {
                (Color32::TRANSPARENT, STAGE.line, STAGE.weak)
            };
            // 色だけに頼らず、済んだものには印を付ける
            let label = if done {
                format!("\u{E182} {}", phase.label())
            } else {
                phase.label().to_string()
            };
            // Frame は折り返しの幅に入らず縦につぶれるので、大きさを決めて自分で描く
            let galley =
                ui.painter()
                    .layout_no_wrap(label, theme::body_font(theme::caption()), text);
            let (r, resp) =
                ui.allocate_exact_size(galley.size() + Vec2::new(20.0, 8.0), Sense::hover());
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, phase.label()));
            ui.painter()
                .rect(r, 12.0, fill, Stroke::new(1.0, line), StrokeKind::Inside);
            ui.painter()
                .galley(r.center() - galley.size() / 2.0, galley, text);
        }
    });
}

/// 札の並び（広い画面は論文が左・表が右、狭い画面は論文の下に表）。
struct Grid {
    origin: Pos2,
    wide: bool,
    paper_w: f32,
    left: f32,
    col_w: f32,
    row_h: f32,
    head_h: f32,
}

impl Grid {
    fn new(width: f32, columns: usize, scale: f32) -> Self {
        let wide = width >= WIDE;
        let paper_w = if wide {
            (width * 0.3).clamp(170.0, 280.0)
        } else {
            width
        };
        let left = if wide { paper_w + 64.0 } else { 0.0 };
        Self {
            origin: Pos2::ZERO,
            wide,
            paper_w,
            left,
            col_w: (width - left) / columns.max(1) as f32,
            row_h: if wide { 40.0 } else { 66.0 } * scale,
            head_h: if columns == 0 { 0.0 } else { 22.0 * scale },
        }
    }

    fn paper(&self, row: usize) -> Rect {
        let y = self.head_h + row as f32 * self.row_h;
        let h = if self.wide {
            self.row_h - 8.0
        } else {
            self.row_h * 0.42
        };
        Rect::from_min_size(self.origin + Vec2::new(0.0, y), Vec2::new(self.paper_w, h))
    }

    fn cell(&self, row: usize, col: usize) -> Rect {
        let paper = self.paper(row);
        let y = if self.wide {
            paper.top()
        } else {
            paper.bottom() + 3.0
        };
        let h = if self.wide {
            paper.height()
        } else {
            self.row_h * 0.42
        };
        Rect::from_min_size(
            Pos2::new(self.origin.x + self.left + col as f32 * self.col_w, y),
            Vec2::new(self.col_w - 6.0, h),
        )
    }
}

/// 札の中の文字（入りきらなければ、末尾を … にする）。
fn clipped(painter: &egui::Painter, r: Rect, align: Align2, text: &str, size: f32, color: Color32) {
    let mut job =
        egui::text::LayoutJob::simple_singleline(text.to_string(), theme::body_font(size), color);
    job.wrap = egui::text::TextWrapping::truncate_at_width((r.width() - 14.0).max(8.0));
    let galley = painter.layout_job(job);
    let x = match align {
        Align2::LEFT_CENTER => r.left() + 8.0,
        _ => r.center().x - galley.size().x / 2.0,
    };
    painter.galley(
        Pos2::new(x, r.center().y - galley.size().y / 2.0),
        galley,
        color,
    );
}

/// `from` から `to` へ、`t`（0〜1）まで伸びた糸。伸びている途中は、先を光らせる。
fn thread(painter: &egui::Painter, from: Pos2, to: Pos2, down: bool, t: f32, color: Color32) {
    if t <= 0.0 {
        return;
    }
    let (a, b) = if down {
        let y = (from.y + to.y) / 2.0;
        (Pos2::new(from.x, y), Pos2::new(to.x, y))
    } else {
        let x = (from.x + to.x) / 2.0;
        (Pos2::new(x, from.y), Pos2::new(x, to.y))
    };
    let at = |u: f32| {
        let v = 1.0 - u;
        let p = |f: f32, a: f32, b: f32, t: f32| {
            v * v * v * f + 3.0 * v * v * u * a + 3.0 * v * u * u * b + u * u * u * t
        };
        Pos2::new(p(from.x, a.x, b.x, to.x), p(from.y, a.y, b.y, to.y))
    };
    const STEPS: usize = 24;
    let points: Vec<Pos2> = (0..=STEPS)
        .map(|i| at(t * i as f32 / STEPS as f32))
        .collect();
    let moving = t < 1.0;
    let width = if moving { 2.0 } else { 1.2 };
    painter.add(egui::Shape::line(points, Stroke::new(width, color)));
    if moving {
        let head = at(t);
        for (r, a) in [(11.0, 0.12), (7.0, 0.25), (3.5, 1.0)] {
            painter.circle_filled(head, r, color.gamma_multiply(a));
        }
    }
}

fn field(ui: &mut egui::Ui, scene: &Scene, now: &Stage) {
    let scale = theme::text_scale().max(1.0);
    let width = ui.available_width();
    let mut grid = Grid::new(width, now.columns.len(), scale);
    let height = grid.head_h + now.papers.len() as f32 * grid.row_h;
    let (rect, area) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    grid.origin = rect.min;
    let painter = ui.painter_at(rect.expand(6.0));
    let age = |at: u32| scene.cursor - f64::from(at);
    for (j, c) in now.columns.iter().enumerate() {
        let r = grid.cell(0, j);
        let head = Rect::from_min_size(
            Pos2::new(r.left(), rect.top()),
            Vec2::new(r.width(), grid.head_h - 4.0),
        );
        clipped(
            &painter,
            head,
            Align2::LEFT_CENTER,
            c,
            theme::caption(),
            STAGE.weak,
        );
    }
    let time = ui.input(|i| i.time);
    for (i, paper) in now.papers.iter().enumerate() {
        let shown = ease(age(paper.at) / APPEAR_MS);
        let r = grid
            .paper(i)
            .translate(Vec2::new((1.0 - shown) * -14.0, 0.0));
        let reading = paper.state == PaperState::Reading;
        let (line, text) = match paper.state {
            PaperState::Reading => (STAGE.accent, STAGE.text),
            PaperState::Read => (mix(STAGE.line, STAGE.accent, 0.45), STAGE.text),
            PaperState::Found => (STAGE.line, STAGE.text),
            PaperState::Skipped => (STAGE.line, STAGE.weak),
        };
        if reading {
            // 読んでいる論文のまわりを、ゆっくり明るくする
            let wave = ((time * 2.2).sin() * 0.5 + 0.5) as f32;
            for k in 1..=4u8 {
                painter.rect_stroke(
                    r.expand(f32::from(k) * 1.6),
                    7.0,
                    Stroke::new(
                        1.6,
                        STAGE
                            .accent
                            .gamma_multiply((0.10 + 0.16 * wave) / f32::from(k)),
                    ),
                    StrokeKind::Outside,
                );
            }
        }
        if paper.state != PaperState::Skipped {
            painter.rect_filled(r, 6.0, STAGE.panel.gamma_multiply(shown));
        }
        painter.rect_stroke(
            r,
            6.0,
            Stroke::new(if reading { 1.8 } else { 1.0 }, line.gamma_multiply(shown)),
            StrokeKind::Inside,
        );
        let title = if paper.state == PaperState::Skipped {
            format!("見送り: {}", paper.title)
        } else {
            paper.title.clone()
        };
        clipped(
            &painter,
            r,
            Align2::LEFT_CENTER,
            &title,
            theme::caption(),
            text.gamma_multiply(shown),
        );
        for j in 0..now.columns.len() {
            if paper.state != PaperState::Skipped {
                painter.rect_stroke(
                    grid.cell(i, j),
                    5.0,
                    Stroke::new(1.0, STAGE.line.gamma_multiply(0.6)),
                    StrokeKind::Inside,
                );
            }
        }
    }
    for c in &now.cells {
        cell(&painter, &grid, c, age(c.at));
    }
    // 結論へ下りる糸
    if !now.conclusion.is_empty() {
        let t = ease(age(now.conclusion_at) / THREAD_MS);
        for j in 0..now.columns.len() {
            let low = now.cells.iter().filter(|c| c.col == j).map(|c| c.row).max();
            if let Some(row) = low {
                let from = grid.cell(row, j).center_bottom();
                let to = Pos2::new(from.x, rect.bottom() + 4.0);
                thread(&painter, from, to, true, t, STAGE.ok.gamma_multiply(0.7));
            }
        }
    }
    let area = area.on_hover_cursor(egui::CursorIcon::Default);
    if let Some(at) = area.hover_pos() {
        let cell = now
            .cells
            .iter()
            .find(|c| grid.cell(c.row, c.col).contains(at));
        let paper = (0..now.papers.len()).find(|&i| grid.paper(i).contains(at));
        if let Some(c) = cell {
            let mark = if c.sure {
                "引用が原文と一致しました"
            } else {
                "引用を原文で確かめられていません"
            };
            area.on_hover_text(format!(
                "{}\n{}: {}\n{mark}",
                now.papers[c.row].title, now.columns[c.col], c.value
            ));
        } else if let Some(i) = paper {
            area.on_hover_text(&now.papers[i].title);
        }
    }
}

fn cell(painter: &egui::Painter, grid: &Grid, c: &StageCell, age: f64) {
    let (paper, r) = (grid.paper(c.row), grid.cell(c.row, c.col));
    let color = if c.sure { STAGE.accent } else { STAGE.warn };
    let t = ease(age / THREAD_MS);
    let (from, to) = if grid.wide {
        (paper.right_center(), r.left_center())
    } else {
        (Pos2::new(r.center().x, paper.bottom()), r.center_top())
    };
    // 伸びきった糸は、論文にいちばん近い列だけ残す（重なって読めなくならないように）
    if t < 1.0 || c.col == 0 || !grid.wide {
        let keep = if t < 1.0 { 1.0 } else { 0.55 };
        thread(painter, from, to, !grid.wide, t, color.gamma_multiply(keep));
    }
    let shown = ease((age - THREAD_MS * 0.8) / APPEAR_MS);
    if shown <= 0.0 {
        return;
    }
    let glow = (1.0 - (age - THREAD_MS) / GLOW_MS).clamp(0.0, 1.0) as f32;
    let box_ = r.expand(3.0 * glow * shown);
    let fill = if c.sure { STAGE.cell } else { STAGE.warn_cell };
    painter.rect_filled(
        box_,
        5.0,
        mix(fill, color, 0.35 * glow).gamma_multiply(shown),
    );
    painter.rect_stroke(
        box_,
        5.0,
        Stroke::new(1.2, color.gamma_multiply(shown)),
        StrokeKind::Inside,
    );
    let text = if c.sure {
        c.value.clone()
    } else {
        format!("{} ?", c.value)
    };
    let ink = if c.sure { STAGE.text } else { STAGE.warn };
    clipped(
        painter,
        box_,
        Align2::CENTER_CENTER,
        &text,
        theme::caption(),
        ink.gamma_multiply(shown),
    );
}

fn conclusion(ui: &mut egui::Ui, scene: &Scene, now: &Stage) {
    if now.conclusion.is_empty() {
        return;
    }
    let age = scene.cursor - f64::from(now.conclusion_at) - THREAD_MS;
    let n = (age.max(0.0) / 1_000.0 * CHARS_PER_SEC) as usize;
    let text: String = if crate::pdf_guide::reduced_motion() || (!scene.live && !scene.playing) {
        now.conclusion.clone()
    } else {
        now.conclusion.chars().take(n).collect()
    };
    ui.add_space(6.0);
    egui::Frame::new()
        .fill(STAGE.panel)
        .stroke(Stroke::new(1.2, STAGE.ok.gamma_multiply(0.8)))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(egui::Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new("結論の下書き")
                    .size(theme::caption())
                    .color(STAGE.weak),
            );
            ui.add(
                egui::Label::new(RichText::new(text).size(theme::body()).color(STAGE.text)).wrap(),
            );
        });
}

fn foot(ui: &mut egui::Ui, scene: &Scene, now: &Stage) {
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        if scene.live && !scene.playing {
            ui.add(egui::Spinner::new().size(theme::body()).color(STAGE.accent));
        }
        ui.add(
            egui::Label::new(
                RichText::new(&now.now)
                    .size(theme::body())
                    .color(STAGE.text),
            )
            .wrap(),
        );
    });
    if scene.live || scene.end <= 0.0 {
        return;
    }
    let mut at = scene.cursor.min(scene.end);
    ui.spacing_mut().slider_width = ui.available_width() - 8.0;
    let slider = egui::Slider::new(&mut at, 0.0..=scene.end)
        .show_value(false)
        .trailing_fill(true);
    let r = theme::named(ui.add(slider), "作業を巻き戻す");
    if r.changed() {
        crate::agent_runs::seek(at);
    }
}
