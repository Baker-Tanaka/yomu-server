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
    fn labels() {
        assert_eq!(zoom_label(1.0), "100%");
        assert_eq!(zoom_label(1.354), "135%");
        assert_eq!(zoom_label(9.0), "500%");
    }
}
