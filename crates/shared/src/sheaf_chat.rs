//! Sheaf ごとの質問（#126）: Sheaf の論文と、問い・結論・比較表をもとに、続けて聞ける会話。
//! 会話は聞いた本人だけのもので、残しておいて続きから聞ける。

use serde::{Deserialize, Serialize};

use crate::passage::{AskSource, IndexState};
use crate::sheaf_body::SheafBody;
use crate::sheaf_sources::{names, relevant};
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

impl ChatDoc {
    /// 開かなくても、裏で本文を取り込めるか（PDF は、開いたときに取り込む）。
    pub fn fetchable(&self, failed: &[String]) -> bool {
        self.state == DocState::Missing
            && !self.key.starts_with("pdf:")
            && !failed.contains(&self.key)
    }
}

/// AI に読ませる支度ができたか。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Readiness {
    /// 本文を取り込んでいる途中
    Waiting {
        done: usize,
        all: usize,
    },
    Ready,
    /// 読める論文が無い
    Nothing,
}

impl Readiness {
    /// `failed` は、取り込めなかった論文。
    pub fn of(docs: &[ChatDoc], failed: &[String]) -> Self {
        let done = docs.iter().filter(|d| d.state == DocState::Ready).count();
        let left = docs
            .iter()
            .filter(|d| d.state == DocState::Preparing || d.fetchable(failed))
            .count();
        match (left, done) {
            (0, 0) => Self::Nothing,
            (0, _) => Self::Ready,
            _ => Self::Waiting {
                done,
                all: done + left,
            },
        }
    }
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

/// これまでの会話を、LLM に渡す形にする（答えの番号は、今の抜粋の番号と取り違えるので外す。どこまで渡すかは `passage::recent_turns`）。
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
                message(ChatRole::Assistant, &without_numbers(&t.answer)),
            ]
        })
        .collect()
}

/// 比較表があるときに、結論に使う長さの上限（長い結論で、表が入らなくならないように）
const MAX_CONCLUSION_CHARS: usize = 1_200;

/// Sheaf に書いてあること（問い・結論・未解決の点・比較表）。何も無ければ空。
/// 長い結論は、`question` に近いところを選ぶ（空なら頭から）。
pub fn background(body: &SheafBody, titles: &[(String, String)], question: &str) -> String {
    let room = if body.cells.is_empty() {
        MAX_BACKGROUND_CHARS
    } else {
        MAX_CONCLUSION_CHARS
    };
    let conclusion = relevant(&body.conclusion, question, room);
    let mut out = String::new();
    for (label, text) in [
        ("知りたいこと", body.question.clone()),
        ("今の結論", conclusion),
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

/// 文に、その題名の論文が出てくるか（副題の前までの題名か、短い呼び名）。`flat` は小文字にした文。
fn mentions(line: &str, flat: &str, title: &str) -> bool {
    const MIN: usize = 12;
    let head = title.split([':', '：']).next().unwrap_or(title);
    let head = crate::normalize_whitespace(head).to_lowercase();
    (head.chars().count() >= MIN && flat.contains(&head)) || names(line, title)
}

/// 答えの番号が、別の論文の抜粋を指していたら直す。
/// 文に出てくる題名の論文から、数の合う抜粋へ付け替える。無ければ番号を外し、まとめから書いたことを示す。
/// `sources` は番号順の（題名, 抜粋）、`titles` は Sheaf の論文の題名。
pub fn settle_citations(answer: &str, sources: &[(String, String)], titles: &[String]) -> String {
    const NOTE: &str = "（まとめより。原文では確かめていません）";
    let mut lines = Vec::new();
    for line in answer.split('\n') {
        let flat = crate::normalize_whitespace(line).to_lowercase();
        let named = titles.iter().any(|t| mentions(line, &flat, t));
        let fits = |n: usize| {
            sources
                .get(n - 1)
                .is_some_and(|s| mentions(line, &flat, &s.0))
        };
        let mut out = String::new();
        for sentence in line.split_inclusive('。') {
            let mut said = String::new();
            let mut rest = sentence;
            while let Some((before, after)) = rest.split_once('[') {
                said.push_str(before);
                let cite = after
                    .split_once(']')
                    .and_then(|(n, tail)| Some((n.parse::<usize>().ok()?, tail)))
                    .filter(|(n, _)| (1..=sources.len()).contains(n));
                let Some((n, tail)) = cite else {
                    said.push('[');
                    rest = after;
                    continue;
                };
                rest = tail;
                if !named || fits(n) {
                    said.push_str(&format!("[{n}]"));
                    continue;
                }
                let better = (1..=sources.len()).find(|m| {
                    fits(*m)
                        && crate::passage::unsupported_numbers(&said, &[&sources[*m - 1].1])
                            .is_empty()
                });
                match better {
                    Some(m) => said.push_str(&format!("[{m}]")),
                    None => {
                        said.truncate(said.trim_end().len());
                        if !said.ends_with(NOTE) {
                            said.push_str(NOTE);
                        }
                    }
                }
            }
            said.push_str(rest);
            out.push_str(&said);
        }
        lines.push(out);
    }
    lines.join("\n")
}

/// 数だけを囲んだ `$…$` を外す（小さい LLM は、ふつうの数にも数式の印を付けることがある）。
pub fn plain_numbers(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('$') {
        let tail = &rest[at + 1..];
        let number = tail
            .find('$')
            .map(|end| &tail[..end])
            .filter(|n| n.starts_with(|c: char| c.is_ascii_digit()))
            .filter(|n| {
                n.chars()
                    .all(|c| c.is_ascii_digit() || matches!(c, '.' | ','))
            });
        out.push_str(&rest[..at]);
        match number {
            Some(n) if !out.ends_with('$') => {
                out.push_str(n);
                rest = &tail[n.len() + 1..];
            }
            _ => {
                out.push('$');
                rest = tail;
            }
        }
    }
    out.push_str(rest);
    out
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
            // 「[1], [3]」のように並べた番号の、あいだの区切りも外す
            let next = rest.trim_start_matches([',', '、', ' ']);
            if next.starts_with('[') && next[1..].starts_with(|c: char| c.is_ascii_digit()) {
                rest = next;
            }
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
        let t = background(&body(), &titles, "");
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
        assert_eq!(background(&SheafBody::default(), &titles, ""), "");
    }

    #[test]
    fn source_numbers_are_removed_but_links_and_words_stay() {
        for (a, b) in [
            ("高い [1]。低い[2][13]。", "高い。低い。"),
            ("[論文](https://a.b) と [x]", "[論文](https://a.b) と [x]"),
            ("[1", "[1"),
            ("P100 でした [1], [3]。", "P100 でした。"),
            ("でした[2]、[4]。次に、低い", "でした。次に、低い"),
        ] {
            assert_eq!(without_numbers(a), b);
        }
    }

    #[test]
    fn plain_numbers_lose_the_math_signs_but_formulas_keep_them() {
        for (a, b) in [
            ("$100,000$ ステップ、$3.5$ 日", "100,000 ステップ、3.5 日"),
            ("$x^2$ と $5", "$x^2$ と $5"),
            ("$$12$$", "$$12$$"),
        ] {
            assert_eq!(plain_numbers(a), b);
        }
    }

    #[test]
    fn a_long_background_is_cut_so_the_excerpts_still_fit() {
        let mut b = body();
        b.conclusion = "あ".repeat(10_000);
        let t = background(&b, &[], "");
        assert!(t.chars().count() <= MAX_BACKGROUND_CHARS);
        // 長い結論があっても、表は残る
        assert!(t.contains("伝導度 = 9.4"), "{t}");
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
        // 前の答えの番号は、今の抜粋の番号とは別のもの。写されないように外す
        assert_eq!(history(&[turn("Q", "高い [1]。")])[1].content, "高い。");
    }

    #[test]
    fn a_run_waits_until_every_readable_paper_is_ready() {
        let doc = |key: &str, state: DocState| ChatDoc {
            key: key.into(),
            state,
            ..Default::default()
        };
        use DocState::{Missing, Preparing, Ready};
        let failed = ["2401.00009".to_string()];
        let of = |docs: &[ChatDoc]| Readiness::of(docs, &failed);
        // まだ読めていないものが 1 本でもあれば待つ
        let docs = [doc("2401.00001", Ready), doc("2401.00002", Missing)];
        assert_eq!(of(&docs), Readiness::Waiting { done: 1, all: 2 });
        let docs = [doc("2401.00001", Ready), doc("2401.00002", Preparing)];
        assert_eq!(of(&docs), Readiness::Waiting { done: 1, all: 2 });
        // PDF だけの論文と、読めなかった論文は待たない（いつまでも始まらなくなる）
        let docs = [
            doc("2401.00001", Ready),
            doc("pdf:abc", Missing),
            doc("2401.00009", Missing),
        ];
        assert_eq!(of(&docs), Readiness::Ready);
        assert_eq!(of(&docs[1..]), Readiness::Nothing);
        assert_eq!(of(&[]), Readiness::Nothing);
    }

    #[test]
    fn a_citation_points_to_the_paper_the_sentence_is_about() {
        let src = |title: &str, text: &str| (title.to_string(), text.to_string());
        let sources = [
            src(
                "Attention Is All You Need",
                "trained for 3.5 days on eight GPUs",
            ),
            src(
                "Google's Neural Machine Translation System",
                "it takes 6 days to train on 96 GPUs",
            ),
        ];
        let titles = [
            "Attention Is All You Need".to_string(),
            "Google's Neural Machine Translation System".into(),
        ];
        // 別の論文の文に付いた番号は、その論文の、数の合う抜粋に付け替える
        let a = "Google's Neural Machine Translation System は 6 日かかった [1]。";
        assert!(settle_citations(a, &sources, &titles).contains("かかった [2]"));
        // どの抜粋にも無ければ、番号を外して、まとめから書いたことを示す
        let a = "Google's Neural Machine Translation System は約 11 週間 [1]。\nAttention は 3.5 日 [1]。";
        let got = settle_citations(a, &sources, &titles);
        assert!(
            got.contains("約 11 週間（まとめより。原文では確かめていません）"),
            "{got}"
        );
        assert!(got.contains("3.5 日 [1]"), "{got}");
        // 短い呼び名の論文でも、別の論文の番号は付け替える
        let vla = [src("ImagiNav: Navigation", "a"), src("AsyncVLA: Edge", "b")];
        let names = ["ImagiNav: Navigation".to_string(), "AsyncVLA: Edge".into()];
        let a = "**AsyncVLA** は動画も使う予定 [1]。";
        let got = settle_citations(a, &vla, &names);
        assert_eq!(got, "**AsyncVLA** は動画も使う予定 [2]。");
        // 題名が出てこない文は、そのまま
        assert_eq!(
            settle_citations("8 個の GPU [1]", &sources, &titles),
            "8 個の GPU [1]"
        );
    }
}
