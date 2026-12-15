//! 論文のメモ（#84）。タグとは別に、論文（か共有された PDF・ネット記事）ごとに自分のメモを 1 つ書ける。
//!
//! - 鍵はタグと同じ（版なしの論文 ID・`pdf:<共有キー>`・`web:<…>`）
//! - 「共有する」にしたメモは、ログインしている全員が同じ論文のメモの欄で読める（書いた人の名前と日時つき）。
//!   書き換え・消すのは本人だけ。共有をやめると、ほかの人からは見えなくなる
//! - API: `GET /api/notes?key=`（自分のメモと、ほかの人が共有したメモ）、`PUT /api/notes`（本文が空なら消す）

use serde::{Deserialize, Serialize};

/// メモの長さの上限（文字数）
pub const MAX_NOTE_CHARS: usize = 4_000;
/// 1 人が書けるメモの数
pub const MAX_NOTES: usize = 5_000;
/// 一度に返す、ほかの人が共有したメモの数
pub const MAX_SHARED_NOTES: usize = 50;

/// メモ 1 つ。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PaperNote {
    /// 書いた人の名前
    pub author: String,
    pub body: String,
    /// ほかの人にも見せるか
    pub shared: bool,
    /// 最後に書き換えた時刻（UNIX 秒）
    pub updated_at: i64,
}

/// `GET /api/notes?key=` と `PUT /api/notes` の応答。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct NotesResponse {
    pub key: String,
    /// 自分のメモ（無ければ None）
    pub mine: Option<PaperNote>,
    /// ほかの人が共有したメモ（新しい順）
    pub shared: Vec<PaperNote>,
}

/// `GET /api/notes` のクエリ。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotesQuery {
    pub key: String,
}

/// `PUT /api/notes` の body。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NotePut {
    pub key: String,
    pub body: String,
    #[serde(default)]
    pub shared: bool,
}

/// メモの本文を整える。改行は LF にそろえ、末尾の空白を落とす。空なら空（消す）。
/// 改行・タブ以外の制御文字と、長すぎるものは理由を返す。
pub fn normalize_note(body: &str) -> Result<String, String> {
    let body = body.replace("\r\n", "\n").replace('\r', "\n");
    if body.chars().any(is_forbidden) {
        return Err("メモに使えない文字があります".into());
    }
    let body = body.trim_end();
    if body.trim().is_empty() {
        return Ok(String::new());
    }
    if body.chars().count() > MAX_NOTE_CHARS {
        return Err(format!("メモは {MAX_NOTE_CHARS} 文字までです"));
    }
    Ok(body.to_string())
}

/// 改行・タブ以外の制御文字と、表示の向きを変える文字（ほかの人に見せるときに文面を偽れる）。
fn is_forbidden(c: char) -> bool {
    (c.is_control() && c != '\n' && c != '\t')
        || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_note_unifies_newlines_and_trims_the_end() {
        assert_eq!(
            normalize_note("  一行目\r\n二行目\r三行目\t \n\n").unwrap(),
            "  一行目\n二行目\n三行目"
        );
    }

    #[test]
    fn normalize_note_keeps_tabs_and_blank_lines_inside() {
        assert_eq!(normalize_note("a\tb\n\nc").unwrap(), "a\tb\n\nc");
    }

    #[test]
    fn normalize_note_returns_empty_for_blank_input() {
        assert_eq!(normalize_note(" \n\t\r\n").unwrap(), "");
    }

    #[test]
    fn normalize_note_rejects_control_characters() {
        assert!(normalize_note("a\u{0}b").is_err());
        assert!(normalize_note("a\u{1b}[31m").is_err());
        assert!(normalize_note("a\u{202e}b").is_err());
    }

    #[test]
    fn normalize_note_limits_length_in_characters() {
        let ok = "あ".repeat(MAX_NOTE_CHARS);
        assert_eq!(normalize_note(&ok).unwrap().chars().count(), MAX_NOTE_CHARS);
        assert!(normalize_note(&format!("{ok}あ")).is_err());
    }
}
