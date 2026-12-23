//! スマホの入力欄（canvas に重ねる HTML の `<input>`・`<textarea>`。#117）の、値と選択とスクロールの決まり。
//! DOM を触るのは web の text_field.rs。

/// HTML の欄の値と、アプリが持っている文字の合わせ方。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sync {
    /// 同じ（何もしない）
    Keep,
    /// 利用者が打った: 欄の値をアプリに取り込む
    TakeField,
    /// アプリが変えた（消した・置き換えた）: 欄に書き込む
    PushText,
}

/// `edited` は、前の描画のあとに利用者が打ったか。打っていたら欄の値を優先する（変換中の文字を消さない）。
pub fn sync(field: &str, text: &str, edited: bool) -> Sync {
    let same = field == text || (text.contains('\r') && field == text.replace("\r\n", "\n"));
    match (same, edited) {
        (true, _) => Sync::Keep,
        (false, true) => Sync::TakeField,
        (false, false) => Sync::PushText,
    }
}

/// 欄が見えるように送るか。入力を始めたときと、見えている高さが変わったとき（キーボードが出た）だけ。
/// 入力中いつも送ると、指でスクロールしても戻ってしまい、下のボタンに届かない。
pub fn should_reveal(focused: bool, was_focused: bool, clip_h: f32, last_clip_h: f32) -> bool {
    focused && (!was_focused || (clip_h - last_clip_h).abs() > 0.5)
}

/// DOM の選択の位置（UTF-16 の数）を、文字の数にする。
pub fn chars_from_utf16(text: &str, utf16: u32) -> usize {
    let mut left = utf16 as usize;
    text.chars()
        .take_while(|c| {
            let fits = left >= c.len_utf16();
            left = left.saturating_sub(c.len_utf16());
            fits
        })
        .count()
}

/// 文字の数を、DOM の選択の位置（UTF-16 の数）にする。
pub fn utf16_from_chars(text: &str, chars: usize) -> u32 {
    let n: usize = text.chars().take(chars).map(char::len_utf16).sum();
    u32::try_from(n).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_text_wins_over_the_app_text() {
        assert_eq!(sync("abc", "ab", true), Sync::TakeField);
        assert_eq!(sync("ab", "ab", true), Sync::Keep);
    }

    #[test]
    fn text_changed_by_the_app_is_written_to_the_field() {
        assert_eq!(sync("abc", "", false), Sync::PushText);
        assert_eq!(sync("", "", false), Sync::Keep);
    }

    #[test]
    fn carriage_returns_do_not_cause_endless_writes() {
        // textarea の値は改行が LF になるので、CRLF の文字を書き込んでも同じにならない
        assert_eq!(sync("a\nb", "a\r\nb", false), Sync::Keep);
    }

    #[test]
    fn field_is_revealed_on_focus_and_when_the_keyboard_resizes_the_view() {
        assert!(should_reveal(true, false, 500.0, 500.0));
        assert!(should_reveal(true, true, 280.0, 500.0));
        // 入力中に指でスクロールしても引き戻さない
        assert!(!should_reveal(true, true, 280.0, 280.0));
        assert!(!should_reveal(false, true, 280.0, 500.0));
    }

    #[test]
    fn selection_offsets_convert_between_utf16_and_chars() {
        let text = "a😀日本";
        assert_eq!(chars_from_utf16(text, 3), 2);
        assert_eq!(utf16_from_chars(text, 2), 3);
        // 端を超えたら終わり
        assert_eq!(chars_from_utf16(text, 99), 4);
        assert_eq!(utf16_from_chars(text, 99), 5);
    }
}
