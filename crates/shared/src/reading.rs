//! 論文を読むペースと、読み終えるまでの残り時間の見積もり（目次に出す）。
//!
//! 本文のどこまで読んだかを語数で記録し（`PaceSample`）、直近 `PACE_WINDOW_MS` のあいだに読み進めた語数からペースを出す。
//! 目次やリンクで大きく飛んだ分（`MAX_STEP_WORDS` を超える前進）と、戻った分は読んだ語数に入れない。

/// ペースを測る期間（直近 5 分）
pub const PACE_WINDOW_MS: f64 = 5.0 * 60_000.0;
/// これより短い時間しか測れていなければ、ペースを出さない
pub const MIN_PACE_ELAPSED_MS: f64 = 60_000.0;
/// これより読み進めていなければ、ペースを出さない（止まっている・戻っているとき）
pub const MIN_PACE_WORDS: u32 = 20;
/// 記録と記録のあいだにこれより進んだら、読んだのではなく飛んだとみなす
pub const MAX_STEP_WORDS: u32 = 600;

/// ある時刻に、本文の先頭から何語目まで読んだか。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaceSample {
    /// 時刻（ミリ秒。単調に増える時計）
    pub t_ms: f64,
    pub words: u32,
}

/// 直近のペース（1 分あたりの語数）。測れなければ None。`samples` は古い順。
pub fn pace_wpm(samples: &[PaceSample], now_ms: f64) -> Option<f64> {
    let first = samples.first()?;
    let window_start = now_ms - PACE_WINDOW_MS;
    // 期間の始まりの位置（期間より前の最後の記録。無ければ最初の記録）
    let start = samples
        .iter()
        .rposition(|s| s.t_ms <= window_start)
        .unwrap_or(0);
    let start_t = samples[start].t_ms.max(window_start).max(first.t_ms);
    let elapsed = now_ms - start_t;
    if elapsed < MIN_PACE_ELAPSED_MS {
        return None;
    }
    let read: u32 = samples[start..]
        .windows(2)
        .map(|w| w[1].words.saturating_sub(w[0].words))
        .filter(|&step| step <= MAX_STEP_WORDS)
        .sum();
    if read < MIN_PACE_WORDS {
        return None;
    }
    Some(f64::from(read) / (elapsed / 60_000.0))
}

/// 残りの語数をそのペースで読むのにかかる分（切り上げ。残りが無ければ 0）。
const MIN_ESTIMATE_WPM: f64 = 60.0;

pub fn remaining_minutes(remaining_words: u32, wpm: f64) -> Option<u32> {
    if remaining_words == 0 {
        return Some(0);
    }
    if !(wpm.is_finite() && wpm > 0.0) {
        return None;
    }
    // 中断や戻り読みで遅く出たペースは、下限の速さにする（何百分という見積もりを出さない）
    let m = (f64::from(remaining_words) / wpm.max(MIN_ESTIMATE_WPM)).ceil();
    Some(if m > f64::from(u32::MAX) {
        u32::MAX
    } else {
        m as u32
    })
}

/// 記録を、ペースの計算に要る分だけ残す（期間より前は最後の 1 件だけ）。
pub fn prune_samples(samples: &mut Vec<PaceSample>, now_ms: f64) {
    let window_start = now_ms - PACE_WINDOW_MS;
    if let Some(i) = samples.iter().rposition(|s| s.t_ms <= window_start) {
        samples.drain(..i);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(sec: f64, words: u32) -> PaceSample {
        PaceSample {
            t_ms: sec * 1000.0,
            words,
        }
    }

    #[test]
    fn needs_a_minute_of_reading() {
        assert_eq!(pace_wpm(&[], 0.0), None);
        assert_eq!(pace_wpm(&[s(0.0, 0), s(30.0, 100)], 50_000.0), None);
        // 1 分で 200 語
        let p = pace_wpm(&[s(0.0, 0), s(30.0, 100), s(60.0, 200)], 60_000.0).unwrap();
        assert!((p - 200.0).abs() < 1e-9, "{p}");
    }

    #[test]
    fn uses_only_the_last_five_minutes() {
        // 最初の 10 分で 3000 語（ジャンプ扱いにならないよう細かく）、そのあと 5 分で 500 語
        let mut v: Vec<PaceSample> = (0..=20).map(|i| s(i as f64 * 30.0, i * 150)).collect();
        for i in 1..=10 {
            v.push(s(600.0 + i as f64 * 30.0, 3000 + i * 50));
        }
        let p = pace_wpm(&v, 900_000.0).unwrap();
        assert!((p - 100.0).abs() < 1e-9, "{p}");
    }

    #[test]
    fn time_without_scrolling_lowers_the_pace() {
        let v = [s(0.0, 0), s(60.0, 200)];
        let p = pace_wpm(&v, 120_000.0).unwrap();
        assert!((p - 100.0).abs() < 1e-9, "{p}");
    }

    #[test]
    fn jumps_and_going_back_are_not_reading() {
        let v = [
            s(0.0, 0),
            s(30.0, 100),
            s(40.0, 5_000),
            s(50.0, 100),
            s(60.0, 200),
        ];
        let p = pace_wpm(&v, 60_000.0).unwrap();
        assert!((p - 200.0).abs() < 1e-9, "{p}");
        // 戻っただけ
        assert_eq!(pace_wpm(&[s(0.0, 500), s(90.0, 100)], 90_000.0), None);
    }

    #[test]
    fn remaining() {
        assert_eq!(remaining_minutes(0, 0.0), Some(0));
        assert_eq!(remaining_minutes(1_000, 200.0), Some(5));
        assert_eq!(remaining_minutes(1_001, 200.0), Some(6));
        assert_eq!(remaining_minutes(10, 0.0), None);
        assert_eq!(remaining_minutes(10, f64::NAN), None);
    }

    #[test]
    fn prune_keeps_one_sample_before_the_window() {
        let mut v = vec![s(0.0, 0), s(100.0, 10), s(200.0, 20), s(400.0, 40)];
        prune_samples(&mut v, 400_000.0);
        assert_eq!(v, vec![s(100.0, 10), s(200.0, 20), s(400.0, 40)]);
    }

    #[test]
    fn a_very_slow_pace_does_not_give_an_absurd_estimate() {
        // 戻り読みや中断でペースが落ちても、下限の速さで見積もる
        assert_eq!(remaining_minutes(6_000, 5.0), Some(100));
    }
}
