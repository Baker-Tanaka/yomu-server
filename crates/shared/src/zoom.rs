//! PDF の拡大率の計算（web の pdf_app.rs・pdf_ui.rs が使う。ブラウザに依らない純粋な計算だけをここに置き、テストする）。
//!
//! 拡大率は「幅に合わせた大きさ」を 1 とする。ボタンは段階で、Ctrl（⌘）＋ホイール・ピンチは連続で変える
//! （ホイール・ピンチの量は egui がまとめる。pdf_ui.rs）。

/// 拡大率の下限・上限
pub const MIN_ZOOM: f64 = 0.25;
pub const MAX_ZOOM: f64 = 5.0;
/// ボタン（− ＋）で進む段階
pub const ZOOM_STEPS: [f64; 12] = [
    0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0, 4.0, 5.0,
];

/// 範囲に収める（数でなければ 1）。
pub fn clamp_zoom(zoom: f64) -> f64 {
    if zoom.is_finite() {
        zoom.clamp(MIN_ZOOM, MAX_ZOOM)
    } else {
        1.0
    }
}

/// 保存した拡大率（localStorage の文字列）を読む。範囲の外・数でないものは None。
pub fn parse_saved_zoom(v: Option<&str>) -> Option<f64> {
    let z: f64 = v?.trim().parse().ok()?;
    (z.is_finite() && (MIN_ZOOM..=MAX_ZOOM).contains(&z)).then_some(z)
}

/// ボタンの段階で 1 つ進める（dir > 0 で拡大、< 0 で縮小、0 なら幅に合わせる 1）。
/// ホイールで段階の間の値になっていても、その次の段階に進む。
pub fn step_zoom(zoom: f64, dir: i32) -> f64 {
    const EPS: f64 = 1e-6;
    let zoom = clamp_zoom(zoom);
    match dir.signum() {
        0 => 1.0,
        1 => ZOOM_STEPS
            .into_iter()
            .find(|s| *s > zoom + EPS)
            .unwrap_or(MAX_ZOOM),
        _ => ZOOM_STEPS
            .into_iter()
            .rev()
            .find(|s| *s < zoom - EPS)
            .unwrap_or(MIN_ZOOM),
    }
}

/// 拡大ビューア（図の拡大、#71）の倍率の上限・下限
pub const VIEWER_MIN_SCALE: f32 = 0.1;
pub const VIEWER_MAX_SCALE: f32 = 8.0;

/// 拡大ビューア: 画面の点 (px, py) の下にある位置を保ったまま、倍率を `factor` 倍にする。
/// 中身は左上を原点に `scale` 倍して (tx, ty) ずらして置く。新しい (scale, tx, ty) を返す。
pub fn zoom_at(scale: f32, tx: f32, ty: f32, factor: f32, px: f32, py: f32) -> (f32, f32, f32) {
    if !(factor.is_finite() && factor > 0.0 && scale > 0.0) {
        return (scale, tx, ty);
    }
    let next = (scale * factor).clamp(VIEWER_MIN_SCALE, VIEWER_MAX_SCALE);
    if (next - scale).abs() < f32::EPSILON {
        return (scale, tx, ty);
    }
    let k = next / scale;
    (next, px - (px - tx) * k, py - (py - ty) * k)
}

/// 拡大ビューア: 中身（幅 w・高さ h）が表示（vw・vh）に収まる倍率（小さい図は 3 倍まで大きくする）。
pub fn fit_scale(w: f32, h: f32, vw: f32, vh: f32) -> f32 {
    const MAX_FIT: f32 = 3.0;
    if !(w > 0.0 && h > 0.0 && vw > 0.0 && vh > 0.0) {
        return 1.0;
    }
    (vw / w).min(vh / h).min(MAX_FIT)
}

/// 描いたページ（幅 pw・高さ ph の画素、点あたり `scale` 画素）から、点の範囲 (x0, y0, x1, y1) を切り出す
/// 画素の範囲 (x, y, 幅, 高さ)。ページの外は切り詰める。空なら None。
pub fn crop_pixels(
    rect: (f32, f32, f32, f32),
    scale: f32,
    pw: u32,
    ph: u32,
) -> Option<(u32, u32, u32, u32)> {
    let to_px = |v: f32, max: u32| (v * scale).round().clamp(0.0, max as f32) as u32;
    let (x0, y0) = (to_px(rect.0, pw), to_px(rect.1, ph));
    let (x1, y1) = (to_px(rect.2, pw), to_px(rect.3, ph));
    (x1 > x0 && y1 > y0).then(|| (x0, y0, x1 - x0, y1 - y0))
}

/// 拡大ビューアの出し方（#74）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ViewerLayout {
    /// 画面の上に出し、下で論文を読める（既定）
    #[default]
    Docked,
    /// 画面いっぱいに出す
    Full,
}

impl ViewerLayout {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Docked => "docked",
            Self::Full => "full",
        }
    }

    pub fn parse(v: Option<&str>) -> Self {
        match v {
            Some("full") => Self::Full,
            _ => Self::Docked,
        }
    }
}

/// 上に出すときの高さ（画面の高さに対する割合）の既定・下限・上限
pub const DOCK_DEFAULT: f32 = 0.5;
pub const DOCK_MIN: f32 = 0.25;
pub const DOCK_MAX: f32 = 0.8;

/// 上に出すときの高さを範囲に収める（数でなければ既定）。
pub fn clamp_dock(fraction: f32) -> f32 {
    if fraction.is_finite() {
        fraction.clamp(DOCK_MIN, DOCK_MAX)
    } else {
        DOCK_DEFAULT
    }
}

/// 保存した高さを読む。
pub fn parse_dock(v: Option<&str>) -> f32 {
    v.and_then(|v| v.trim().parse::<f32>().ok())
        .map_or(DOCK_DEFAULT, clamp_dock)
}

/// 道具の行に出す拡大率（例: 135%）。
pub fn zoom_label(zoom: f64) -> String {
    format!("{}%", (clamp_zoom(zoom) * 100.0).round())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps_to_range() {
        assert_eq!(clamp_zoom(0.01), MIN_ZOOM);
        assert_eq!(clamp_zoom(99.0), MAX_ZOOM);
        assert_eq!(clamp_zoom(1.37), 1.37);
        assert_eq!(clamp_zoom(f64::NAN), 1.0);
        assert_eq!(clamp_zoom(f64::INFINITY), 1.0);
    }

    #[test]
    fn parses_saved_zoom() {
        assert_eq!(parse_saved_zoom(Some("1.5")), Some(1.5));
        // 連続で変えた値も覚える
        assert_eq!(parse_saved_zoom(Some("1.37")), Some(1.37));
        assert_eq!(parse_saved_zoom(Some("9")), None);
        assert_eq!(parse_saved_zoom(Some("0.1")), None);
        assert_eq!(parse_saved_zoom(Some("NaN")), None);
        assert_eq!(parse_saved_zoom(Some("abc")), None);
        assert_eq!(parse_saved_zoom(None), None);
    }

    #[test]
    fn steps_to_the_next_stop_even_between_stops() {
        assert_eq!(step_zoom(1.0, 1), 1.25);
        assert_eq!(step_zoom(1.0, -1), 0.75);
        assert_eq!(step_zoom(1.37, 1), 1.5);
        assert_eq!(step_zoom(1.37, -1), 1.25);
        assert_eq!(step_zoom(MAX_ZOOM, 1), MAX_ZOOM);
        assert_eq!(step_zoom(MIN_ZOOM, -1), MIN_ZOOM);
        assert_eq!(step_zoom(3.3, 0), 1.0);
    }

    #[test]
    fn zoom_at_keeps_the_point_under_the_pointer() {
        let (s, tx, ty) = zoom_at(1.0, 10.0, 20.0, 2.0, 110.0, 70.0);
        assert_eq!(s, 2.0);
        // 点 (110, 70) の下は中身の (100, 50)。拡大後もそこが (110, 70) に来る
        assert_eq!((tx + 100.0 * s, ty + 50.0 * s), (110.0, 70.0));
        // 上限・下限で止まる（止まったら位置も変えない）
        let (s, tx, ty) = zoom_at(VIEWER_MAX_SCALE, 5.0, 6.0, 2.0, 50.0, 50.0);
        assert_eq!((s, tx, ty), (VIEWER_MAX_SCALE, 5.0, 6.0));
        let (s, _, _) = zoom_at(0.2, 0.0, 0.0, 0.1, 0.0, 0.0);
        assert_eq!(s, VIEWER_MIN_SCALE);
        let (s, _, _) = zoom_at(1.0, 0.0, 0.0, f32::NAN, 0.0, 0.0);
        assert_eq!(s, 1.0);
    }

    #[test]
    fn fit_scale_fits_and_limits_upscaling() {
        assert_eq!(fit_scale(2000.0, 1000.0, 1000.0, 1000.0), 0.5);
        assert_eq!(fit_scale(1000.0, 2000.0, 1000.0, 1000.0), 0.5);
        // 小さい図は 3 倍まで
        assert_eq!(fit_scale(100.0, 50.0, 1000.0, 1000.0), 3.0);
        assert_eq!(fit_scale(0.0, 50.0, 1000.0, 1000.0), 1.0);
    }

    #[test]
    fn crop_pixels_clips_to_the_page() {
        // 点 (10, 20)-(110, 70) を 2 倍で描いたページから
        assert_eq!(
            crop_pixels((10.0, 20.0, 110.0, 70.0), 2.0, 1000, 1000),
            Some((20, 40, 200, 100))
        );
        // はみ出す分は切り詰める
        assert_eq!(
            crop_pixels((-5.0, -5.0, 600.0, 10.0), 2.0, 1000, 1000),
            Some((0, 0, 1000, 20))
        );
        assert_eq!(
            crop_pixels((900.0, 900.0, 950.0, 950.0), 2.0, 1000, 1000),
            None
        );
        assert_eq!(crop_pixels((10.0, 10.0, 10.0, 50.0), 2.0, 1000, 1000), None);
    }

    #[test]
    fn viewer_layout_defaults_to_docked() {
        for l in [ViewerLayout::Docked, ViewerLayout::Full] {
            assert_eq!(ViewerLayout::parse(Some(l.as_str())), l);
        }
        assert_eq!(ViewerLayout::parse(None), ViewerLayout::Docked);
        assert_eq!(ViewerLayout::parse(Some("x")), ViewerLayout::Docked);
    }

    #[test]
    fn dock_height_is_kept_in_range() {
        assert_eq!(clamp_dock(0.6), 0.6);
        assert_eq!(clamp_dock(0.05), DOCK_MIN);
        assert_eq!(clamp_dock(0.99), DOCK_MAX);
        assert_eq!(clamp_dock(f32::NAN), DOCK_DEFAULT);
        assert_eq!(parse_dock(Some("0.4")), 0.4);
        assert_eq!(parse_dock(Some("2")), DOCK_MAX);
        assert_eq!(parse_dock(Some("abc")), DOCK_DEFAULT);
        assert_eq!(parse_dock(None), DOCK_DEFAULT);
    }

    #[test]
    fn labels() {
        assert_eq!(zoom_label(1.0), "100%");
        assert_eq!(zoom_label(1.354), "135%");
        assert_eq!(zoom_label(9.0), "500%");
    }
}
