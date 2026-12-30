//! Sheaf の質問（#126）で、何を根拠に添えるかを選ぶ決まり。
//! 1 本の論文だけに偏らせず、まとめに出てくる論文の原文も入れる。

use std::collections::{HashMap, HashSet};

/// これより短い呼び名は、ふつうの語と見分けられないので使わない
const MIN_NAME: usize = 4;

/// 題名の「:」より前の呼び名（「Technical Report」は省く）。
fn short_name(title: &str) -> Option<&str> {
    let head = title.split([':', '：']).next().unwrap_or(title).trim();
    let head = head.strip_suffix("Technical Report").unwrap_or(head).trim();
    (head.chars().count() >= MIN_NAME).then_some(head)
}

/// `name` が、ほかの語の一部としてではなく出てくる場所。
fn position(text: &str, name: &str) -> Option<usize> {
    let part = |c: char| c.is_ascii_alphanumeric();
    text.match_indices(name)
        .map(|(at, _)| at)
        .find(|at| !text[..*at].ends_with(part) && !text[at + name.len()..].starts_with(part))
}

/// 文章に、その題名の論文の呼び名が出てくるか。
pub fn names(text: &str, title: &str) -> bool {
    short_name(title).is_some_and(|n| position(text, n).is_some())
}

/// 文章に出てくる論文の鍵（出てくる順）。arXiv の ID か、題名の「:」より前の呼び名で見分ける。
pub fn named_papers(text: &str, titles: &[(String, String)]) -> Vec<String> {
    let mut found: Vec<(usize, &String)> = titles
        .iter()
        .filter_map(|(key, title)| {
            let by_name = short_name(title).and_then(|n| position(text, n));
            let at = [position(text, key), by_name].into_iter().flatten().min()?;
            Some((at, key))
        })
        .collect();
    found.sort();
    found.into_iter().map(|(_, key)| key.clone()).collect()
}

/// 似ているかを見るための、2 文字ずつの組（ひらがなだけの組は、どの文にも出るので使わない）。
fn pairs(text: &str) -> HashSet<[char; 2]> {
    let hiragana = |c: char| ('\u{3041}'..='\u{309f}').contains(&c);
    let chars: Vec<char> = text.to_lowercase().chars().collect();
    chars
        .windows(2)
        .filter(|w| w.iter().all(|c| c.is_alphanumeric()) && !w.iter().all(|c| hiragana(*c)))
        .map(|w| [w[0], w[1]])
        .collect()
}

/// 空行で分けたかたまり。見出し（`#` と、太字だけの行）は、次のかたまりの頭に付ける。
fn blocks(text: &str) -> Vec<String> {
    let label = |s: &str| {
        !s.contains('\n') && (s.starts_with('#') || (s.starts_with("**") && s.ends_with("**")))
    };
    let mut out = Vec::new();
    let mut heads = String::new();
    for b in text.split("\n\n").map(str::trim).filter(|b| !b.is_empty()) {
        if !heads.is_empty() {
            heads.push('\n');
        }
        heads.push_str(b);
        if !label(b) {
            out.push(std::mem::take(&mut heads));
        }
    }
    out.extend((!heads.is_empty()).then_some(heads));
    out
}

/// 長い文章から、質問に近いかたまりを選ぶ（並びはもとのまま。見出しは、その下のかたまりに付ける）。
/// 質問が空か、近いものが無ければ、頭から。
pub fn relevant(text: &str, question: &str, budget: usize) -> String {
    let cut = |s: &str, n: usize| -> String { s.chars().take(n).collect() };
    if text.chars().count() <= budget {
        return text.to_string();
    }
    let asked = pairs(question);
    let blocks = blocks(text);
    let mut ranked: Vec<(usize, usize)> = blocks
        .iter()
        .enumerate()
        .map(|(i, b)| (pairs(b).intersection(&asked).count(), i))
        .filter(|(score, _)| *score > 0)
        .collect();
    if ranked.is_empty() {
        return cut(text, budget);
    }
    ranked.sort_by_key(|(score, i)| (std::cmp::Reverse(*score), *i));
    let mut left = budget;
    let mut chosen: Vec<(usize, String)> = Vec::new();
    for (_, i) in ranked {
        if left == 0 {
            break;
        }
        let part = cut(&blocks[i], left);
        // かたまりのあいだの改行の分も数える
        left = left.saturating_sub(part.chars().count() + 1);
        chosen.push((i, part));
    }
    chosen.sort();
    let parts: Vec<String> = chosen.into_iter().map(|(_, b)| b).collect();
    parts.join("\n")
}

/// いくつかの探し方の結果（それぞれ近い順）から、交互に `k` 件を採る。
/// はじめは 1 つの文書から `per_doc` 件までにし、余ったときだけ同じ文書から足す。`id` は（文書, 場所）。
pub fn spread<T: Clone>(
    lists: &[Vec<T>],
    id: impl Fn(&T) -> (String, i64),
    per_doc: usize,
    k: usize,
) -> Vec<T> {
    let mut seen: HashSet<(String, i64)> = HashSet::new();
    let mut used: HashMap<String, usize> = HashMap::new();
    let mut out = Vec::new();
    for cap in [per_doc, k] {
        let mut rest: Vec<_> = lists.iter().map(|l| l.iter()).collect();
        loop {
            let before = out.len();
            for list in &mut rest {
                if out.len() >= k {
                    return out;
                }
                let next = list.find(|x| {
                    let at = id(x);
                    !seen.contains(&at) && used.get(&at.0).copied().unwrap_or(0) < cap
                });
                if let Some(x) = next {
                    let at = id(x);
                    *used.entry(at.0.clone()).or_insert(0) += 1;
                    seen.insert(at);
                    out.push(x.clone());
                }
            }
            if out.len() == before {
                break;
            }
        }
    }
    out
}

/// 答えに付いた、番号ではない印（`[Sheaf]`・`[まとめ]`・`[まとめによると]`）を外す。
pub fn without_marks(answer: &str) -> String {
    ["[Sheaf]", "[まとめ]", "[まとめによると]"]
        .iter()
        .fold(answer.to_string(), |text, mark| {
            text.replace(&format!(" {mark}"), "").replace(mark, "")
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn titles() -> Vec<(String, String)> {
        [
            ("2602.13476", "AsyncVLA: An Asynchronous VLA for Navigation"),
            ("2609.30770", "NavGen: Visual Generative Models"),
            (
                "2606.18112",
                "Qwen-RobotNav Technical Report: A Scalable Model",
            ),
            ("2610.28432", "Physical AI for Intralogistics: Benchmarking"),
            ("2401.00001", "CAST: Counterfactual Labels"),
        ]
        .map(|(k, t)| (k.to_string(), t.to_string()))
        .to_vec()
    }

    #[test]
    fn papers_are_found_by_id_or_short_name_in_the_order_they_appear() {
        let t = "Cosmos と COMPASS の研究 (2610.28432)、NavGen、NavGen (2609.30770) が近い。";
        assert_eq!(named_papers(t, &titles()), ["2610.28432", "2609.30770"]);
        assert_eq!(
            named_papers("AsyncVLAに学習させる", &titles()),
            ["2602.13476"]
        );
        // ほかの語の一部や、小文字のふつうの語は、論文の名前ではない
        assert!(named_papers("AsyncVLA2 と cast と BROADCAST", &titles()).is_empty());
        // 題名の頭が長いときは「Technical Report」などを省いた呼び名でも見つかる
        assert_eq!(
            named_papers("Qwen-RobotNav の例", &titles()),
            ["2606.18112"]
        );
    }

    #[test]
    fn the_part_of_the_summary_about_the_question_is_chosen() {
        let filler = "屋内の地図と経路の計画について。".repeat(20);
        let text = format!(
            "## 今の答え\n\n{filler}\n\n## 作り方\n\n**動画生成で作る手順**\n\n1. 文章から動画を生成する。\n2. 軌跡に直す。\n\n## ほか\n\n{filler}"
        );
        let got = relevant(&text, "動画生成エンジンでやる仕組みはあるの？", 120);
        assert!(
            got.contains("動画生成で作る手順") && got.contains("軌跡に直す"),
            "{got}"
        );
        assert!(got.chars().count() <= 120, "{got}");
        // 近いものが無ければ頭から
        assert!(relevant(&text, "", 50).starts_with("## 今の答え"));
        assert!(relevant(&text, "xyz", 50).starts_with("## 今の答え"));
        // 収まるなら、そのまま
        assert_eq!(relevant("短い。", "何か", 100), "短い。");
    }

    #[test]
    fn one_paper_does_not_take_the_places_of_the_others() {
        let v = |s: &str| -> Vec<(String, i64)> {
            s.split(' ')
                .filter(|x| !x.is_empty())
                .map(|x| (x[..1].to_string(), x[1..].parse().unwrap()))
                .collect()
        };
        let pick = |lists: &[Vec<(String, i64)>], k| -> String {
            spread(lists, Clone::clone, 2, k)
                .iter()
                .map(|(d, n)| format!("{d}{n}"))
                .collect::<Vec<_>>()
                .join(" ")
        };
        // 今の質問で近いもの・前の質問もつないで近いものを、交互に。同じ場所は 1 回だけ
        let lists = [v("n1 i1 n2 n3 m1"), v("a1 a2 n1 a3 b1")];
        assert_eq!(pick(&lists, 6), "n1 a1 i1 a2 n2 b1");
        // 論文が 1 本しか無ければ、その論文から深く採る
        assert_eq!(pick(&[v("a1 a2 a3 a4")], 3), "a1 a2 a3");
        assert_eq!(pick(&[v(""), v("a1")], 3), "a1");
    }

    #[test]
    fn made_up_marks_are_removed_but_ids_and_numbers_stay() {
        assert_eq!(
            without_marks("NavGen [2609.30770] が近いです [Sheaf]。手順 [1][まとめ]："),
            "NavGen [2609.30770] が近いです。手順 [1]："
        );
        assert_eq!(without_marks("上がった [まとめによると]。"), "上がった。");
    }
}
