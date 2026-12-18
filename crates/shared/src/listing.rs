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

/// AI からの取り込み 1 回分のまとまり（#105）: 同じ AI・同じ調べものの論文。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OriginBatch {
    pub ai: String,
    pub purpose: String,
    /// その印の付いた論文の数
    pub count: usize,
    /// いちばん新しい取り込みの時刻（秒）
    pub latest: i64,
}

impl OriginBatch {
    /// 絞り込みのチップに出す名前
    pub fn label(&self) -> String {
        if self.purpose.is_empty() {
            self.ai.clone()
        } else {
            format!("{}・{}", self.ai, self.purpose)
        }
    }
}

/// 論文ごとの取り込みの印から、取り込みのまとまり（AI と調べものの組）を新しい順に作る。
pub fn origin_batches(
    origins: &[(String, Vec<crate::ai_import::PaperOrigin>)],
) -> Vec<OriginBatch> {
    let mut batches: Vec<OriginBatch> = Vec::new();
    for (_, list) in origins {
        for o in list {
            match batches
                .iter_mut()
                .find(|b| b.ai == o.ai && b.purpose == o.purpose)
            {
                Some(b) => {
                    b.count += 1;
                    b.latest = b.latest.max(o.imported_at);
                }
                None => batches.push(OriginBatch {
                    ai: o.ai.clone(),
                    purpose: o.purpose.clone(),
                    count: 1,
                    latest: o.imported_at,
                }),
            }
        }
    }
    batches.sort_by(|a, b| b.latest.cmp(&a.latest).then_with(|| a.ai.cmp(&b.ai)));
    batches
}

/// 論文の取り込みの印が、選んだまとまり（None ならどれか 1 つでも）に入るか。
pub fn in_batch(origins: &[crate::ai_import::PaperOrigin], batch: Option<(&str, &str)>) -> bool {
    match batch {
        None => !origins.is_empty(),
        Some((ai, purpose)) => origins.iter().any(|o| o.ai == ai && o.purpose == purpose),
    }
}

/// 共有の範囲（グループの番号）に、選んだグループが入るか（#105・#106）。None はどれかのグループに共有したもの。
/// 全員に公開したもの（範囲が空）はグループの一覧には出さない。
pub fn in_group(scope: &[i64], group: Option<i64>) -> bool {
    match group {
        None => !scope.is_empty(),
        Some(g) => scope.contains(&g),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai_import::PaperOrigin;

    fn origin(ai: &str, purpose: &str, at: i64) -> PaperOrigin {
        PaperOrigin {
            ai: ai.into(),
            purpose: purpose.into(),
            imported_at: at,
        }
    }

    #[test]
    fn origins_are_grouped_by_ai_and_purpose_newest_first() {
        let origins = vec![
            ("a".to_string(), vec![origin("Claude Code", "VLA", 10)]),
            (
                "b".to_string(),
                vec![origin("Claude Code", "VLA", 30), origin("ChatGPT", "", 20)],
            ),
        ];
        let b = origin_batches(&origins);
        assert_eq!(b.len(), 2);
        assert_eq!(
            (b[0].label(), b[0].count, b[0].latest),
            ("Claude Code・VLA".into(), 2, 30)
        );
        assert_eq!(b[1].label(), "ChatGPT");
        assert!(origin_batches(&[]).is_empty());
        let item = [origin("ChatGPT", "", 20)];
        assert!(in_batch(&item, None));
        assert!(in_batch(&item, Some(("ChatGPT", ""))));
        assert!(!in_batch(&item, Some(("Claude Code", "VLA"))));
        assert!(!in_batch(&[], None));
    }

    #[test]
    fn only_group_scoped_shares_belong_to_groups() {
        assert!(in_group(&[1, 2], Some(2)));
        assert!(!in_group(&[1], Some(2)));
        assert!(in_group(&[1], None));
        assert!(
            !in_group(&[], None),
            "全員に公開したものはグループに入れない"
        );
        assert!(!in_group(&[], Some(1)));
    }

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
