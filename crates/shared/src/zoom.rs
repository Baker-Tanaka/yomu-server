//! PDF の拡大率の計算（web の pdf_view.rs が使う。ブラウザに依らない純粋な計算だけをここに置き、テストする）。
//!
//! 拡大率は「幅に合わせた大きさ」を 1 とする。ボタンは段階で、Ctrl（⌘）＋ホイール・トラックパッドのピンチ・
//! 2 本指のピンチは連続で変える。

/// 拡大率の下限・上限
pub const MIN_ZOOM: f64 = 0.25;
pub const MAX_ZOOM: f64 = 5.0;
/// ボタン（− ＋）で進む段階
pub const ZOOM_STEPS: [f64; 12] = [
    0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0, 4.0, 5.0,
];
/// ホイール 1 回で動かす量の上限（ピクセル）。マウスの 1 目盛り（100 前後）を約 1.2 倍にし、
/// トラックパッドのピンチ（1 回に数ピクセル）はそのまま滑らかに効かせる
const WHEEL_CLAMP_PX: f64 = 20.0;
/// ホイールの 1 ピクセルあたりの拡大（指数）
const WHEEL_SPEED: f64 = 0.01;
/// WheelEvent.deltaMode が行・ページのときの 1 単位のピクセル
const LINE_PX: f64 = 16.0;
const PAGE_PX: f64 = 800.0;
/// 描く解像度の倍率の上限（画面の倍率がこれより高くても、ここまで）
const MAX_RENDER_RATIO: f64 = 3.0;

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

/// Ctrl＋ホイール（トラックパッドのピンチもブラウザはこの形で送る）1 回分の拡大率。
/// `delta_y` は WheelEvent.deltaY（下へ回すと正 = 縮小）、`delta_mode` は 0: ピクセル・1: 行・2: ページ。
pub fn wheel_zoom(zoom: f64, delta_y: f64, delta_mode: u32) -> f64 {
    if !delta_y.is_finite() {
        return clamp_zoom(zoom);
    }
    let px = delta_y
        * match delta_mode {
            1 => LINE_PX,
            2 => PAGE_PX,
            _ => 1.0,
        };
    let factor = (-px.clamp(-WHEEL_CLAMP_PX, WHEEL_CLAMP_PX) * WHEEL_SPEED).exp();
    clamp_zoom(zoom * factor)
}

/// 2 本指のピンチの拡大率（指を置いたときの拡大率と指の間の距離から）。
pub fn pinch_zoom(start_zoom: f64, start_distance: f64, distance: f64) -> f64 {
    if !(start_distance > 0.0 && distance > 0.0) {
        return clamp_zoom(start_zoom);
    }
    clamp_zoom(start_zoom * distance / start_distance)
}

/// 1 ページを描く canvas の解像度の倍率（CSS の 1 ピクセルあたりの画素）。
/// 画面の倍率（devicePixelRatio）どおりに描き（上限 3）、1 ページの画素数は `max_pixels` に抑える
/// （iOS の Safari は大きすぎる canvas を描けない）。
pub fn render_ratio(device_pixel_ratio: f64, width: f64, height: f64, max_pixels: f64) -> f64 {
    let dpr = if device_pixel_ratio.is_finite() && device_pixel_ratio > 0.0 {
        device_pixel_ratio.clamp(1.0, MAX_RENDER_RATIO)
    } else {
        1.0
    };
    let area = width * height;
    if !(area > 0.0 && max_pixels > 0.0) {
        return dpr;
    }
    dpr.min((max_pixels / area).sqrt())
}

/// 道具の行に出す拡大率（例: 135%）。
pub fn zoom_label(zoom: f64) -> String {
    format!("{}%", (clamp_zoom(zoom) * 100.0).round())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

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
    fn wheel_zooms_in_when_scrolling_up() {
        assert!(wheel_zoom(1.0, -10.0, 0) > 1.0);
        assert!(wheel_zoom(1.0, 10.0, 0) < 1.0);
        assert_eq!(wheel_zoom(1.0, 0.0, 0), 1.0);
    }

    #[test]
    fn one_mouse_notch_is_a_moderate_step() {
        // マウスの 1 目盛り（100px でも 3 行でも）は約 1.22 倍
        let notch = wheel_zoom(1.0, -100.0, 0);
        assert!(close(notch, (0.2f64).exp()), "{notch}");
        assert!(close(wheel_zoom(1.0, -3.0, 1), notch));
        // トラックパッドのピンチの小さな量は比例して効く
        assert!(close(wheel_zoom(1.0, -2.0, 0), (0.02f64).exp()));
    }

    #[test]
    fn wheel_respects_limits_and_bad_input() {
        assert_eq!(wheel_zoom(MAX_ZOOM, -100.0, 0), MAX_ZOOM);
        assert_eq!(wheel_zoom(MIN_ZOOM, 100.0, 2), MIN_ZOOM);
        assert_eq!(wheel_zoom(1.5, f64::NAN, 0), 1.5);
    }

    #[test]
    fn pinch_follows_finger_distance() {
        assert!(close(pinch_zoom(1.0, 100.0, 200.0), 2.0));
        assert!(close(pinch_zoom(2.0, 200.0, 100.0), 1.0));
        assert_eq!(pinch_zoom(1.0, 100.0, 10_000.0), MAX_ZOOM);
        assert_eq!(pinch_zoom(1.2, 0.0, 50.0), 1.2);
    }

    #[test]
    fn render_ratio_uses_device_ratio_up_to_three() {
        // iPhone（3 倍）は 3 倍で描く（以前は 2 倍までで、ぼやけていた）
        assert_eq!(render_ratio(3.0, 400.0, 600.0, 16e6), 3.0);
        assert_eq!(render_ratio(2.0, 400.0, 600.0, 16e6), 2.0);
        assert_eq!(render_ratio(4.0, 400.0, 600.0, 16e6), 3.0);
        assert_eq!(render_ratio(0.0, 400.0, 600.0, 16e6), 1.0);
        assert_eq!(render_ratio(f64::NAN, 400.0, 600.0, 16e6), 1.0);
    }

    #[test]
    fn render_ratio_caps_pixels() {
        // 大きく拡大したページは画素数の上限に合わせて下げる
        let r = render_ratio(3.0, 3000.0, 4000.0, 16e6);
        assert!(3000.0 * r * 4000.0 * r <= 16e6 + 1.0);
        assert!(r < 3.0);
    }

    #[test]
    fn labels() {
        assert_eq!(zoom_label(1.0), "100%");
        assert_eq!(zoom_label(1.354), "135%");
        assert_eq!(zoom_label(9.0), "500%");
    }
}
