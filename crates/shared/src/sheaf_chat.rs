//! Sheaf ごとの質問（#126）: Sheaf の論文と、問い・結論・比較表をもとに、続けて聞ける会話。
//! 会話は聞いた本人だけのもので、残しておいて続きから聞ける。

use serde::{Deserialize, Serialize};

use crate::passage::{AskSource, IndexState};
use crate::sheaf_body::SheafBody;
use crate::{ChatMessage, ChatRole};

/// 1 人が 1 つの Sheaf に残す会話の数（超えたら古いものから消す）
pub const MAX_TURNS: usize = 100;
/// 問い・結論・比較表を質問に添えるときの長さの上限（本文の抜粋の分を残す）
pub const MAX_BACKGROUND_CHARS: usize = 1_800;

/// 質問 1 つと、その答え。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChatTurn {
    pub id: i64,
    pub question: String,
    pub answer: String,
    pub sources: Vec<AskSource>,
    pub created_at: i64,
}

/// 論文の本文を、質問に使えるか。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DocState {
    /// 本文を取り込んでいない
    #[default]
    Missing,
    /// 取り込んで、探せるようにしている途中
    Preparing,
    Ready,
}

impl DocState {
    pub fn of(i: &IndexState) -> Self {
        match (i.passages, i.embedded) {
            (0, _) => Self::Missing,
            (n, e) if e < n => Self::Preparing,
            _ => Self::Ready,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatDoc {
    pub key: String,
    pub title: String,
    pub state: DocState,
}

/// `GET /api/sheaves/{id}/chat`
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SheafChat {
    /// 古い順
    pub turns: Vec<ChatTurn>,
    pub docs: Vec<ChatDoc>,
}

/// `POST /api/sheaves/{id}/chat` の body（答えは SSE）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SheafAsk {
    pub question: String,
}

/// これまでの会話を、LLM に渡す形にする（どこまで渡すかは `passage::recent_turns`）。
pub fn history(turns: &[ChatTurn]) -> Vec<ChatMessage> {
    let message = |role, text: &str| ChatMessage {
        role,
        content: text.to_string(),
    };
    turns
        .iter()
        .flat_map(|t| {
            [
                message(ChatRole::User, &t.question),
                message(ChatRole::Assistant, &t.answer),
            ]
        })
        .collect()
}

/// Sheaf に書いてあること（問い・結論・未解決の点・比較表）。何も無ければ空。
pub fn background(body: &SheafBody, titles: &[(String, String)]) -> String {
    let mut out = String::new();
    for (label, text) in [
        ("知りたいこと", body.question.clone()),
        ("今の結論", body.conclusion.clone()),
        ("未解決の点", body.open_points.join(" / ")),
    ] {
        if !text.is_empty() {
            out.push_str(&format!("{label}: {text}\n"));
        }
    }
    if !body.cells.is_empty() {
        out.push_str("比較表:\n");
    }
    for c in body.cells.iter().filter(|c| !c.value.is_empty()) {
        let title = titles
            .iter()
            .find(|t| t.0 == c.paper)
            .map_or(c.paper.as_str(), |t| t.1.as_str());
        let mark = if c.unverified() {
            "（未確認）"
        } else {
            ""
        };
        out.push_str(&format!("- {title}: {} = {}{mark}\n", c.column, c.value));
    }
    out.chars().take(MAX_BACKGROUND_CHARS).collect()
}

/// 答えの中の根拠の番号（`[1]`・`[2][3]`）を外す（会話の外へ持ち出すとき）。
pub fn without_numbers(answer: &str) -> String {
    let mut out = String::new();
    let mut rest = answer;
    while let Some(at) = rest.find('[') {
        let tail = &rest[at + 1..];
        let digits = tail.bytes().take_while(u8::is_ascii_digit).count();
        let after = &tail[digits..];
        // 「[1](…)」はリンクなので残す
        if digits > 0 && after.starts_with(']') && !after.starts_with("](") {
            out.push_str(rest[..at].trim_end_matches(' '));
            rest = &after[1..];
        } else {
            out.push_str(&rest[..=at]);
            rest = tail;
        }
    }
    out.push_str(rest);
    out
}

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
    fn source_numbers_are_removed_but_links_and_words_stay() {
        for (a, b) in [
            ("高い [1]。低い[2][13]。", "高い。低い。"),
            ("[論文](https://a.b) と [x]", "[論文](https://a.b) と [x]"),
            ("[1", "[1"),
        ] {
            assert_eq!(without_numbers(a), b);
        }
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
