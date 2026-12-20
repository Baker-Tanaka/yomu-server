//! 選んだらすぐ解説するか（#UI/UX 改善: 解説を 1 歩近くする）。
//!
//! - 英文・数式は、初期で自動（選んだら和訳が流れ始める）
//! - 単語は辞書がすぐ出るので、初期では AI の解説を自動では始めない（LLM を毎回使うと順番待ちが増える）
//! - LLM がつながっていない・モデルが無いと分かっているときは、自動では始めない（押せば理由が出る）

use crate::Mode;

/// 自動で解説するかの設定（利用者ごと。この端末に保存する）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AutoExplain {
    /// 英文・数式を選んだら、すぐに解説する
    pub sentences: bool,
    /// 単語を選んだら、AI の解説も始める
    pub words: bool,
}

impl Default for AutoExplain {
    fn default() -> Self {
        Self {
            sentences: true,
            words: false,
        }
    }
}

impl AutoExplain {
    /// 補助輪モード: 単語も英文も、選んだらすぐ解説する
    pub const GUIDED: Self = Self {
        sentences: true,
        words: true,
    };

    /// 端末に保存する文字列（"sw" の 2 文字。s = 英文, w = 単語。オフは "-"）。
    pub fn encode(self) -> String {
        let mut out = String::new();
        if self.sentences {
            out.push('s');
        }
        if self.words {
            out.push('w');
        }
        if out.is_empty() {
            out.push('-');
        }
        out
    }

    /// 保存した文字列から戻す。読めなければ None（初期値を使う）。
    pub fn decode(s: &str) -> Option<Self> {
        match s {
            "-" => Some(Self {
                sentences: false,
                words: false,
            }),
            "s" | "w" | "sw" => Some(Self {
                sentences: s.contains('s'),
                words: s.contains('w'),
            }),
            _ => None,
        }
    }
}

/// LLM の状態のうち、自動で始めてよいかに関わるもの。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LlmReadiness {
    /// まだ確かめていない（自動で始める。だめならエラーが出る）
    Unknown,
    Ready,
    /// つながらない・モデルが無い
    Unavailable,
}

/// この選択で、押さなくても解説を始めるか。
/// `has_style` は、この種類（単語・英文・数式）に使える解説の機能がオンか。
pub fn should_auto_explain(
    pref: AutoExplain,
    mode: Mode,
    has_style: bool,
    llm: LlmReadiness,
) -> bool {
    if !has_style || llm == LlmReadiness::Unavailable {
        return false;
    }
    match mode {
        Mode::Word => pref.words,
        Mode::Sentence | Mode::Formula => pref.sentences,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_explains_sentences_but_not_words() {
        let d = AutoExplain::default();
        assert!(d.sentences);
        assert!(!d.words);
    }

    #[test]
    fn sentence_and_formula_start_by_default_when_llm_is_ready() {
        let d = AutoExplain::default();
        assert!(should_auto_explain(
            d,
            Mode::Sentence,
            true,
            LlmReadiness::Ready
        ));
        assert!(should_auto_explain(
            d,
            Mode::Formula,
            true,
            LlmReadiness::Ready
        ));
    }

    #[test]
    fn word_does_not_start_by_default() {
        let d = AutoExplain::default();
        assert!(!should_auto_explain(
            d,
            Mode::Word,
            true,
            LlmReadiness::Ready
        ));
    }

    #[test]
    fn guided_mode_starts_words_too() {
        assert!(should_auto_explain(
            AutoExplain::GUIDED,
            Mode::Word,
            true,
            LlmReadiness::Ready
        ));
    }

    #[test]
    fn unknown_llm_state_still_starts() {
        assert!(should_auto_explain(
            AutoExplain::default(),
            Mode::Sentence,
            true,
            LlmReadiness::Unknown
        ));
    }

    #[test]
    fn unavailable_llm_never_starts() {
        assert!(!should_auto_explain(
            AutoExplain::GUIDED,
            Mode::Sentence,
            true,
            LlmReadiness::Unavailable
        ));
    }

    #[test]
    fn feature_turned_off_never_starts() {
        assert!(!should_auto_explain(
            AutoExplain::GUIDED,
            Mode::Sentence,
            false,
            LlmReadiness::Ready
        ));
    }

    #[test]
    fn turned_off_by_user_never_starts() {
        let off = AutoExplain {
            sentences: false,
            words: false,
        };
        assert!(!should_auto_explain(
            off,
            Mode::Sentence,
            true,
            LlmReadiness::Ready
        ));
        assert!(!should_auto_explain(
            off,
            Mode::Formula,
            true,
            LlmReadiness::Ready
        ));
    }

    #[test]
    fn encode_decode_round_trips() {
        for sentences in [false, true] {
            for words in [false, true] {
                let a = AutoExplain { sentences, words };
                assert_eq!(AutoExplain::decode(&a.encode()), Some(a));
            }
        }
    }

    #[test]
    fn decode_rejects_unknown_text() {
        assert_eq!(AutoExplain::decode("xyz"), None);
        assert_eq!(AutoExplain::decode(""), None);
    }
}
