//! Sheaf の質問（#126）で、何を根拠に添えるかを選ぶ決まり。
//! 1 本の論文だけに偏らせず、まとめに出てくる論文の原文も入れる。

/// 文章に出てくる論文の鍵（出てくる順）。arXiv の ID か、題名の「:」より前の呼び名で見分ける。
pub fn named_papers(_text: &str, _titles: &[(String, String)]) -> Vec<String> {
    todo!()
}

/// 長い文章から、質問に近いかたまりを選ぶ（並びはもとのまま。見出しは、その下のかたまりに付ける）。
/// 質問が空か、近いものが無ければ、頭から。
pub fn relevant(_text: &str, _question: &str, _budget: usize) -> String {
    todo!()
}

/// いくつかの探し方の結果（それぞれ近い順）から、交互に `k` 件を採る。
/// はじめは 1 つの文書から `per_doc` 件までにし、余ったときだけ同じ文書から足す。`id` は（文書, 場所）。
pub fn spread<T: Clone>(
    _lists: &[Vec<T>],
    _id: impl Fn(&T) -> (String, i64),
    _per_doc: usize,
    _k: usize,
) -> Vec<T> {
    todo!()
}

/// 答えに付いた、番号ではない印（`[Sheaf]`・`[まとめ]`）を外す。
pub fn without_marks(_answer: &str) -> String {
    todo!()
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
    }
}
