//! 論文ツリー・読み進めた道すじを PNG にして保存する（#78）。
//!
//! 行の組み立ては `paper_reader_shared::tree_image`（単体テストあり）。ここでは見えない Canvas 2D に描き、
//! data URL の a 要素（download 属性）で保存させる。画面のテーマによらず、白地に黒の文字で描く（貼って共有しやすいように）。

use paper_reader_shared::tree_image::Line;
use wasm_bindgen::JsCast;

/// 1 行の高さ（CSS px）
const ROW_H: f64 = 44.0;
/// 1 段の字下げ
const INDENT: f64 = 24.0;
/// 余白
const PAD: f64 = 24.0;
/// 見出しの高さ
const HEAD_H: f64 = 40.0;
/// 描く行の上限（Safari の canvas の大きさの上限に収める）
const MAX_ROWS: usize = 300;
/// 描く面積の上限（iOS Safari の canvas は約 1,670 万ピクセルまで）
const MAX_AREA: f64 = 16_000_000.0;
const FONT: &str = "'Hiragino Sans','Noto Sans JP','Yu Gothic',system-ui,sans-serif";

/// `lines` を PNG にして `file_name` で保存する。失敗したら画面に出す文。
pub fn save(heading: &str, lines: &[Line], file_name: &str) -> Result<(), String> {
    let fail =
        |_| "画像を作れませんでした（このブラウザでは保存できないかもしれません）".to_string();
    let doc = web_sys::window()
        .and_then(|w| w.document())
        .ok_or("画像を作れませんでした")?;
    let canvas: web_sys::HtmlCanvasElement = doc
        .create_element("canvas")
        .map_err(fail)?
        .dyn_into()
        .map_err(|_| "画像を作れませんでした".to_string())?;
    let cx: web_sys::CanvasRenderingContext2d = canvas
        .get_context("2d")
        .map_err(fail)?
        .ok_or("画像を作れませんでした")?
        .dyn_into()
        .map_err(|_| "画像を作れませんでした".to_string())?;

    let shown = &lines[..lines.len().min(MAX_ROWS)];
    let rest = lines.len() - shown.len();

    // 幅は一番長い行に合わせる
    let mut width: f64 = 480.0;
    cx.set_font(&format!("bold 18px {FONT}"));
    width = width.max(text_w(&cx, heading) + PAD * 2.0);
    for l in shown {
        cx.set_font(&title_font(l));
        let w = text_w(&cx, &format!("{} {}", l.mark, l.title));
        width = width.max(PAD * 2.0 + l.depth as f64 * INDENT + w);
    }
    let width = width.min(2400.0);
    let extra = if rest > 0 { ROW_H } else { 0.0 };
    let height = PAD * 2.0 + HEAD_H + shown.len() as f64 * ROW_H + extra;
    let scale = 2.0_f64.min((MAX_AREA / (width * height)).sqrt());
    canvas.set_width((width * scale) as u32);
    canvas.set_height((height * scale) as u32);
    cx.scale(scale, scale).map_err(fail)?;

    cx.set_fill_style_str("#ffffff");
    cx.fill_rect(0.0, 0.0, width, height);
    cx.set_text_baseline("alphabetic");
    cx.set_fill_style_str("#111111");
    cx.set_font(&format!("bold 18px {FONT}"));
    cx.fill_text(heading, PAD, PAD + 22.0).map_err(fail)?;

    // 各段の最後の行の下端（枝の線をそこから引く）
    let mut last_bottom: Vec<f64> = Vec::new();
    for (i, l) in shown.iter().enumerate() {
        let top = PAD + HEAD_H + i as f64 * ROW_H;
        let x = PAD + l.depth as f64 * INDENT;
        let alpha = if l.dimmed { 0.3 } else { 1.0 };
        cx.set_global_alpha(alpha);
        if l.depth > 0 {
            let from = last_bottom.get(l.depth - 1).copied().unwrap_or(top);
            let lx = x - INDENT + 6.0;
            cx.set_stroke_style_str("#b0b0b0");
            cx.set_line_width(1.0);
            cx.begin_path();
            cx.move_to(lx, from);
            cx.line_to(lx, top + 14.0);
            cx.line_to(x - 4.0, top + 14.0);
            cx.stroke();
        }
        last_bottom.truncate(l.depth);
        last_bottom.push(top + 40.0);
        cx.set_font(&title_font(l));
        cx.set_fill_style_str(if l.strong { "#1f5fbf" } else { "#111111" });
        let label = if l.mark.is_empty() {
            l.title.clone()
        } else {
            format!("{} {}", l.mark, l.title)
        };
        cx.fill_text(&label, x, top + 19.0).map_err(fail)?;
        cx.set_font(&format!("11px {FONT}"));
        cx.set_fill_style_str("#777777");
        cx.fill_text(&l.note, x, top + 35.0).map_err(fail)?;
    }
    cx.set_global_alpha(1.0);
    if rest > 0 {
        let top = PAD + HEAD_H + shown.len() as f64 * ROW_H;
        cx.set_font(&format!("13px {FONT}"));
        cx.set_fill_style_str("#777777");
        cx.fill_text(&format!("…ほか {rest} 本"), PAD, top + 20.0)
            .map_err(fail)?;
    }

    let url = canvas.to_data_url_with_type("image/png").map_err(fail)?;
    let a: web_sys::HtmlElement = doc
        .create_element("a")
        .map_err(fail)?
        .dyn_into()
        .map_err(|_| "画像を保存できませんでした".to_string())?;
    a.set_attribute("href", &url).map_err(fail)?;
    a.set_attribute("download", file_name).map_err(fail)?;
    let body = doc.body().ok_or("画像を保存できませんでした")?;
    body.append_child(&a).map_err(fail)?;
    a.click();
    a.remove();
    Ok(())
}

fn title_font(l: &Line) -> String {
    if l.strong {
        format!("bold 15px {FONT}")
    } else {
        format!("15px {FONT}")
    }
}

fn text_w(cx: &web_sys::CanvasRenderingContext2d, s: &str) -> f64 {
    cx.measure_text(s)
        .map(|m| m.width())
        .unwrap_or(s.len() as f64 * 8.0)
}

/// 今日の日付（"2026-12-14"。ファイル名に使う）
pub fn today() -> String {
    let d = js_sys::Date::new_0();
    format!(
        "{:04}-{:02}-{:02}",
        d.get_full_year(),
        d.get_month() + 1,
        d.get_date()
    )
}
