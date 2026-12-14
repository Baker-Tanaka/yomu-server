//! 読み進めた道すじ（#78）と論文グラフ（#81）を PNG にして保存する。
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
    let (doc, canvas, cx) = new_canvas()?;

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

    download(&doc, &canvas, file_name)
}

/// グラフの 1 点（グラフの座標。PNG では全体が収まるように動かす）。
pub struct PicNode {
    pub x: f64,
    pub y: f64,
    pub r: f64,
    pub fill: &'static str,
    /// 外側の輪（保存した論文など）
    pub ring: Option<&'static str>,
    /// 白抜き（自動サーチ論文）
    pub hollow: bool,
    pub label: String,
    pub strong: bool,
    pub dimmed: bool,
    /// 描かない点（見えないハブ）
    pub hidden: bool,
}

/// グラフの 1 本の線（点の番号）。
pub struct PicEdge {
    pub a: usize,
    pub b: usize,
    pub color: &'static str,
    pub width: f64,
    pub dashed: bool,
    pub dimmed: bool,
}

/// 薄くした点・線の不透明度
const DIMMED_ALPHA: f64 = 0.2;
/// グラフの点のまわりに空ける幅（題名が切れないように）
const GRAPH_MARGIN: f64 = 120.0;

/// 論文グラフを、今の配置のまま PNG にして保存する（#81）。題名は重ならないものだけ描く。
pub fn save_graph(
    heading: &str,
    nodes: &[PicNode],
    edges: &[PicEdge],
    file_name: &str,
) -> Result<(), String> {
    let fail =
        |_| "画像を作れませんでした（このブラウザでは保存できないかもしれません）".to_string();
    let shown: Vec<&PicNode> = nodes.iter().filter(|n| !n.hidden).collect();
    if shown.is_empty() {
        return Err("グラフに論文がありません".into());
    }
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for n in &shown {
        x0 = x0.min(n.x - n.r);
        y0 = y0.min(n.y - n.r);
        x1 = x1.max(n.x + n.r);
        y1 = y1.max(n.y + n.r);
    }
    let width = (x1 - x0 + GRAPH_MARGIN * 2.0).max(480.0);
    let height = y1 - y0 + GRAPH_MARGIN * 2.0 + HEAD_H;
    let (doc, canvas, cx) = new_canvas()?;
    let scale = 2.0_f64.min((MAX_AREA / (width * height)).sqrt());
    canvas.set_width((width * scale) as u32);
    canvas.set_height((height * scale) as u32);
    cx.scale(scale, scale).map_err(fail)?;
    cx.set_fill_style_str("#ffffff");
    cx.fill_rect(0.0, 0.0, width, height);
    cx.set_fill_style_str("#111111");
    cx.set_font(&format!("bold 18px {FONT}"));
    cx.fill_text(heading, PAD, PAD + 22.0).map_err(fail)?;
    // グラフの座標 → 画像の座標（真ん中に寄せる）
    let ox = (width - (x1 - x0)) / 2.0 - x0;
    let oy = HEAD_H + GRAPH_MARGIN - y0;
    let at = |n: &PicNode| (n.x + ox, n.y + oy);

    for e in edges {
        let (Some(a), Some(b)) = (nodes.get(e.a), nodes.get(e.b)) else {
            continue;
        };
        if a.hidden || b.hidden {
            continue;
        }
        let ((ax, ay), (bx, by)) = (at(a), at(b));
        cx.set_global_alpha(if e.dimmed { DIMMED_ALPHA } else { 1.0 });
        cx.set_stroke_style_str(e.color);
        cx.set_line_width(e.width);
        let dash = js_sys::Array::new();
        if e.dashed {
            dash.push(&5.0.into());
            dash.push(&4.0.into());
        }
        let _ = cx.set_line_dash(&dash);
        cx.begin_path();
        cx.move_to(ax, ay);
        cx.line_to(bx, by);
        cx.stroke();
    }
    let _ = cx.set_line_dash(&js_sys::Array::new());
    for n in &shown {
        let (x, y) = at(n);
        cx.set_global_alpha(if n.dimmed { DIMMED_ALPHA } else { 1.0 });
        cx.begin_path();
        let _ = cx.arc(x, y, n.r, 0.0, std::f64::consts::TAU);
        if n.hollow {
            cx.set_fill_style_str("#ffffff");
            cx.fill();
            cx.set_stroke_style_str(n.fill);
            cx.set_line_width(1.6);
            cx.stroke();
        } else {
            cx.set_fill_style_str(n.fill);
            cx.fill();
        }
        if let Some(ring) = n.ring {
            cx.begin_path();
            let _ = cx.arc(x, y, n.r + 2.5, 0.0, std::f64::consts::TAU);
            cx.set_stroke_style_str(ring);
            cx.set_line_width(1.8);
            cx.stroke();
        }
    }
    // 題名: 薄くしていない・大事な点から置き、重なるものは出さない
    let mut order: Vec<&PicNode> = shown.clone();
    order.sort_by_key(|n| (n.dimmed, !n.strong));
    let mut placed: Vec<(f64, f64, f64, f64)> = Vec::new();
    cx.set_text_align("center");
    for n in order {
        let (x, y) = at(n);
        let size = if n.strong { 13.0 } else { 11.0 };
        let weight = if n.strong { "bold " } else { "" };
        cx.set_font(&format!("{weight}{size}px {FONT}"));
        let w = text_w(&cx, &n.label);
        let (lx0, ly0) = (x - w / 2.0 - 2.0, y + n.r + 3.0);
        let (lx1, ly1) = (x + w / 2.0 + 2.0, ly0 + size + 2.0);
        if placed
            .iter()
            .any(|&(a0, b0, a1, b1)| lx0 < a1 && a0 < lx1 && ly0 < b1 && b0 < ly1)
        {
            continue;
        }
        placed.push((lx0, ly0, lx1, ly1));
        cx.set_global_alpha(if n.dimmed { DIMMED_ALPHA } else { 1.0 });
        cx.set_fill_style_str(if n.strong { "#111111" } else { "#444444" });
        cx.fill_text(&n.label, x, ly0 + size - 1.0).map_err(fail)?;
    }
    cx.set_global_alpha(1.0);
    download(&doc, &canvas, file_name)
}

type Canvas2d = (
    web_sys::Document,
    web_sys::HtmlCanvasElement,
    web_sys::CanvasRenderingContext2d,
);

/// 見えない canvas と 2D の描画先を作る。
fn new_canvas() -> Result<Canvas2d, String> {
    let err = || "画像を作れませんでした（このブラウザでは保存できないかもしれません）".to_string();
    let doc = web_sys::window()
        .and_then(|w| w.document())
        .ok_or_else(err)?;
    let canvas: web_sys::HtmlCanvasElement = doc
        .create_element("canvas")
        .map_err(|_| err())?
        .dyn_into()
        .map_err(|_| err())?;
    let cx: web_sys::CanvasRenderingContext2d = canvas
        .get_context("2d")
        .map_err(|_| err())?
        .ok_or_else(err)?
        .dyn_into()
        .map_err(|_| err())?;
    Ok((doc, canvas, cx))
}

/// canvas を PNG の data URL にし、a 要素（download 属性）で保存させる。
fn download(
    doc: &web_sys::Document,
    canvas: &web_sys::HtmlCanvasElement,
    file_name: &str,
) -> Result<(), String> {
    let err = |_| "画像を保存できませんでした".to_string();
    let url = canvas.to_data_url_with_type("image/png").map_err(err)?;
    let a: web_sys::HtmlElement = doc
        .create_element("a")
        .map_err(err)?
        .dyn_into()
        .map_err(|_| "画像を保存できませんでした".to_string())?;
    a.set_attribute("href", &url).map_err(err)?;
    a.set_attribute("download", file_name).map_err(err)?;
    let body = doc.body().ok_or("画像を保存できませんでした")?;
    body.append_child(&a).map_err(err)?;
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
