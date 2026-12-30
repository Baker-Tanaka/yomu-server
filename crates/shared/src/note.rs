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

/// メモの簡易エディタ（#86）のボタン。選んだ範囲（無ければカーソルの位置）に Markdown の記号を付ける。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MdAction {
    Bold,
    Italic,
    Code,
    Link,
    Heading,
    Bullet,
    Numbered,
    Quote,
}

impl MdAction {
    pub const ALL: [MdAction; 8] = [
        MdAction::Bold,
        MdAction::Italic,
        MdAction::Heading,
        MdAction::Bullet,
        MdAction::Numbered,
        MdAction::Quote,
        MdAction::Code,
        MdAction::Link,
    ];
}

/// `text` の `sel`（文字の番号。始まり・終わり、順は問わない）に `action` の記号を付けた文と、付けたあとの選択。
///
/// - 太字・斜体・コード: 選んだ文字を記号で囲む（選んでいなければ仮の文字を入れて選ぶ）
/// - リンク: 選んだ文字をリンクの文字にし、URL の所を選ぶ
/// - 見出し・箇条書き・番号・引用: 選んだ行の頭に記号を付ける（どの行にも付いていれば外す）
pub fn apply_markdown(
    text: &str,
    sel: (usize, usize),
    action: MdAction,
) -> (String, (usize, usize)) {
    let chars: Vec<char> = text.chars().collect();
    let len = chars.len();
    let (s, e) = (sel.0.min(sel.1).min(len), sel.0.max(sel.1).min(len));
    let before: String = chars[..s].iter().collect();
    let picked: String = chars[s..e].iter().collect();
    let after: String = chars[e..].iter().collect();
    let wrap = |mark: &str, placeholder: &str| {
        let inner = if picked.is_empty() {
            placeholder
        } else {
            picked.as_str()
        };
        let m = mark.chars().count();
        let n = inner.chars().count();
        (
            format!("{before}{mark}{inner}{mark}{after}"),
            (s + m, s + m + n),
        )
    };
    match action {
        MdAction::Bold => wrap("**", "太字"),
        MdAction::Italic => wrap("*", "斜体"),
        MdAction::Code => wrap("`", "コード"),
        MdAction::Link => {
            let label = if picked.is_empty() {
                "リンクの文字"
            } else {
                picked.as_str()
            };
            let n = label.chars().count();
            let url = "https://";
            let out = format!("{before}[{label}]({url}){after}");
            if picked.is_empty() {
                (out, (s + 1, s + 1 + n))
            } else {
                let start = s + n + 3;
                (out, (start, start + url.chars().count()))
            }
        }
        MdAction::Heading | MdAction::Bullet | MdAction::Numbered | MdAction::Quote => {
            prefix_lines(&chars, s, e, action)
        }
    }
}

/// 行の頭の記号（番号は 1 から振る）。
fn line_prefix(action: MdAction, n: usize) -> String {
    match action {
        MdAction::Heading => "## ".into(),
        MdAction::Bullet => "- ".into(),
        MdAction::Numbered => format!("{n}. "),
        _ => "> ".into(),
    }
}

/// 行の頭に `action` の記号があれば、その長さ（文字数）。
fn existing_prefix(line: &str, action: MdAction) -> Option<usize> {
    match action {
        MdAction::Numbered => {
            let digits = line.chars().take_while(char::is_ascii_digit).count();
            (digits > 0 && line[digits..].starts_with(". ")).then_some(digits + 2)
        }
        _ => {
            let p = line_prefix(action, 1);
            line.starts_with(&p).then(|| p.chars().count())
        }
    }
}

fn prefix_lines(chars: &[char], s: usize, e: usize, action: MdAction) -> (String, (usize, usize)) {
    let start = chars[..s]
        .iter()
        .rposition(|&c| c == '\n')
        .map_or(0, |i| i + 1);
    let end = chars[e..]
        .iter()
        .position(|&c| c == '\n')
        .map_or(chars.len(), |i| e + i);
    let block: String = chars[start..end].iter().collect();
    let lines: Vec<&str> = block.split('\n').collect();
    let remove = lines.iter().all(|l| existing_prefix(l, action).is_some());
    let changed: Vec<String> = lines
        .iter()
        .enumerate()
        .map(
            |(i, l)| match existing_prefix(l, action).filter(|_| remove) {
                Some(n) => l.chars().skip(n).collect(),
                None => format!("{}{l}", line_prefix(action, i + 1)),
            },
        )
        .collect();
    let new_block = changed.join("\n");
    let head: String = chars[..start].iter().collect();
    let tail: String = chars[end..].iter().collect();
    let new_end = start + new_block.chars().count();
    (format!("{head}{new_block}{tail}"), (start, new_end))
}

/// メモの中のリンクとして開いてよい URL（http・https だけ）。
pub fn is_safe_link(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    ["https://", "http://"]
        .iter()
        .any(|scheme| lower.starts_with(scheme) && lower.len() > scheme.len())
}

/// 閉じているときに出す、メモの頭（Markdown の行頭の記号と強調の記号を落とした 1 行目）。
pub fn note_preview(body: &str, max_chars: usize) -> String {
    let line = body
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let mut rest = line;
    loop {
        let trimmed = rest.trim_start_matches('#').trim_start();
        let trimmed = ["> ", "- ", "* ", "+ "]
            .iter()
            .find_map(|m| trimmed.strip_prefix(m))
            .unwrap_or(trimmed);
        let digits = trimmed.chars().take_while(char::is_ascii_digit).count();
        let trimmed = if digits > 0 {
            trimmed[digits..].strip_prefix(". ").unwrap_or(trimmed)
        } else {
            trimmed
        };
        if trimmed.len() == rest.len() {
            break;
        }
        rest = trimmed;
    }
    let plain = strip_links(rest)
        .replace("**", "")
        .replace("__", "")
        .replace('`', "");
    let mut out: String = plain.chars().take(max_chars).collect();
    if plain.chars().count() > max_chars {
        out.push('…');
    }
    out
}

/// `[文字](URL)` を文字だけにする。
fn strip_links(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(open) = rest.find('[') {
        let after = &rest[open + 1..];
        let Some(close) = after.find("](") else {
            break;
        };
        let Some(end) = after[close + 2..].find(')') else {
            break;
        };
        out.push_str(&rest[..open]);
        out.push_str(&after[..close]);
        rest = &after[close + 2 + end + 1..];
    }
    out.push_str(rest);
    out
}

/// 引用の中の TeX の書き方を、読める文字にする（`$d_{\text{model}}$` → `d_model`）。数式を描けない所で使う。
pub fn plain_tex(s: &str) -> String {
    const SIGNS: &[(&str, &str)] = &[
        ("times", "×"),
        ("cdot", "·"),
        ("leq", "≤"),
        ("geq", "≥"),
        ("le", "≤"),
        ("ge", "≥"),
        ("approx", "≈"),
        ("sim", "~"),
        ("pm", "±"),
        ("to", "→"),
        ("rightarrow", "→"),
        ("infty", "∞"),
        ("alpha", "α"),
        ("beta", "β"),
        ("gamma", "γ"),
        ("delta", "δ"),
        ("epsilon", "ε"),
        ("lambda", "λ"),
        ("mu", "μ"),
        ("sigma", "σ"),
        ("theta", "θ"),
        ("pi", "π"),
    ];
    let signs = s.matches('$').count();
    let paired = signs >= 2 && signs.is_multiple_of(2);
    if !paired && !s.contains('\\') {
        return s.to_string();
    }
    let s = if paired {
        s.replace('$', "")
    } else {
        s.to_string()
    };
    let mut out = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' | '}' => {}
            '\\' => {
                let mut name = String::new();
                while let Some(n) = chars.next_if(|n| n.is_ascii_alphabetic()) {
                    name.push(n);
                }
                // 知らない命令（\text・\mathbb など）は、名前だけを除いて中身を残す
                if let Some((_, sign)) = SIGNS.iter().find(|(n, _)| *n == name) {
                    out.push_str(sign);
                }
            }
            c => out.push(c),
        }
    }
    crate::normalize_whitespace(&out)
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

    #[test]
    fn apply_markdown_wraps_the_selection_and_keeps_it_selected() {
        let (t, sel) = apply_markdown("重要な点", (0, 2), MdAction::Bold);
        assert_eq!(t, "**重要**な点");
        assert_eq!(sel, (2, 4));
        let (t, sel) = apply_markdown("ab", (2, 0), MdAction::Italic);
        assert_eq!(t, "*ab*");
        assert_eq!(sel, (1, 3));
        let (t, _) = apply_markdown("x = 1", (0, 5), MdAction::Code);
        assert_eq!(t, "`x = 1`");
    }

    #[test]
    fn apply_markdown_inserts_a_placeholder_without_selection() {
        let (t, sel) = apply_markdown("ab", (1, 1), MdAction::Bold);
        assert_eq!(t, "a**太字**b");
        // 仮の文字を選んだままにして、すぐ打ち替えられるように
        assert_eq!(sel, (3, 5));
        let (t, sel) = apply_markdown("", (0, 0), MdAction::Link);
        assert_eq!(t, "[リンクの文字](https://)");
        assert_eq!(sel, (1, 7));
    }

    #[test]
    fn apply_markdown_links_the_selected_text() {
        let (t, sel) = apply_markdown("see arXiv", (4, 9), MdAction::Link);
        assert_eq!(t, "see [arXiv](https://)");
        // URL の所を選ぶ
        assert_eq!(sel, (12, 20));
    }

    #[test]
    fn apply_markdown_prefixes_every_selected_line() {
        let (t, sel) = apply_markdown("one\ntwo\nthree", (1, 5), MdAction::Bullet);
        assert_eq!(t, "- one\n- two\nthree");
        assert_eq!(sel, (0, 11));
        let (t, _) = apply_markdown("a\nb", (0, 3), MdAction::Numbered);
        assert_eq!(t, "1. a\n2. b");
        let (t, _) = apply_markdown("a", (1, 1), MdAction::Quote);
        assert_eq!(t, "> a");
        let (t, _) = apply_markdown("見出し", (0, 0), MdAction::Heading);
        assert_eq!(t, "## 見出し");
    }

    #[test]
    fn apply_markdown_removes_the_prefix_when_all_lines_have_it() {
        let (t, _) = apply_markdown("- one\n- two", (0, 11), MdAction::Bullet);
        assert_eq!(t, "one\ntwo");
        let (t, _) = apply_markdown("## 見出し", (3, 3), MdAction::Heading);
        assert_eq!(t, "見出し");
    }

    #[test]
    fn apply_markdown_clamps_a_selection_past_the_end() {
        let (t, sel) = apply_markdown("ab", (5, 9), MdAction::Bold);
        assert_eq!(t, "ab**太字**");
        assert_eq!(sel, (4, 6));
    }

    #[test]
    fn only_http_links_are_safe() {
        assert!(is_safe_link("https://arxiv.org/abs/1706.03762"));
        assert!(is_safe_link("HTTP://example.com"));
        assert!(!is_safe_link("javascript:alert(1)"));
        assert!(!is_safe_link(" javascript:alert(1)"));
        assert!(!is_safe_link("data:text/html,x"));
        assert!(!is_safe_link("/api/notes"));
        assert!(!is_safe_link("https://"));
    }

    #[test]
    fn note_preview_strips_markdown_marks() {
        assert_eq!(note_preview("## 要点\n本文", 60), "要点");
        assert_eq!(note_preview("- **大事** な `x`", 60), "大事 な x");
        assert_eq!(note_preview("> 引用です", 3), "引用で…");
        assert_eq!(note_preview("\n\n二行目から", 60), "二行目から");
        assert_eq!(note_preview("[論文](https://x)", 60), "論文");
    }

    #[test]
    fn formulas_in_a_quote_become_readable_text() {
        assert_eq!(
            plain_tex(r"dimension $d_{\text{model}}=512$ and $h=8$"),
            "dimension d_model=512 and h=8"
        );
        assert_eq!(plain_tex(r"$\mathbb{R}^{n}$ \times 3"), "R^n × 3");
        assert_eq!(plain_tex("costs $5"), "costs $5");
    }
}
