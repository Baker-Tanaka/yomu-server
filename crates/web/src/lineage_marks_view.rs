//! 系統図の凡例と、その言葉・色・形を直す欄（#129）。
//!
//! - 凡例の場所がそのまま直す欄になる（持ち主だけ）。保存するまで図は変わらない
//! - 論文に付ける印は、選んだ論文のカードの [`picker`] で選ぶ（すぐ保存する）

use std::cell::RefCell;

use eframe::egui::{self, Color32, Pos2, RichText, Vec2};
use paper_reader_shared::lineage::{
    LineageChart, LinkKind, MAX_MARK_CHARS, MAX_MARKS, Mark, MarkShape, hex, lane_color, link_name,
    parse_color,
};
use paper_reader_shared::lineage_marks::{new_mark_id, next_color, without_mark};

use crate::text_field::TextField;
use crate::theme::{self, Palette};

thread_local! {
    /// 直している途中の図（系統図の番号と中身）
    static DRAFT: RefCell<Option<(i64, LineageChart)>> = const { RefCell::new(None) };
}

fn color_of(m: &Mark) -> Color32 {
    theme::shared_rgb(parse_color(&m.color).unwrap_or((110, 120, 140)))
}

/// 印を描く。
pub fn paint(
    painter: &egui::Painter,
    at: Pos2,
    r: f32,
    m: &Mark,
    fade: impl Fn(Color32) -> Color32,
) {
    let color = fade(color_of(m));
    let corners = m.shape.corners(at.x, at.y, r);
    if corners.is_empty() {
        painter.circle_filled(at, r, color);
    } else {
        let points = corners.iter().map(|&(x, y)| Pos2::new(x, y)).collect();
        painter.add(egui::Shape::convex_polygon(
            points,
            color,
            egui::Stroke::NONE,
        ));
    }
}

/// 印と言葉（凡例・カード）。
fn mark_label(ui: &mut egui::Ui, p: &Palette, m: &Mark) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(theme::caption()), egui::Sense::hover());
        paint(ui.painter(), rect.center(), 4.5, m, |c| c);
        ui.label(RichText::new(&m.name).size(theme::caption()).color(p.text));
    });
}

fn caption(ui: &mut egui::Ui, p: &Palette, text: &str) {
    ui.label(RichText::new(text).size(theme::caption()).color(p.weak));
}

/// 凡例。直しているあいだは、同じ場所が編集の欄になる。保存を押したら、直した図を返す。
pub fn legend(
    ui: &mut egui::Ui,
    p: &Palette,
    id: i64,
    chart: &LineageChart,
    mine: bool,
) -> Option<LineageChart> {
    let draft = DRAFT
        .with(|d| d.borrow().clone())
        .filter(|d| d.0 == id && mine);
    if let Some((_, draft)) = draft {
        return editor(ui, p, id, draft);
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        for m in &chart.marks {
            mark_label(ui, p, m);
        }
        for k in LinkKind::ALL {
            let line = match k {
                LinkKind::Direct => "──",
                LinkKind::Inferred => "- - -",
                LinkKind::Reuse => "·····",
            };
            caption(ui, p, &format!("{line} {}", link_name(chart, k)));
        }
        caption(ui, p, "点線の枠 = つながりが分からないもの");
        if mine && theme::quiet_button(ui, "言葉と色を変える").clicked() {
            DRAFT.with(|d| *d.borrow_mut() = Some((id, chart.clone())));
        }
    });
    None
}

fn color_button(ui: &mut egui::Ui, rgb: (u8, u8, u8), name: &str) -> Option<String> {
    let mut c = [rgb.0, rgb.1, rgb.2];
    let resp = ui.color_edit_button_srgb(&mut c);
    theme::named(resp, name)
        .changed()
        .then(|| hex((c[0], c[1], c[2])))
}

fn editor(ui: &mut egui::Ui, p: &Palette, id: i64, mut c: LineageChart) -> Option<LineageChart> {
    let mut saved = None;
    let mut close = false;
    ui.add_space(4.0);
    theme::section_title(ui, "論文に付ける印");
    let mut remove = None;
    for (i, m) in c.marks.iter_mut().enumerate() {
        ui.horizontal_wrapped(|ui| {
            let rgb = parse_color(&m.color).unwrap_or_default();
            if let Some(color) = color_button(ui, rgb, &format!("印 {} の色", i + 1)) {
                m.color = color;
            }
            egui::ComboBox::from_id_salt(("mark_shape", i))
                .selected_text(m.shape.label())
                .width(76.0)
                .show_ui(ui, |ui| {
                    for s in MarkShape::ALL {
                        ui.selectable_value(&mut m.shape, s, s.label());
                    }
                });
            ui.add(
                TextField::singleline(&mut m.name)
                    .id_salt(("mark_name", i))
                    .hint_text("例: 量産ずみ")
                    .char_limit(MAX_MARK_CHARS)
                    .desired_width(200.0),
            );
            if theme::subtle_button(ui, "外す")
                .on_hover_text("この印をなくします。付いていた論文は残り、印なしになります")
                .clicked()
            {
                remove = Some(m.id.clone());
            }
        });
    }
    if let Some(m) = remove {
        c = without_mark(&c, &m);
    }
    if c.marks.is_empty() {
        caption(
            ui,
            p,
            "印はありません。量産ずみ・試作・計算だけ、のように自由に決められます",
        );
    }
    if c.marks.len() < MAX_MARKS && theme::subtle_button(ui, "＋ 印を足す").clicked() {
        let m = Mark {
            id: new_mark_id(&c),
            color: next_color(&c.marks),
            ..Default::default()
        };
        c.marks.push(m);
    }
    ui.add_space(10.0);
    theme::section_title(ui, "線の言葉");
    for (k, line) in LinkKind::ALL.into_iter().zip(["実線", "破線", "点線"]) {
        ui.horizontal(|ui| {
            caption(ui, p, line);
            ui.add(
                TextField::singleline(c.link_names.get_mut(k))
                    .id_salt(("link_name", line))
                    .hint_text(k.label())
                    .char_limit(MAX_MARK_CHARS)
                    .desired_width(240.0),
            );
        });
    }
    ui.add_space(10.0);
    theme::section_title(ui, "系統の色");
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        for i in 0..c.lanes.len() {
            let name = c.lanes[i].name.clone();
            if let Some(color) = color_button(ui, lane_color(&c, i), &format!("{name} の色")) {
                c.lanes[i].color = color;
            }
            ui.label(RichText::new(name).size(theme::caption()).color(p.text));
        }
    });
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        let ready = c.marks.iter().all(|m| !m.name.trim().is_empty());
        if theme::primary_button(ui, "保存", ready).clicked() {
            saved = Some(c.clone());
        }
        close = theme::subtle_button(ui, "やめる").clicked();
        if !ready {
            caption(ui, p, "印の言葉を入れてください");
        }
    });
    DRAFT.with(|d| *d.borrow_mut() = (!close).then_some((id, c)));
    saved
}

/// 保存できたら、直す欄を閉じる。
pub fn close_editor() {
    DRAFT.with(|d| *d.borrow_mut() = None);
}

/// 選んだ論文の印。持ち主なら選び直せて、変えたら新しい図を返す。
pub fn picker(
    ui: &mut egui::Ui,
    p: &Palette,
    chart: &LineageChart,
    i: usize,
    mine: bool,
) -> Option<LineageChart> {
    let paper = &chart.papers[i];
    let current = paper_reader_shared::lineage::mark_of(chart, paper);
    if !mine || chart.marks.is_empty() {
        if let Some(m) = current {
            mark_label(ui, p, m);
        }
        return None;
    }
    let mut mark = paper.mark.clone();
    egui::ComboBox::from_id_salt("lineage_paper_mark")
        .selected_text(current.map_or("印なし", |m| m.name.as_str()))
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut mark, String::new(), "印なし");
            for m in &chart.marks {
                ui.selectable_value(&mut mark, m.id.clone(), &m.name);
            }
        });
    (mark != paper.mark).then(|| {
        let mut next = chart.clone();
        next.papers[i].mark = mark;
        next
    })
}
