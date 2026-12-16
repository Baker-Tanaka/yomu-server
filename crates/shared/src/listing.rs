//! 一覧の見せ方の部品（#98・#99）: 文字での絞り込みと、多すぎるタグの折りたたみ。

/// すべての語（空白で区切る）が、どれかの欄に含まれるか。大文字・小文字と全角・半角の空白は区別しない。
/// 検索語が空なら true（絞り込まない）。
pub fn matches_query(fields: &[&str], query: &str) -> bool {
    let q = query.to_lowercase();
    let terms: Vec<&str> = q.split_whitespace().collect();
    if terms.is_empty() {
        return true;
    }
    let haystacks: Vec<String> = fields.iter().map(|f| f.to_lowercase()).collect();
    terms
        .iter()
        .all(|t| haystacks.iter().any(|h| h.contains(t)))
}

/// `items` のうち出す分と、隠した数。`expanded` なら全部出す。
pub fn split_visible<T>(items: &[T], limit: usize, expanded: bool) -> (&[T], usize) {
    if expanded || items.len() <= limit {
        (items, 0)
    } else {
        (&items[..limit], items.len() - limit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_term_must_match_some_field() {
        let f = ["Attention Is All You Need", "A. Vaswani", "transformer"];
        assert!(matches_query(&f, ""));
        assert!(matches_query(&f, "   "));
        assert!(matches_query(&f, "attention"));
        assert!(matches_query(&f, "ATTENTION vaswani"));
        assert!(
            matches_query(&f, "transformer　need"),
            "全角の空白でも区切る"
        );
        assert!(!matches_query(&f, "attention bert"));
        assert!(!matches_query(&[], "x"));
        assert!(matches_query(&["日本語の題名"], "題名"));
    }

    #[test]
    fn tags_fold_after_the_limit_unless_expanded() {
        let tags: Vec<u32> = (0..9).collect();
        assert_eq!(split_visible(&tags, 5, false), (&tags[..5], 4));
        assert_eq!(split_visible(&tags, 5, true), (&tags[..], 0));
        assert_eq!(split_visible(&tags, 9, false), (&tags[..], 0));
        assert_eq!(split_visible::<u32>(&[], 5, false).1, 0);
    }
}
