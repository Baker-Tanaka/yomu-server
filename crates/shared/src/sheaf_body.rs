//! Sheaf の中身: 知りたいこと・今の結論・未解決の点・比較表と、AI の下書き。
//!
//! - AI の書き込みは全部 [`SheafDraft`]（下書き）に入る。利用者が選んで [`apply`] するまで、本物は変わらない
//! - 利用者が下書きのあとに直した所・確認済みのマスは [`conflicts`] に出し、はじめは反映しない側にする
//! - 反映したあとも [`revert`] で 1 回分を戻せる。そのあと手を入れた所は残す
//! - 引用は [`check_quote`] で原文と機械的に照らす（値の解釈が正しいことまでは保証しない）

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::agent::SkippedPaper;
use crate::ai_import::ImportPaper;

pub const MAX_QUESTION: usize = 1_000;
pub const MAX_CONCLUSION: usize = 8_000;
pub const MAX_OPEN_POINTS: usize = 20;
pub const MAX_OPEN_POINT_CHARS: usize = 300;
pub const MAX_COLUMNS: usize = 12;
pub const MAX_COLUMN_CHARS: usize = 30;
pub const MAX_HINT_CHARS: usize = 100;
pub const MAX_VALUE_CHARS: usize = 500;
pub const MAX_QUOTE_CHARS: usize = 600;
pub const MAX_REQUEST_CHARS: usize = 2_000;
/// 下書きに残す前の案の数
pub const MAX_REVISIONS: usize = 10;
/// 照らす引用の、いちばん短い長さ（文字と数だけで数える。短いとどこにでも当たるため）
const MIN_QUOTE_LETTERS: usize = 10;

/// 比較表の列。名前で見分ける。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SheafColumn {
    pub name: String,
    /// 何を書くか（AI への説明にもなる）
    pub hint: String,
}

/// 引用を原文と照らした結果。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuoteCheck {
    /// 引用が無い
    #[default]
    NoQuote,
    /// 原文が手元に無い（まだ開いていない論文など）
    NoText,
    /// 原文に見つからない
    Missing,
    /// 原文にはあるが、値の数が引用に無い
    NumbersDiffer,
    /// 原文と一致
    Matched,
}

/// 比較表のマス。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SheafCell {
    /// 論文の鍵（Sheaf の論文と同じ）
    pub paper: String,
    pub column: String,
    pub value: String,
    /// 根拠の引用（原文のまま）
    pub quote: String,
    pub check: QuoteCheck,
    /// AI が書いた（利用者が直すと外れる）
    pub by_ai: bool,
    /// 利用者が確かめた
    pub confirmed: bool,
}

impl SheafCell {
    /// 画面・報告に出す、確かさの印。
    pub fn mark(&self) -> &'static str {
        if self.confirmed {
            return "確認済み";
        }
        if !self.by_ai {
            return "自分で記入";
        }
        match self.check {
            QuoteCheck::Matched => "原文と一致",
            QuoteCheck::NumbersDiffer => "数値が引用に無い",
            QuoteCheck::Missing => "引用が原文に無い",
            QuoteCheck::NoText => "原文が手元に無い",
            QuoteCheck::NoQuote => "根拠なし",
        }
    }

    /// 人の確かめが要るか。
    pub fn unverified(&self) -> bool {
        self.by_ai && !self.confirmed && self.check != QuoteCheck::Matched
    }

    fn is(&self, paper: &str, column: &str) -> bool {
        self.paper == paper && self.column == column
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SheafBody {
    /// 知りたいこと
    pub question: String,
    /// 今の結論（Markdown）
    pub conclusion: String,
    /// 未解決の点
    pub open_points: Vec<String>,
    pub columns: Vec<SheafColumn>,
    pub cells: Vec<SheafCell>,
}

impl SheafBody {
    pub fn cell(&self, paper: &str, column: &str) -> Option<&SheafCell> {
        self.cells.iter().find(|c| c.is(paper, column))
    }
}

/// 列のひな形（名前、[列の名前、説明]）。
pub const COLUMN_SETS: &[(&str, &[(&str, &str)])] = &[
    (
        "材料",
        &[
            ("材料・組成", "組成式と、添加物・比率"),
            ("作り方", "合成・成膜・熱処理の条件"),
            ("測定条件", "温度・雰囲気・試料の形・測定方法"),
            ("特性の値", "いちばん大事な値と単位"),
            ("限界", "著者が述べている制約・残った課題"),
        ],
    ),
    (
        "装置・プロセス",
        &[
            ("対象・用途", "何を作る・測る装置か"),
            ("方式", "原理と主な構成"),
            ("条件", "速度・温度・圧力などの運転条件"),
            ("性能", "処理能力・精度・歩留まりと単位"),
            ("量産への課題", "費用・寿命・安全・規模"),
        ],
    ),
    (
        "AI モデル",
        &[
            ("手法", "提案の要点を 1 文で"),
            ("データ", "学習・評価に使ったデータと量"),
            ("指標と値", "主な指標・値・比べた相手"),
            ("計算資源", "モデルの大きさ・推論の速さ"),
            ("公開", "コード・重み・ライセンス"),
        ],
    ),
    (
        "特許・先行技術",
        &[
            ("出願人・年", "出願人と、優先日か公開日"),
            ("解決する課題", "明細書の課題"),
            ("構成の要点", "請求項 1 の構成"),
            ("実施例の値", "数値の範囲と単位"),
            ("自社との違い", "重なる所・違う所"),
        ],
    ),
];

// ───────────── 下書き ─────────────

/// 系統図の下書き（論文は ID で指す）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SheafLineage {
    pub title: String,
    pub lanes: Vec<crate::lineage_gen::GeneratedLane>,
    pub papers: Vec<LineageNode>,
    pub links: Vec<crate::lineage_gen::GeneratedLink>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LineageNode {
    pub id: String,
    pub short: String,
    pub lane: String,
    pub summary: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DraftPaper {
    pub paper: ImportPaper,
    pub reason: String,
}

/// AI の下書き。None・空は「変えない」。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SheafDraft {
    pub ai: String,
    /// 何をしたかの短い説明
    pub summary: String,
    pub question: Option<String>,
    pub conclusion: Option<String>,
    pub open_points: Option<Vec<String>>,
    /// 足す列
    pub columns: Vec<SheafColumn>,
    pub cells: Vec<SheafCell>,
    pub papers: Vec<DraftPaper>,
    pub skipped: Vec<SkippedPaper>,
    pub lineage: Option<SheafLineage>,
}

/// 前の案。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DraftRevision {
    pub revision: u32,
    pub draft: SheafDraft,
    /// この案に付けた、直しの指示
    pub request: String,
    pub at: i64,
}

/// 一時保存している下書きと、直しのやり取り。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DraftState {
    pub draft: SheafDraft,
    /// 下書きを始めたときの中身（あとで利用者が直した所を見分ける）
    pub base: SheafBody,
    /// 何番目の案か（1 から）
    pub revision: u32,
    /// まだ AI が取りかかっていない、直しの指示
    pub request: String,
    /// AI が仕上げたと言ったか（false なら作業中）
    pub ready: bool,
    pub updated_at: i64,
    pub history: Vec<DraftRevision>,
}

impl DraftState {
    /// AI が書く前に呼ぶ。直しの指示があれば、前の案を残して次の案にする。
    pub fn begin_edit(&mut self, now: i64) {
        let _ = now;
        todo!()
    }

    /// 前の案に戻す（今の案も残す）。無ければ false。
    pub fn restore(&mut self, revision: u32, now: i64) -> bool {
        let _ = (revision, now);
        todo!()
    }
}

/// 下書きの中の 1 つの変更。`id` は反映するかを選ぶ印。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftChange {
    pub id: String,
    pub label: String,
    pub before: String,
    pub after: String,
}

pub fn paper_change_id(key: &str) -> String {
    format!("paper:{key}")
}

pub fn cell_change_id(paper: &str, column: &str) -> String {
    format!("cell:{paper}|{column}")
}

/// 今の中身と違う所を並べる（論文・マス・系統図も）。
pub fn changes(now: &SheafBody, draft: &SheafDraft) -> Vec<DraftChange> {
    let _ = (now, draft);
    todo!()
}

/// 利用者の手が入っている所を書き換える変更（はじめは反映しない側にする）。
pub fn conflicts(now: &SheafBody, base: &SheafBody, draft: &SheafDraft) -> Vec<String> {
    let _ = (now, base, draft);
    todo!()
}

/// 下書きを反映した中身。`skip` は反映しない変更の印。`papers` は、反映したあとの Sheaf の論文の鍵。
pub fn apply(
    now: &SheafBody,
    draft: &SheafDraft,
    skip: &HashSet<String>,
    papers: &HashSet<String>,
) -> SheafBody {
    let _ = (now, draft, skip, papers);
    todo!()
}

/// 1 回分の反映を戻す。そのあと手を入れた所は残し、残した数を返す。
pub fn revert(before: &SheafBody, after: &SheafBody, now: &SheafBody) -> (SheafBody, usize) {
    let _ = (before, after, now);
    todo!()
}

/// 引用が原文にあるか。空白・記号・大文字小文字・ハイフンの違いは見ない。`texts` は順に並んだ段落（無ければ空）。
pub fn check_quote(value: &str, quote: &str, texts: &[&str]) -> QuoteCheck {
    let _ = (value, quote, texts);
    todo!()
}

/// 長さと数の上限・重なりを確かめて整える。だめなら理由。
pub fn clean_body(b: &SheafBody) -> Result<SheafBody, String> {
    let _ = b;
    todo!()
}

/// ほかの人・AI に見せる中身。社外秘の論文が 1 つでもあれば、そのマスと、結論・未解決の点を除く。
pub fn public_body(b: &SheafBody, hidden: &HashSet<String>, has_hidden: bool) -> SheafBody {
    let _ = (b, hidden, has_hidden);
    todo!()
}

/// 比較表の CSV（Excel で開ける。論文は `papers` の順）。
pub fn table_csv(b: &SheafBody, papers: &[(String, String)]) -> String {
    let _ = (b, papers);
    todo!()
}

/// 報告（Markdown）。`papers` は（鍵, 題名）、`skipped` は（題名, 理由）。
pub fn report(
    name: &str,
    date: &str,
    b: &SheafBody,
    papers: &[(String, String)],
    skipped: &[(String, String)],
) -> String {
    let _ = (name, date, b, papers, skipped);
    todo!()
}

#[cfg(test)]
#[path = "sheaf_body_tests.rs"]
mod tests;
