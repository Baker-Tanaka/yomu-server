//! マイライブラリとタグ（#73）。共有しなくても自分の一覧に論文を登録し、自分のタグ（説明つき）で整理して探す。
//!
//! - タグは論文（版なしの ID）か、共有された PDF（`pdf:<共有キー>`）に付ける。同じ論文ならマイライブラリと
//!   「共有された論文」で同じタグになる
//! - タグの名前は前後の空白と先頭の # を落とし、空白をまとめる。大文字・小文字の違いは同じタグとみなす
//! - API: `GET /api/my-library`、`PUT /api/my-library`、`DELETE /api/my-library?paper_id=`、
//!   `PUT /api/tags`（ある論文のタグをまとめて置き換える）、`PUT /api/tags/note`（タグの説明）

use serde::{Deserialize, Serialize};

/// タグの名前の長さの上限（文字数）
pub const MAX_TAG_CHARS: usize = 30;
/// 1 つの論文に付けられるタグの数
pub const MAX_TAGS_PER_ITEM: usize = 10;
/// タグの説明の長さの上限（文字数）
pub const MAX_TAG_NOTE_CHARS: usize = 500;
/// マイライブラリに入れられる論文の数
pub const MAX_MY_LIBRARY: usize = 2_000;
/// タグを付けられるもの（論文の ID か `pdf:<共有キー>`）の長さの上限
pub const MAX_TAG_KEY_CHARS: usize = 100;
/// タグを付けられる論文の数と、説明を書けるタグの数（1 人あたり）
pub const MAX_TAGGED_ITEMS: usize = 5_000;
pub const MAX_TAG_NOTES: usize = 1_000;

/// マイライブラリの 1 件。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct MyLibraryItem {
    /// 論文は版なしの ID、ネット記事（#79）は [`article_key`]
    pub paper_id: String,
    pub title: String,
    #[serde(default)]
    pub authors: Vec<String>,
    pub added_at: i64,
    /// ネット記事の URL（論文なら空）
    #[serde(default)]
    pub url: String,
}

impl MyLibraryResponse {
    /// この論文がマイライブラリにあるか（#82。版が付いていても同じ論文とみなす）。
    pub fn contains(&self, paper_id: &str) -> bool {
        let id = paper_id.trim();
        if id.is_empty() {
            return false;
        }
        let base = crate::library::arxiv_base_id(id).unwrap_or(id);
        self.items.iter().any(|i| i.paper_id == base)
    }
}

/// タグ（名前・説明・付けた論文の数）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TagInfo {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub count: u32,
}

/// `GET /api/my-library` の応答。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct MyLibraryResponse {
    /// 後から登録したものが上
    pub items: Vec<MyLibraryItem>,
    /// 自分のタグ（付けた数の多い順）
    pub tags: Vec<TagInfo>,
    /// 論文（か `pdf:<共有キー>`）ごとのタグ。マイライブラリに無い共有された論文の分も入る
    pub item_tags: Vec<(String, Vec<String>)>,
    /// 生成 AI から取り込んだ経緯（#97。消えないタグ）。キーはタグと同じ
    #[serde(default)]
    pub origins: Vec<(String, Vec<crate::ai_import::PaperOrigin>)>,
    /// 情報の区分（効いているもの）。キーはタグと同じ
    #[serde(default)]
    pub secrecy: Vec<(String, crate::governance::Secrecy)>,
    /// 自分のメモがある論文（一覧で、開く前から分かるように）
    #[serde(default)]
    pub noted: Vec<String>,
}

/// `PUT /api/my-library` の body。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MyLibraryPut {
    /// ネット記事を登録するときは空でよい（`url` から決める）
    #[serde(default)]
    pub paper_id: String,
    /// ネット記事は空なら URL から作る
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub authors: Vec<String>,
    /// ネット記事（#79）の URL。空なら論文
    #[serde(default)]
    pub url: String,
}

/// `DELETE /api/my-library` のクエリ。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MyLibraryQuery {
    pub paper_id: String,
}

/// `POST /api/my-library/delete` の body（選んだものをまとめて外す）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct MyLibraryDelete {
    pub ids: Vec<String>,
}

/// `PUT /api/tags` の body（`key` のタグを `tags` で置き換える。空ならすべて外す）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TagsPut {
    pub key: String,
    pub tags: Vec<String>,
}

/// `PUT /api/tags/note` の body（説明が空なら説明を消す）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TagNotePut {
    pub tag: String,
    pub description: String,
}

/// タグの名前を整える（前後の空白・先頭の # を落とし、空白をまとめる）。空・長すぎる・制御文字は理由を返す。
pub fn normalize_tag(s: &str) -> Result<String, String> {
    if s.chars().any(char::is_control) {
        return Err("タグに使えない文字があります".into());
    }
    let tag = s
        .trim()
        .trim_start_matches('#')
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if tag.is_empty() {
        return Err("タグの名前を入れてください".into());
    }
    if tag.chars().count() > MAX_TAG_CHARS {
        return Err(format!("タグは {MAX_TAG_CHARS} 文字までです"));
    }
    Ok(tag)
}

/// タグの一覧を整える（大文字・小文字を区別せず重複を除き、上限まで）。整えられないものは理由を返す。
pub fn normalize_tags(tags: &[String]) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    for t in tags {
        let t = normalize_tag(t)?;
        if !out.iter().any(|o| o.to_lowercase() == t.to_lowercase()) {
            out.push(t);
        }
    }
    if out.len() > MAX_TAGS_PER_ITEM {
        return Err(format!(
            "タグは 1 つの論文に {MAX_TAGS_PER_ITEM} 個までです"
        ));
    }
    Ok(out)
}

/// 共有された PDF のタグのキー。
pub fn pdf_tag_key(share_key: &str) -> String {
    format!("pdf:{share_key}")
}

/// 入力中の文字に合うタグの候補（すでに付けたものは除く）。前方一致を先に、どちらも付けた数の多い順。
pub fn tag_suggestions<'a>(
    known: &'a [TagInfo],
    input: &str,
    exclude: &[String],
    limit: usize,
) -> Vec<&'a str> {
    let q = input.trim().trim_start_matches('#').to_lowercase();
    let mut hits: Vec<(bool, u32, &str)> = known
        .iter()
        .filter(|t| {
            !exclude
                .iter()
                .any(|e| e.to_lowercase() == t.name.to_lowercase())
        })
        .filter_map(|t| {
            let name = t.name.to_lowercase();
            if q.is_empty() || name.starts_with(&q) {
                Some((true, t.count, t.name.as_str()))
            } else if name.contains(&q) {
                Some((false, t.count, t.name.as_str()))
            } else {
                None
            }
        })
        .collect();
    hits.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
    hits.into_iter().take(limit).map(|(_, _, n)| n).collect()
}

/// 選んだタグをすべて持つか（大文字・小文字は区別しない。選んでいなければ true）。
pub fn has_all_tags(tags: &[String], selected: &[String]) -> bool {
    selected.iter().all(|want| {
        let want = want.to_lowercase();
        tags.iter().any(|t| t.to_lowercase() == want)
    })
}

/// ネット記事の URL の長さの上限
pub const MAX_ARTICLE_URL_CHARS: usize = 2_000;
/// ネット記事の鍵の頭
pub const ARTICLE_KEY_PREFIX: &str = "web:";

/// ネット記事（#79）の URL を整える。https だけ（アプリの中の枠で開くため。http は混在コンテンツで出せない）。
/// 利用者名・パスワード付き、空白・制御文字、ホストが無いもの、長すぎるものは理由を返す。
/// サーバーはこの URL を取得しない（画面がブラウザーの枠で開くだけ）。
pub fn normalize_article_url(input: &str) -> Result<String, String> {
    let u = input.trim();
    if u.is_empty() {
        return Err("記事の URL を入れてください".into());
    }
    if u.chars().count() > MAX_ARTICLE_URL_CHARS {
        return Err(format!("URL は {MAX_ARTICLE_URL_CHARS} 文字までです"));
    }
    if u.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("URL に空白や使えない文字があります".into());
    }
    let Some((scheme, rest)) = u.split_once("://") else {
        return Err("https:// で始まる URL を入れてください".into());
    };
    if !scheme.eq_ignore_ascii_case("https") {
        return Err("https:// の記事だけ登録できます".into());
    }
    let split = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(split);
    if authority.contains('@') {
        return Err("利用者名やパスワードを含む URL は登録できません".into());
    }
    let host = authority.rsplit_once(':').map_or(authority, |(h, port)| {
        if port.bytes().all(|b| b.is_ascii_digit()) {
            h
        } else {
            authority
        }
    });
    if host.is_empty() || host.starts_with('.') || host.contains('\\') {
        return Err("URL のホスト名がありません".into());
    }
    let tail = if tail.is_empty() || !tail.starts_with('/') {
        format!("/{tail}")
    } else {
        tail.to_string()
    };
    Ok(format!(
        "https://{}{}",
        authority.to_ascii_lowercase(),
        tail
    ))
}

/// ネット記事の鍵（`web:` + URL の 64 ビットのハッシュ（FNV-1a）の 16 桁）。タグ・マイライブラリの ID に使う。
pub fn article_key(url: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in url.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{ARTICLE_KEY_PREFIX}{h:016x}")
}

/// ネット記事の鍵か。
pub fn is_article_key(key: &str) -> bool {
    key.strip_prefix(ARTICLE_KEY_PREFIX)
        .is_some_and(|h| h.len() == 16 && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// 題名を書かなかったネット記事の題名（ホスト + パス）。
pub fn article_fallback_title(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let end = rest.find(['?', '#']).unwrap_or(rest.len());
    rest[..end].trim_end_matches('/').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn article_url_accepts_https_and_normalizes_scheme_and_host() {
        assert_eq!(
            normalize_article_url("  HTTPS://Example.COM/News/Item?id=1#top ").unwrap(),
            "https://example.com/News/Item?id=1#top"
        );
        assert_eq!(
            normalize_article_url("https://example.com").unwrap(),
            "https://example.com/"
        );
    }

    #[test]
    fn article_url_rejects_unsafe_or_broken_input() {
        for bad in [
            "",
            "http://example.com/a",
            "javascript:alert(1)",
            "data:text/html,x",
            "https://user:pw@example.com/",
            "https://example.com/a b",
            "https://exa\u{0}mple.com/",
            "https:///path",
            "https://",
            "example.com/a",
        ] {
            assert!(normalize_article_url(bad).is_err(), "{bad} は断る");
        }
        let long = format!("https://example.com/{}", "a".repeat(MAX_ARTICLE_URL_CHARS));
        assert!(normalize_article_url(&long).is_err());
    }

    #[test]
    fn article_key_is_stable_and_distinct() {
        let a = article_key("https://example.com/a");
        assert_eq!(a, article_key("https://example.com/a"));
        assert_ne!(a, article_key("https://example.com/b"));
        assert!(a.starts_with(ARTICLE_KEY_PREFIX));
        assert_eq!(a.len(), ARTICLE_KEY_PREFIX.len() + 16);
        assert!(is_article_key(&a));
        assert!(!is_article_key("web:xyz"));
        assert!(!is_article_key("2301.00001"));
    }

    #[test]
    fn article_fallback_title_is_host_and_path() {
        assert_eq!(
            article_fallback_title("https://example.com/news/item?id=1"),
            "example.com/news/item"
        );
        assert_eq!(
            article_fallback_title("https://example.com/"),
            "example.com"
        );
    }

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn tags_are_normalized() {
        assert_eq!(normalize_tag("  #VLA  ").unwrap(), "VLA");
        assert_eq!(
            normalize_tag("robot   navigation").unwrap(),
            "robot navigation"
        );
        assert_eq!(normalize_tag("強化学習").unwrap(), "強化学習");
        assert!(normalize_tag("   ").is_err());
        assert!(normalize_tag("#").is_err());
        assert!(normalize_tag(&"a".repeat(MAX_TAG_CHARS + 1)).is_err());
        assert!(normalize_tag("a\u{0}b").is_err());
    }

    #[test]
    fn tag_lists_dedupe_case_insensitively_and_are_capped() {
        assert_eq!(
            normalize_tags(&s(&["VLA", "vla", " RL ", "#rl", "survey"])).unwrap(),
            s(&["VLA", "RL", "survey"])
        );
        let many: Vec<String> = (0..20).map(|i| format!("t{i}")).collect();
        assert!(normalize_tags(&many).is_err());
        assert!(normalize_tags(&s(&["ok", " "])).is_err());
        assert!(normalize_tags(&[]).unwrap().is_empty());
    }

    #[test]
    fn suggestions_prefer_prefix_then_count() {
        let known = vec![
            TagInfo {
                name: "robot learning".into(),
                description: String::new(),
                count: 2,
            },
            TagInfo {
                name: "VLA".into(),
                description: String::new(),
                count: 9,
            },
            TagInfo {
                name: "navigation robot".into(),
                description: String::new(),
                count: 5,
            },
            TagInfo {
                name: "RL".into(),
                description: String::new(),
                count: 7,
            },
        ];
        // 前方一致（robot learning）が先、含むだけ（navigation robot）は後
        assert_eq!(
            tag_suggestions(&known, "rob", &[], 8),
            vec!["robot learning", "navigation robot"]
        );
        // 空なら付けた数の多い順。付けたものは除く
        assert_eq!(
            tag_suggestions(&known, "", &s(&["vla"]), 2),
            vec!["RL", "navigation robot"]
        );
    }

    #[test]
    fn filtering_requires_all_selected_tags() {
        let tags = s(&["VLA", "RL"]);
        assert!(has_all_tags(&tags, &[]));
        assert!(has_all_tags(&tags, &s(&["vla"])));
        assert!(has_all_tags(&tags, &s(&["VLA", "rl"])));
        assert!(!has_all_tags(&tags, &s(&["VLA", "survey"])));
        assert!(!has_all_tags(&[], &s(&["VLA"])));
    }

    #[test]
    fn pdf_keys() {
        assert_eq!(pdf_tag_key("abc"), "pdf:abc");
    }

    fn lib_with(ids: &[&str]) -> MyLibraryResponse {
        MyLibraryResponse {
            items: ids
                .iter()
                .map(|id| MyLibraryItem {
                    paper_id: id.to_string(),
                    title: "t".into(),
                    authors: vec![],
                    added_at: 0,
                    url: String::new(),
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn contains_matches_versioned_and_bare_ids() {
        let lib = lib_with(&["1706.03762", "10.1101/2024.01.01.123456"]);
        assert!(lib.contains("1706.03762"));
        assert!(lib.contains("1706.03762v5"));
        assert!(lib.contains("10.1101/2024.01.01.123456"));
        assert!(!lib.contains("2005.14165"));
        assert!(!lib.contains(""));
    }
}
