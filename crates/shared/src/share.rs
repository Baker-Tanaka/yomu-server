//! 共有: 論文（と読んでいる位置）を開くリンクと、論文ライブラリのツリーの書き出し。
//!
//! リンクは `/?paper=<論文の URL>&b=<段落の番号>&h=<段落の書き出しのハッシュ>` の形。
//! 開くのは同じサーバーにログインしている人だけ（論文と図のキャッシュは共有なので、別の利用者でも同じ本文になる）。
//! 段落の番号は論文の版が変わるとずれるので、書き出しのハッシュでも照合する（[`snippet_hash`]）。
//!
//! アップロードした PDF は `/?pdf=<共有キー>&p=<ページ>`。共有キーは中身の SHA-256 で、リンクを開いた人の PDF に加わる。
//!
//! 選んだ範囲のリンク（#93）は、どちらにも `&q=<選んだ文字>` を足す。開くとその位置へ移り、その文字に印を付ける。
//! Word・PowerPoint・Markdown に引用として貼れるよう、引用文とリンクを組み立てる（[`citation`]）。
//! 論文の QR（#95）は論文のリンクをそのまま QR にし、読むときは別のサーバーのリンクでも論文の URL を取り出して開く（[`paper_from_scan`]）。

use crate::library::{LibraryNode, tree_order};

/// リンクで指す、論文の中の位置
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharePosition {
    /// 本文の段落の番号（0 から）
    pub block: u32,
    /// 段落の書き出しのハッシュ（[`snippet_hash`]）。空なら番号だけで探す
    pub hash: String,
    /// 選んだ文字（#93。空なら段落だけ。開いたときに印を付ける）
    pub quote: String,
}

/// 共有リンクの中身
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShareTarget {
    /// 論文の URL（`/api/paper?url=` にそのまま渡す）
    pub paper_url: String,
    pub position: Option<SharePosition>,
}

/// 論文の URL として受け付ける長さの上限（それより長いリンクは無視する）
const MAX_PAPER_URL_CHARS: usize = 2_000;
/// ハッシュの桁数
const HASH_HEX_LEN: usize = 8;
/// リンクに入れる選んだ文字の上限（文字数。長い選択は頭だけ入れ、探すのに使う）
pub const MAX_QUOTE_CHARS: usize = 200;

/// リンクに入れる選んだ文字: 空白をまとめ、[`MAX_QUOTE_CHARS`] 文字までにする（切ったら … は付けない）。
pub fn link_quote(text: &str) -> String {
    crate::normalize_whitespace(text)
        .chars()
        .take(MAX_QUOTE_CHARS)
        .collect()
}

/// 引用としてコピーする形（#93）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CiteFormat {
    /// リンクだけ
    Link,
    /// Markdown の引用（`> 引用文` と `— [題名](リンク)`）
    Markdown,
    /// 引用文・題名・リンクの 3 行（Word・PowerPoint に貼る）
    Plain,
}

/// 選んだ文字 `quote` を、論文の題名 `title` とこのアプリのリンク `link` を添えて引用の形にする。
pub fn citation(format: CiteFormat, quote: &str, title: &str, link: &str) -> String {
    match format {
        CiteFormat::Link => link.to_string(),
        CiteFormat::Markdown => {
            let quoted: Vec<String> = quote
                .trim()
                .lines()
                .map(|l| format!("> {}", l.trim()))
                .collect();
            let title = title.replace('[', "\\[").replace(']', "\\]");
            format!("{}\n>\n> — [{title}]({link})", quoted.join("\n"))
        }
        CiteFormat::Plain => format!(
            "“{}”\n— {title}\n{link}",
            crate::normalize_whitespace(quote)
        ),
    }
}

/// QR で開いてよい論文のサイト（サーバーの ALLOWED_HOSTS の論文のページ）
const SCAN_PAPER_HOSTS: &[&str] = &[
    "arxiv.org",
    "www.arxiv.org",
    "biorxiv.org",
    "www.biorxiv.org",
    "medrxiv.org",
    "www.medrxiv.org",
    "chemrxiv.org",
    "www.chemrxiv.org",
];

/// QR で読んだ文字列から開く論文（#95）。このアプリの論文のリンク（どのサーバーのものでも）か、
/// 論文の URL・arXiv ID なら返す。PDF のリンク（そのサーバーにしか無い）などは None。
pub fn paper_from_scan(text: &str) -> Option<ShareTarget> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    // このアプリの論文のリンク（`?paper=`）
    if let Some((_, query)) = text.split_once('?')
        && let Some(target) = parse_share_query(query)
    {
        return Some(target);
    }
    let url = crate::paper_url_from_input(text)?;
    let host = url
        .split_once("://")
        .map(|(_, rest)| rest.split(['/', '?', '#', ':']).next().unwrap_or(""))?
        .to_ascii_lowercase();
    SCAN_PAPER_HOSTS
        .contains(&host.as_str())
        .then_some(ShareTarget {
            paper_url: url,
            position: None,
        })
}

/// 段落の書き出しのハッシュ（FNV-1a 32 ビットの 16 進 8 桁）。リンクを短く保ちつつ、版の違いで段落がずれたことに気づくため。
pub fn snippet_hash(snippet_key: &str) -> String {
    let mut h: u32 = 0x811c_9dc5;
    for b in snippet_key.as_bytes() {
        h ^= u32::from(*b);
        h = h.wrapping_mul(0x0100_0193);
    }
    format!("{h:08x}")
}

/// 共有リンクのクエリ（`?paper=...`）。`origin`（例: `https://mac.example.ts.net`）の後ろに付けて使う。
pub fn share_query(target: &ShareTarget) -> String {
    let mut q = format!("?paper={}", percent_encode(&target.paper_url));
    if let Some(pos) = &target.position {
        q.push_str(&format!("&b={}", pos.block));
        if !pos.hash.is_empty() {
            q.push_str(&format!("&h={}", pos.hash));
        }
        if !pos.quote.is_empty() {
            q.push_str(&format!("&q={}", percent_encode(&pos.quote)));
        }
    }
    q
}

/// 開いた URL に `a11y=1` があるか。あれば画面のウィジェットの木（AccessKit）を `window.__egui_a11y` に出す
/// （テストと AI エージェントが、座標ではなく役割と名前でボタンを押すため。vendor/egui-web-skills）。
pub fn a11y_requested(search: &str) -> bool {
    search
        .trim_start_matches('?')
        .split('&')
        .any(|pair| pair == "a11y=1")
}

/// `location.search`（先頭の `?` はあってもなくてもよい）から共有リンクを読む。`paper` が無ければ None。
/// 位置は、段落の番号が読めたときだけ。ハッシュは 16 進 8 桁でなければ捨てる。
pub fn parse_share_query(search: &str) -> Option<ShareTarget> {
    let mut paper = None;
    let mut block = None;
    let mut hash = String::new();
    let mut quote = String::new();
    for pair in search.trim_start_matches('?').split('&') {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        match k {
            "paper" => paper = percent_decode(v),
            "b" => block = v.parse::<u32>().ok(),
            "q" => {
                quote = percent_decode(v)
                    .map(|q| link_quote(&q))
                    .unwrap_or_default()
            }
            "h" if v.len() == HASH_HEX_LEN && v.bytes().all(|c| c.is_ascii_hexdigit()) => {
                hash = v.to_ascii_lowercase();
            }
            _ => {}
        }
    }
    let paper_url = paper?.trim().to_string();
    if paper_url.is_empty() || paper_url.chars().count() > MAX_PAPER_URL_CHARS {
        return None;
    }
    Some(ShareTarget {
        paper_url,
        position: block.map(|block| SharePosition { block, hash, quote }),
    })
}

/// PDF の共有リンクの中身（`/?pdf=<共有キー>&p=<ページ>`）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdfShareTarget {
    /// PDF の共有キー（[`crate::pdf::is_share_key`]）
    pub key: String,
    /// 開くページ（1 から）
    pub page: Option<u32>,
    /// 選んだ文字（#93。空なら無し。開いたときにそのページで選ぶ）
    pub quote: String,
}

/// PDF の共有リンクのクエリ（`?pdf=...`）。
pub fn pdf_share_query(target: &PdfShareTarget) -> String {
    let mut q = format!("?pdf={}", target.key);
    if let Some(page) = target.page {
        q.push_str(&format!("&p={page}"));
    }
    if !target.quote.is_empty() {
        q.push_str(&format!("&q={}", percent_encode(&target.quote)));
    }
    q
}

/// `location.search` から PDF の共有リンクを読む。`pdf` が無い・キーの形が違うなら None。
/// ページは 1 以上の数のときだけ。
pub fn parse_pdf_share_query(search: &str) -> Option<PdfShareTarget> {
    let mut key = None;
    let mut page = None;
    let mut quote = String::new();
    for pair in search.trim_start_matches('?').split('&') {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        match k {
            "pdf" => key = Some(v.to_ascii_lowercase()),
            "p" => page = v.parse::<u32>().ok().filter(|p| *p > 0),
            "q" => {
                quote = percent_decode(v)
                    .map(|q| link_quote(&q))
                    .unwrap_or_default()
            }
            _ => {}
        }
    }
    let key = key.filter(|k| crate::pdf::is_share_key(k))?;
    Some(PdfShareTarget { key, page, quote })
}

/// 英数字と `-_.~` 以外を %XX にする（URL のクエリの値に入れるため）。
fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// %XX と `+`（空白）を戻す。壊れた %XX や UTF-8 でないものは None。
fn percent_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                let hex = s.get(i + 1..i + 3)?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

/// 論文ライブラリのツリーを Markdown の入れ子のリストにする（題名に arXiv へのリンク、著者を添える）。
/// ほかの人に送ったりメモに貼ったりできるよう、アプリの外でも開ける arXiv の URL を使う。
pub fn tree_markdown(nodes: &[LibraryNode]) -> String {
    let mut out = String::new();
    for (i, depth) in tree_order(nodes) {
        let n = &nodes[i];
        let title = if n.title.trim().is_empty() {
            n.paper_id.as_str()
        } else {
            n.title.trim()
        };
        out.push_str(&"  ".repeat(depth));
        out.push_str(&format!(
            "- [{}](https://arxiv.org/abs/{})",
            markdown_escape(title),
            n.paper_id
        ));
        let authors = n
            .authors
            .iter()
            .map(|a| a.trim())
            .filter(|a| !a.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        if !authors.is_empty() {
            out.push_str(&format!(" — {}", markdown_escape(&authors)));
        }
        out.push('\n');
    }
    out
}

/// リンクの文字や改行で Markdown が崩れないようにする。
fn markdown_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.split_whitespace().collect::<Vec<_>>().join(" ").chars() {
        if matches!(c, '[' | ']' | '(' | ')' | '*' | '_' | '`' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str, parent: Option<&str>, title: &str, authors: &[&str], at: i64) -> LibraryNode {
        LibraryNode {
            paper_id: id.into(),
            parent_id: parent.map(Into::into),
            title: title.into(),
            authors: authors.iter().map(|a| a.to_string()).collect(),
            summary: String::new(),
            added_at: at,
        }
    }

    #[test]
    fn query_round_trips() {
        let target = ShareTarget {
            paper_url: "https://arxiv.org/abs/1706.03762v7?x=1&y=日本".into(),
            position: Some(SharePosition {
                block: 12,
                hash: snippet_hash("Attention is all you need"),
                quote: String::new(),
            }),
        };
        let q = share_query(&target);
        assert!(q.starts_with("?paper=https%3A%2F%2Farxiv.org%2Fabs%2F1706.03762v7"));
        assert!(!q[1..].contains('?'));
        assert_eq!(parse_share_query(&q), Some(target.clone()));
        // 先頭の ? が無くてもよい
        assert_eq!(parse_share_query(&q[1..]), Some(target));

        let plain = ShareTarget {
            paper_url: "https://www.biorxiv.org/content/10.1101/2020.01.01.000001v1".into(),
            position: None,
        };
        assert_eq!(parse_share_query(&share_query(&plain)), Some(plain));
    }

    #[test]
    fn pdf_query_round_trips() {
        let key = "ab".repeat(32);
        let t = PdfShareTarget {
            key: key.clone(),
            page: Some(7),
            quote: String::new(),
        };
        let q = pdf_share_query(&t);
        assert_eq!(q, format!("?pdf={key}&p=7"));
        assert_eq!(parse_pdf_share_query(&q), Some(t));
        let plain = PdfShareTarget {
            key,
            page: None,
            quote: String::new(),
        };
        assert_eq!(
            parse_pdf_share_query(&pdf_share_query(&plain)),
            Some(plain.clone())
        );
        // 論文のリンクとは混ざらない
        assert_eq!(parse_share_query(&pdf_share_query(&plain)), None);
        assert_eq!(parse_pdf_share_query("?paper=x"), None);
    }

    #[test]
    fn pdf_query_rejects_broken_links() {
        assert_eq!(parse_pdf_share_query(""), None);
        assert_eq!(parse_pdf_share_query("?pdf=abc"), None);
        assert_eq!(parse_pdf_share_query("?p=3"), None);
        let key = "0f".repeat(32);
        // 大文字は小文字にそろえる。ページが 0 や数でなければ先頭から開く
        let upper = parse_pdf_share_query(&format!("?pdf={}&p=0", key.to_uppercase()));
        assert_eq!(
            upper,
            Some(PdfShareTarget {
                key: key.clone(),
                page: None,
                quote: String::new(),
            })
        );
        assert_eq!(
            parse_pdf_share_query(&format!("?pdf={key}&p=x")).and_then(|t| t.page),
            None
        );
    }

    #[test]
    fn parse_rejects_broken_links() {
        assert_eq!(parse_share_query(""), None);
        assert_eq!(parse_share_query("?b=3"), None);
        assert_eq!(parse_share_query("?paper="), None);
        assert_eq!(parse_share_query("?paper=%E3%81"), None);
        assert_eq!(parse_share_query("?paper=%zz"), None);
        let long = format!("?paper={}", "a".repeat(MAX_PAPER_URL_CHARS + 1));
        assert_eq!(parse_share_query(&long), None);
        // 位置が読めなければ論文だけ開く。ハッシュの形が違えば捨てる
        let t = parse_share_query("?paper=1706.03762&b=x&h=12345678").unwrap();
        assert_eq!(t.paper_url, "1706.03762");
        assert_eq!(t.position, None);
        let t = parse_share_query("?paper=1706.03762&b=4&h=<script>").unwrap();
        assert_eq!(
            t.position,
            Some(SharePosition {
                block: 4,
                hash: String::new(),
                quote: String::new(),
            })
        );
        let t = parse_share_query("?paper=a+b&b=1&h=ABCDEF01&other=1").unwrap();
        assert_eq!(t.paper_url, "a b");
        assert_eq!(t.position.unwrap().hash, "abcdef01");
    }

    #[test]
    fn hash_is_stable_and_short() {
        assert_eq!(snippet_hash(""), "811c9dc5");
        assert_eq!(snippet_hash("a"), "e40c292c");
        assert_ne!(snippet_hash("Introduction"), snippet_hash("Introductio"));
        assert_eq!(snippet_hash("段落").len(), 8);
    }

    #[test]
    fn tree_as_markdown() {
        let nodes = vec![
            node(
                "2001.00002",
                Some("2001.00001"),
                "Child [v2]",
                &["B. Bee"],
                2,
            ),
            node(
                "2001.00001",
                None,
                "Root  paper\nline",
                &["A. Ay", " ", "C. Cee"],
                1,
            ),
            node("2001.00003", None, "", &[], 3),
        ];
        assert_eq!(
            tree_markdown(&nodes),
            "- [Root paper line](https://arxiv.org/abs/2001.00001) — A. Ay, C. Cee\n\
             \x20 - [Child \\[v2\\]](https://arxiv.org/abs/2001.00002) — B. Bee\n\
             - [2001.00003](https://arxiv.org/abs/2001.00003)\n"
        );
        assert_eq!(tree_markdown(&[]), "");
    }

    #[test]
    fn quote_round_trips_in_paper_and_pdf_links() {
        let target = ShareTarget {
            paper_url: "https://arxiv.org/abs/1706.03762".into(),
            position: Some(SharePosition {
                block: 3,
                hash: snippet_hash("x"),
                quote: "attention & recurrence = 100%".into(),
            }),
        };
        let q = share_query(&target);
        assert!(
            q.contains("&q=attention%20%26%20recurrence%20%3D%20100%25"),
            "{q}"
        );
        assert_eq!(parse_share_query(&q), Some(target));
        let key = "ab".repeat(32);
        let pdf = PdfShareTarget {
            key,
            page: Some(2),
            quote: "日本語の 引用".into(),
        };
        assert_eq!(parse_pdf_share_query(&pdf_share_query(&pdf)), Some(pdf));
    }

    #[test]
    fn quote_in_links_is_normalized_and_bounded() {
        let long = "a ".repeat(MAX_QUOTE_CHARS);
        let t = parse_share_query(&format!("?paper=x&b=1&q={}", long.replace(' ', "+"))).unwrap();
        assert_eq!(t.position.unwrap().quote.chars().count(), MAX_QUOTE_CHARS);
        // 位置が無ければ引用も使わない
        assert_eq!(parse_share_query("?paper=x&q=abc").unwrap().position, None);
        let t = parse_share_query("?paper=x&b=1&q=%20%20a%0A%0Ab%20").unwrap();
        assert_eq!(t.position.unwrap().quote, "a b");
        assert_eq!(link_quote("  one\n two  "), "one two");
        assert_eq!(
            link_quote(&"あ".repeat(500)).chars().count(),
            MAX_QUOTE_CHARS
        );
    }

    #[test]
    fn citation_formats() {
        let link = "https://mac.example.ts.net/?paper=x";
        assert_eq!(citation(CiteFormat::Link, "q", "T", link), link);
        assert_eq!(
            citation(CiteFormat::Markdown, "line one\nline two", "A [B] C", link),
            format!("> line one\n> line two\n>\n> — [A \\[B\\] C]({link})")
        );
        assert_eq!(
            citation(CiteFormat::Plain, "  quoted   text ", "Title", link),
            format!("“quoted text”\n— Title\n{link}")
        );
    }

    #[test]
    fn scanned_links_open_the_paper_on_this_server() {
        // 別のサーバーのリンクでも論文の URL と位置を取り出す
        let t = paper_from_scan(
            "https://other.example.ts.net/?paper=https%3A%2F%2Farxiv.org%2Fabs%2F1706.03762&b=2&h=811c9dc5",
        )
        .unwrap();
        assert_eq!(t.paper_url, "https://arxiv.org/abs/1706.03762");
        assert_eq!(t.position.unwrap().block, 2);
        // 論文の URL・ID そのもの
        let t = paper_from_scan(" https://arxiv.org/abs/2509.19480v2 ").unwrap();
        assert!(t.paper_url.contains("2509.19480"), "{}", t.paper_url);
        assert!(paper_from_scan("arXiv:1706.03762").is_some());
        // 論文ではないもの
        assert_eq!(paper_from_scan("https://example.com/news"), None);
        assert_eq!(
            paper_from_scan(&format!("https://x/?pdf={}", "ab".repeat(32))),
            None
        );
        assert_eq!(paper_from_scan("YOMU1:abc"), None);
        assert_eq!(paper_from_scan(""), None);
    }

    #[test]
    fn the_a11y_bridge_is_asked_for_only_by_a11y_1() {
        assert!(a11y_requested("?a11y=1"));
        assert!(a11y_requested(
            "?paper=https%3A%2F%2Farxiv.org%2Fabs%2F1&a11y=1"
        ));
        assert!(!a11y_requested(""));
        assert!(!a11y_requested("?a11y=0"));
        assert!(!a11y_requested("?a11y"));
        assert!(!a11y_requested("?xa11y=1"));
    }
}
