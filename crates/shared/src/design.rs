//! 画面の見た目の決まり（デザイントークン）。web の theme.rs はここの値だけを使う。
//!
//! - 色: ライト・ダークの配色。文字に使う色は、背景に対して WCAG の 4.5:1 以上のコントラストにする
//! - 文字: 5 段（caption・body・title・heading・display）。スマホは各段を 1px 大きくする
//! - 押せる高さ: PC 32px・スマホ 44px 以上
//!
//! 純粋な値と計算だけを置き、テストで決まりを守っていることを確かめる。

/// 配色（0xRRGGBB）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Colors {
    /// ペインの背景
    pub bg: u32,
    /// カードの背景
    pub card: u32,
    pub card_stroke: u32,
    pub text: u32,
    pub strong: u32,
    /// 補足の文字（日付・件数・説明）。背景とカードの両方に 4.5:1 以上
    pub weak: u32,
    /// 飾りの線・無効の部品だけに使う（文字には使わない）
    pub faint: u32,
    /// 部品の形を示す色（オフのスイッチの地など）。背景とカードの両方に 3:1 以上（WCAG 1.4.11）
    pub control: u32,
    pub accent: u32,
    pub accent_soft: u32,
    pub on_accent: u32,
    pub ok: u32,
    pub error: u32,
    pub error_soft: u32,
    pub warn: u32,
    pub warn_soft: u32,
    pub word: u32,
    pub word_soft: u32,
    pub sentence: u32,
    pub sentence_soft: u32,
}

pub const LIGHT: Colors = Colors {
    bg: 0xf4f2ee,
    card: 0xffffff,
    card_stroke: 0xe6e2da,
    text: 0x2b2f36,
    strong: 0x14171c,
    weak: 0x5f6570,
    faint: 0xa3a7ae,
    control: 0x7f848d,
    accent: 0x4f5bd5,
    accent_soft: 0xe7e9fb,
    on_accent: 0xffffff,
    ok: 0x1f7543,
    error: 0xc4372f,
    error_soft: 0xfcebea,
    warn: 0x8a5a00,
    warn_soft: 0xfdf1d8,
    word: 0x1e7a52,
    word_soft: 0xdff3e8,
    sentence: 0x3d5bd1,
    sentence_soft: 0xe3e8fb,
};

pub const DARK: Colors = Colors {
    bg: 0x1a1b1f,
    card: 0x24262c,
    card_stroke: 0x32353d,
    text: 0xd9dbe0,
    strong: 0xf3f4f6,
    weak: 0x9aa0aa,
    faint: 0x5c616b,
    control: 0x767c87,
    accent: 0x8c96ff,
    accent_soft: 0x2e3156,
    on_accent: 0x15162a,
    ok: 0x4cc282,
    error: 0xff7b72,
    error_soft: 0x3a2224,
    warn: 0xf2b84b,
    warn_soft: 0x3a2f18,
    word: 0x5fd39a,
    word_soft: 0x1d3a2c,
    sentence: 0x8fa5ff,
    sentence_soft: 0x262d52,
};

/// 文字の段。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextSize {
    /// 日付・件数・タグ
    Caption,
    /// 本文・説明・ボタン
    Body,
    /// カードの題名（論文名）
    Title,
    /// 画面の見出し
    Heading,
    /// 解説の和訳・単語の見出し
    Display,
}

/// 押せる部品の高さの下限（px）。
pub fn min_touch(mobile: bool) -> f32 {
    if mobile { 44.0 } else { 32.0 }
}

/// 文字の大きさ（px）。
pub fn text_size(size: TextSize, mobile: bool) -> f32 {
    let base = match size {
        TextSize::Caption => 12.0,
        TextSize::Body => 14.0,
        TextSize::Title => 16.0,
        TextSize::Heading => 20.0,
        TextSize::Display => 26.0,
    };
    if mobile { base + 1.0 } else { base }
}

/// 文字の倍率の範囲（chrome::FONT_SCALES の両端）
pub const MIN_TEXT_SCALE: f32 = 0.85;
pub const MAX_TEXT_SCALE: f32 = 2.0;

/// egui の画面の文字の倍率の上限。スマホは幅が狭く 1 行に入る字が少なくなりすぎるので 150% まで
/// （それより大きくするときは、指で広げて拡大できる）
pub fn max_pane_scale(mobile: bool) -> f32 {
    if mobile { 1.5 } else { MAX_TEXT_SCALE }
}

/// 利用者が選んだ倍率（1.0 = 既定）をかけた文字の大きさ（px）。
pub fn scaled_text_size(size: TextSize, mobile: bool, scale: f32) -> f32 {
    let scale = if scale.is_finite() {
        scale.clamp(MIN_TEXT_SCALE, MAX_TEXT_SCALE)
    } else {
        1.0
    };
    text_size(size, mobile) * scale
}

/// 0xRRGGBB の相対輝度（WCAG 2.x）。
pub fn luminance(rgb: u32) -> f64 {
    let channel = |shift: u32| {
        let c = f64::from((rgb >> shift) & 0xff) / 255.0;
        if c <= 0.039_28 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
}

/// 2 色のコントラスト比（1.0〜21.0）。
pub fn contrast(a: u32, b: u32) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// 部品の形・状態に要るコントラスト比（WCAG 1.4.11）
pub const MIN_CONTROL_CONTRAST: f64 = 3.0;

/// 小さい文字に要るコントラスト比（WCAG AA）
pub const MIN_TEXT_CONTRAST: f64 = 4.5;

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [TextSize; 5] = [
        TextSize::Caption,
        TextSize::Body,
        TextSize::Title,
        TextSize::Heading,
        TextSize::Display,
    ];

    #[test]
    fn contrast_of_black_and_white_is_21() {
        assert!((contrast(0x000000, 0xffffff) - 21.0).abs() < 0.01);
        assert!((contrast(0xffffff, 0x000000) - 21.0).abs() < 0.01);
        assert!((contrast(0x777777, 0x777777) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn old_weak_gray_fails_and_new_one_passes_on_light_bg() {
        assert!(contrast(0x7a7f88, LIGHT.bg) < MIN_TEXT_CONTRAST);
        assert!(contrast(LIGHT.weak, LIGHT.bg) >= MIN_TEXT_CONTRAST);
    }

    #[test]
    fn text_colors_meet_aa_on_bg_and_card_in_both_themes() {
        for (name, c) in [("light", LIGHT), ("dark", DARK)] {
            for (fg_name, fg) in [
                ("text", c.text),
                ("strong", c.strong),
                ("weak", c.weak),
                ("accent", c.accent),
                ("error", c.error),
                ("ok", c.ok),
                ("warn", c.warn),
            ] {
                for (bg_name, bg) in [("bg", c.bg), ("card", c.card)] {
                    let r = contrast(fg, bg);
                    assert!(
                        r >= MIN_TEXT_CONTRAST,
                        "{name}: {fg_name} on {bg_name} = {r:.2}"
                    );
                }
            }
        }
    }

    #[test]
    fn colored_labels_meet_aa_on_their_soft_backgrounds() {
        for (name, c) in [("light", LIGHT), ("dark", DARK)] {
            for (fg_name, fg, bg) in [
                ("on_accent/accent", c.on_accent, c.accent),
                ("accent/accent_soft", c.accent, c.accent_soft),
                ("word/word_soft", c.word, c.word_soft),
                ("sentence/sentence_soft", c.sentence, c.sentence_soft),
                ("error/error_soft", c.error, c.error_soft),
                ("warn/warn_soft", c.warn, c.warn_soft),
            ] {
                let r = contrast(fg, bg);
                assert!(r >= MIN_TEXT_CONTRAST, "{name}: {fg_name} = {r:.2}");
            }
        }
    }

    #[test]
    fn faint_is_lighter_than_weak_so_it_is_not_mistaken_for_text() {
        assert!(contrast(LIGHT.faint, LIGHT.bg) < contrast(LIGHT.weak, LIGHT.bg));
        assert!(contrast(DARK.faint, DARK.bg) < contrast(DARK.weak, DARK.bg));
    }

    #[test]
    fn type_scale_has_five_increasing_steps() {
        for mobile in [false, true] {
            let sizes: Vec<f32> = ALL.iter().map(|&s| text_size(s, mobile)).collect();
            assert!(sizes.windows(2).all(|w| w[0] < w[1]), "{sizes:?}");
        }
        assert_eq!(text_size(TextSize::Caption, false), 12.0);
        assert_eq!(text_size(TextSize::Body, false), 14.0);
        assert_eq!(text_size(TextSize::Title, false), 16.0);
        assert_eq!(text_size(TextSize::Heading, false), 20.0);
        assert_eq!(text_size(TextSize::Display, false), 26.0);
    }

    #[test]
    fn mobile_is_one_px_larger_at_every_step() {
        for s in ALL {
            assert_eq!(text_size(s, true), text_size(s, false) + 1.0, "{s:?}");
        }
    }

    #[test]
    fn caption_is_never_below_12px() {
        assert!(text_size(TextSize::Caption, false) >= 12.0);
    }

    #[test]
    fn touch_targets_are_32_on_pc_and_44_on_mobile() {
        assert_eq!(min_touch(false), 32.0);
        assert_eq!(min_touch(true), 44.0);
    }

    #[test]
    fn control_shapes_meet_3_to_1_on_bg_and_card_in_both_themes() {
        for (name, c) in [("light", LIGHT), ("dark", DARK)] {
            for (bg_name, bg) in [("bg", c.bg), ("card", c.card)] {
                let r = contrast(c.control, bg);
                assert!(
                    r >= MIN_CONTROL_CONTRAST,
                    "{name}: control on {bg_name} = {r:.2}"
                );
            }
        }
    }

    #[test]
    fn text_scale_multiplies_every_step_and_ignores_broken_values() {
        for s in ALL {
            assert_eq!(scaled_text_size(s, false, 1.0), text_size(s, false));
            assert_eq!(scaled_text_size(s, true, 2.0), text_size(s, true) * 2.0);
            assert_eq!(scaled_text_size(s, false, f32::NAN), text_size(s, false));
            assert_eq!(scaled_text_size(s, false, 9.0), text_size(s, false) * 2.0);
        }
    }
}
