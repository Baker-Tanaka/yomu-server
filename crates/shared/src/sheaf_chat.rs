//! Sheaf ごとの質問（#126）: Sheaf の論文と、問い・結論・比較表をもとに、続けて聞ける会話。
//! 会話は聞いた本人だけのもので、残しておいて続きから聞ける。

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sheaf_body::SheafCell;

    fn body() -> SheafBody {
        SheafBody {
            question: "室温で 10 mS/cm を超えるか".into(),
            conclusion: "硫化物系が有力".into(),
            open_points: vec!["量産の条件".into()],
            cells: vec![
                SheafCell {
                    paper: "a".into(),
                    column: "伝導度".into(),
                    value: "9.4".into(),
                    confirmed: true,
                    ..Default::default()
                },
                SheafCell {
                    paper: "b".into(),
                    column: "伝導度".into(),
                    value: "31".into(),
                    by_ai: true,
                    ..Default::default()
                },
            ],
            ..Default::default()
        }
    }

    #[test]
    fn the_background_tells_what_is_known_and_what_is_not_checked() {
        let titles = [
            ("a".to_string(), "A の論文".to_string()),
            ("b".into(), "B".into()),
        ];
        let t = background(&body(), &titles);
        for s in [
            "10 mS/cm",
            "硫化物系が有力",
            "量産の条件",
            "A の論文: 伝導度 = 9.4\n",
        ] {
            assert!(t.contains(s), "{s}\n{t}");
        }
        // AI が書いて、まだ確かめていない値は、そう分かるように渡す
        assert!(t.contains("B: 伝導度 = 31（未確認）"), "{t}");
        assert_eq!(background(&SheafBody::default(), &titles), "");
    }

    #[test]
    fn a_long_background_is_cut_so_the_excerpts_still_fit() {
        let mut b = body();
        b.conclusion = "あ".repeat(10_000);
        assert!(background(&b, &[]).chars().count() <= MAX_BACKGROUND_CHARS);
    }

    #[test]
    fn a_document_is_ready_only_when_every_passage_can_be_searched() {
        let s = |passages, embedded| DocState::of(&IndexState { passages, embedded });
        assert_eq!(s(0, 0), DocState::Missing);
        assert_eq!(s(10, 3), DocState::Preparing);
        assert_eq!(s(10, 10), DocState::Ready);
    }

    #[test]
    fn past_turns_become_the_history_of_the_next_question() {
        let turn = |q: &str, a: &str| ChatTurn {
            question: q.into(),
            answer: a.into(),
            ..Default::default()
        };
        let h = history(&[turn("Q1", "A1"), turn("Q2", "A2")]);
        let text: Vec<&str> = h.iter().map(|m| m.content.as_str()).collect();
        assert_eq!(text, ["Q1", "A1", "Q2", "A2"]);
    }
}
