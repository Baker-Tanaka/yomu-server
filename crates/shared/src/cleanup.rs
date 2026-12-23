//! 見た論文の整理（#118）: 直近であまり開いていない論文を選び出し、まとめて外す。
//!
//! - 「直近」は 7・30・90 日か全期間。回数は日ごとの記録（`paper_visit_days`）から数える
//! - 消すのは、選んであって、いまの条件で一覧に出ているものだけ（条件を変えて見えなくなったものは消さない）

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::RecentPaper;
use crate::listing::matches_query;

/// 「直近」の日数（`RecentPaper::recent_opens` の並び）。
pub const RECENT_DAYS: [i64; 3] = [7, 30, 90];
/// 1 回の要求で外せる論文の数の上限
pub const MAX_DELETE_PAPERS: usize = 1000;
/// 「N 回以下」の N の上限（画面のつまみ）
pub const MAX_OPENS: i64 = 99;

/// 数える期間。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Period {
    Week,
    #[default]
    Month,
    Quarter,
    All,
}

/// 一覧に出す条件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanupFilter {
    pub period: Period,
    /// この回数以下
    pub max_opens: i64,
    pub query: String,
    /// すべて付いている論文だけ（空なら絞らない）
    pub tags: Vec<String>,
}

/// `POST /api/papers/delete` の本文。purge なら本文と図のキャッシュも消す。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeletePapersRequest {
    pub ids: Vec<String>,
    #[serde(default)]
    pub purge: bool,
}

/// `POST /api/papers/delete` の応答。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeletePapersResponse {
    /// 一覧から外した論文の数
    pub deleted: i64,
}

/// 期間のうちに開いた回数。
pub fn opens_in(paper: &RecentPaper, period: Period) -> i64 {
    let [week, month, quarter] = paper.recent_opens;
    match period {
        Period::Week => week,
        Period::Month => month,
        Period::Quarter => quarter,
        Period::All => paper.open_count,
    }
}

/// 条件に合う論文を、開いた回数の少ない順（同じなら最後に開いたのが古い順）に並べる。
/// `tags_of` は論文 ID から、付いているタグを返す。
pub fn low_read<'a>(
    papers: &'a [RecentPaper],
    filter: &CleanupFilter,
    tags_of: impl Fn(&str) -> Vec<String>,
) -> Vec<&'a RecentPaper> {
    let mut out: Vec<&RecentPaper> = papers
        .iter()
        .filter(|p| opens_in(p, filter.period) <= filter.max_opens)
        .filter(|p| {
            let tags = tags_of(&p.id);
            let lower: Vec<String> = tags.iter().map(|t| t.to_lowercase()).collect();
            filter
                .tags
                .iter()
                .all(|t| lower.contains(&t.to_lowercase()))
                && matches_query(&[&p.title, &p.id, &tags.join(" ")], &filter.query)
        })
        .collect();
    out.sort_by_key(|p| (opens_in(p, filter.period), p.last_opened_at));
    out
}

/// 「すべて選ぶ」: 見えているものがすべて選んであれば見えている分を外し、そうでなければすべて選ぶ。
pub fn toggle_all(selected: &BTreeSet<String>, visible: &[&str]) -> BTreeSet<String> {
    let mut out = selected.clone();
    if visible.iter().all(|v| selected.contains(*v)) {
        out.retain(|s| !visible.contains(&s.as_str()));
    } else {
        out.extend(visible.iter().map(|v| v.to_string()));
    }
    out
}

/// 消す対象: 選んであって、いま見えているもの（見えている順）。
pub fn targets(selected: &BTreeSet<String>, visible: &[&str]) -> Vec<String> {
    visible
        .iter()
        .filter(|v| selected.contains(**v))
        .map(|v| v.to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paper(id: &str, last: i64, open_count: i64, recent: [i64; 3]) -> RecentPaper {
        RecentPaper {
            id: id.into(),
            title: format!("Paper {id}"),
            source_url: String::new(),
            last_opened_at: last,
            open_count,
            word_count: 0,
            sentence_count: 0,
            cached: false,
            bookmarked: false,
            recent_opens: recent,
        }
    }

    fn filter(period: Period, max_opens: i64) -> CleanupFilter {
        CleanupFilter {
            period,
            max_opens,
            query: String::new(),
            tags: Vec::new(),
        }
    }

    fn ids(v: &[&RecentPaper]) -> Vec<String> {
        v.iter().map(|p| p.id.clone()).collect()
    }

    fn no_tags(_: &str) -> Vec<String> {
        Vec::new()
    }

    #[test]
    fn opens_are_counted_per_period() {
        let p = paper("a", 1, 9, [1, 3, 5]);
        assert_eq!(opens_in(&p, Period::Week), 1);
        assert_eq!(opens_in(&p, Period::Month), 3);
        assert_eq!(opens_in(&p, Period::Quarter), 5);
        assert_eq!(opens_in(&p, Period::All), 9);
    }

    #[test]
    fn papers_at_or_below_the_limit_are_listed_least_read_and_oldest_first() {
        let papers = [
            paper("often", 40, 9, [4, 4, 4]),
            paper("once-new", 30, 5, [0, 1, 1]),
            paper("once-old", 10, 1, [0, 1, 1]),
            paper("never", 20, 7, [0, 0, 2]),
        ];
        let got = low_read(&papers, &filter(Period::Month, 1), no_tags);
        assert_eq!(ids(&got), ["never", "once-old", "once-new"]);
        // 全期間なら合計の回数で見る
        let got = low_read(&papers, &filter(Period::All, 1), no_tags);
        assert_eq!(ids(&got), ["once-old"]);
    }

    #[test]
    fn query_searches_title_id_and_tags() {
        let papers = [paper("2401.1", 1, 1, [0; 3]), paper("2402.2", 2, 1, [0; 3])];
        let tags = |id: &str| {
            if id == "2402.2" {
                vec!["ロボット".to_string()]
            } else {
                vec![]
            }
        };
        let mut f = filter(Period::Month, 3);
        f.query = "paper 2401".into();
        assert_eq!(ids(&low_read(&papers, &f, tags)), ["2401.1"]);
        f.query = "ロボット".into();
        assert_eq!(ids(&low_read(&papers, &f, tags)), ["2402.2"]);
    }

    #[test]
    fn every_chosen_tag_is_required_ignoring_case() {
        let papers = [paper("a", 1, 1, [0; 3]), paper("b", 2, 1, [0; 3])];
        let tags = |id: &str| match id {
            "a" => vec!["VLA".to_string(), "RL".to_string()],
            _ => vec!["VLA".to_string()],
        };
        let mut f = filter(Period::Month, 3);
        f.tags = vec!["vla".into(), "RL".into()];
        assert_eq!(ids(&low_read(&papers, &f, tags)), ["a"]);
    }

    #[test]
    fn toggle_all_selects_visible_then_clears_only_visible() {
        let hidden: BTreeSet<String> = ["hidden".to_string()].into();
        let all = toggle_all(&hidden, &["a", "b"]);
        assert_eq!(all.len(), 3);
        // もう一度押すと、見えている分だけ外す
        assert_eq!(toggle_all(&all, &["a", "b"]), hidden);
        // 何も見えていなければ変えない
        assert_eq!(toggle_all(&hidden, &[]), hidden);
    }

    #[test]
    fn only_visible_selections_are_deleted() {
        let selected: BTreeSet<String> = ["a", "hidden"].map(String::from).into();
        assert_eq!(targets(&selected, &["b", "a"]), ["a"]);
    }
}
