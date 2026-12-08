//! server と web の両方で使う API の型。

pub mod account;
pub mod citations;
mod cite;
mod formula;
pub mod library;
mod mathtex;
mod palette;
pub mod pdf;
mod pos;
pub mod publish;
pub mod reading;
pub mod share;
mod slash;
mod word;

pub use cite::{cited_arxiv_id, cited_title, title_search_query};
pub use formula::{
    clean_tex, inline_tex, normalize_math_delimiters, readable_math, speakable, tex_to_text,
};
pub use mathtex::{AccentKind, AtomClass, MathNode, TableAlign, parse_math};
pub use palette::palette_matches;
pub use pos::{PartOfSpeech, guess_pos, pos_groups, pos_summary};
pub use slash::{SlashChunk, SlashReading, parse_slash_reading};
pub use word::word_at;

use serde::{Deserialize, Serialize};

/// アプリのバージョン（workspace の Cargo.toml の version）。
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
/// ビルドしたコミットの短い Git ハッシュ（分からなければ空文字）。build.rs が埋め込む。
pub const GIT_HASH: &str = env!("PAPER_READER_GIT_HASH");
/// ビルドしたコミットの日付（YYYY-MM-DD。分からなければ空文字）。
pub const GIT_DATE: &str = env!("PAPER_READER_GIT_DATE");

/// 表示用のバージョン文字列（例: `0.1.0 (535ee91, 2026-11-24)`）。
pub fn version_label(version: &str, git_hash: &str, git_date: &str) -> String {
    let hash = git_hash.trim();
    let date = git_date.trim();
    match (hash.is_empty(), date.is_empty()) {
        (true, _) => format!("{version} (コミット不明)"),
        (false, true) => format!("{version} ({hash})"),
        (false, false) => format!("{version} ({hash}, {date})"),
    }
}

/// このビルドのバージョン文字列。
pub fn build_version_label() -> String {
    version_label(APP_VERSION, GIT_HASH, GIT_DATE)
}

/// エラー応答の共通形式 `{ "error": "..." }`。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ErrorResponse {
    pub error: String,
}

/// `GET /api/paper?url=` のクエリ。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaperQuery {
    pub url: String,
}

/// `GET /api/paper` の応答。`html` はサーバーで無害化済み。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PaperResponse {
    /// 論文 ID（arXiv は `2301.00001v2`、bioRxiv・medRxiv は `biorxiv-2024.01.15.575123v1` のように頭を付ける）
    pub id: String,
    pub title: String,
    pub html: String,
    /// 実際に取得した HTML 版の URL
    pub source_url: String,
    /// この論文に貼った付箋（版違いでも同じ論文として扱う）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bookmark: Option<Bookmark>,
    /// 本文が PDF しか無い論文（ChemRxiv など）は、サーバーが PDF を取ってきて利用者の PDF に保存し、ここで返す
    /// （画面は `html` の代わりに PDF 表示で開く）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pdf: Option<pdf::PdfItem>,
}

/// bioRxiv の論文 ID の頭（`biorxiv-<DOI 10.1101/ の後>v<版>`）
pub const BIORXIV_ID_PREFIX: &str = "biorxiv-";
/// medRxiv の論文 ID の頭
pub const MEDRXIV_ID_PREFIX: &str = "medrxiv-";

/// ChemRxiv の論文 ID の頭（`chemrxiv-<記事 ID>`。検索結果・後で読む・ツリーで使う。開くと PDF になる）
pub const CHEMRXIV_ID_PREFIX: &str = "chemrxiv-";

/// 論文 ID から、`/api/paper` に渡して開き直す URL を作る（見た論文・履歴から開くとき）。
pub fn paper_open_url(id: &str) -> String {
    for (prefix, host) in [
        (BIORXIV_ID_PREFIX, "www.biorxiv.org"),
        (MEDRXIV_ID_PREFIX, "www.medrxiv.org"),
    ] {
        if let Some(rest) = id.strip_prefix(prefix) {
            return format!("https://{host}/content/10.1101/{rest}");
        }
    }
    if let Some(rest) = id.strip_prefix(CHEMRXIV_ID_PREFIX) {
        return format!("https://chemrxiv.org/engage/chemrxiv/article-details/{rest}");
    }
    format!("https://arxiv.org/abs/{id}")
}

/// この画面で開ける論文の ID か（arXiv・bioRxiv・medRxiv・ChemRxiv）。後で読む・ツリー・共有に入れられるもの。
pub fn is_openable_paper_id(id: &str) -> bool {
    if id.is_empty() || id.len() > 64 {
        return false;
    }
    if is_arxiv_id(id) {
        return true;
    }
    for prefix in [BIORXIV_ID_PREFIX, MEDRXIV_ID_PREFIX] {
        if let Some(rest) = id.strip_prefix(prefix) {
            // DOI 10.1101/ の後（数字と点）と、あれば版
            let body = match rest.rsplit_once('v') {
                Some((b, v)) if !v.is_empty() && v.bytes().all(|c| c.is_ascii_digit()) => b,
                _ => rest,
            };
            return !body.is_empty()
                && body.bytes().any(|c| c.is_ascii_digit())
                && body.bytes().all(|c| c.is_ascii_digit() || c == b'.');
        }
    }
    if let Some(rest) = id.strip_prefix(CHEMRXIV_ID_PREFIX) {
        return !rest.is_empty() && rest.bytes().all(|c| c.is_ascii_alphanumeric());
    }
    false
}

/// 論文 ID の取得元の名前（表示用）。
pub fn paper_source_name(id: &str) -> &'static str {
    if id.starts_with(BIORXIV_ID_PREFIX) {
        "bioRxiv"
    } else if id.starts_with(MEDRXIV_ID_PREFIX) {
        "medRxiv"
    } else if id.starts_with(CHEMRXIV_ID_PREFIX) {
        "ChemRxiv"
    } else if id.starts_with(pdf::PDF_PAPER_PREFIX) {
        "PDF"
    } else {
        "arXiv"
    }
}

/// 付箋（どこまで読んだか）。本文のブロック要素（段落・見出し・リスト項目など）の通し番号と、
/// その中の文字の位置（その文字がある行に付ける）、ブロックの書き出し（版が変わって番号がずれたときに
/// 探し直す手がかり）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Bookmark {
    pub block: u32,
    /// ブロックの本文の先頭から数えた文字の位置（UTF-16）
    #[serde(default)]
    pub offset: u32,
    pub snippet: String,
    /// 貼った時刻（UNIX 秒）
    pub updated_at: i64,
}

/// `PUT /api/bookmark` の本文。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BookmarkPut {
    pub paper_id: String,
    pub block: u32,
    #[serde(default)]
    pub offset: u32,
    pub snippet: String,
}

/// `DELETE /api/bookmark?paper_id=` のクエリ。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BookmarkQuery {
    pub paper_id: String,
}

/// 付箋に残す書き出しの最大文字数
pub const MAX_BOOKMARK_SNIPPET_CHARS: usize = 80;

/// 「後で読む」に残せる論文の数の上限
pub const MAX_READ_LATER: i64 = 200;

/// 後で読む論文 1 件。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReadLaterItem {
    /// 版なしの論文 ID
    pub id: String,
    pub title: String,
    pub authors: Vec<String>,
    /// 積んだ時刻（UNIX 秒）
    pub added_at: i64,
}

/// `GET /api/read-later` の応答（後から積んだ順）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReadLaterResponse {
    pub items: Vec<ReadLaterItem>,
}

/// `PUT /api/read-later` の本文。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReadLaterPut {
    pub paper_id: String,
    pub title: String,
    #[serde(default)]
    pub authors: Vec<String>,
}

/// `DELETE /api/read-later?paper_id=` のクエリ。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReadLaterQuery {
    pub paper_id: String,
}

/// 見た論文 1 件（`GET /api/papers`）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RecentPaper {
    pub id: String,
    pub title: String,
    pub source_url: String,
    /// 最後に開いた時刻（UNIX 秒）
    pub last_opened_at: i64,
    /// 開いた回数
    pub open_count: i64,
    /// この論文で調べた単語・解説した英文の数（履歴から）
    pub word_count: i64,
    pub sentence_count: i64,
    /// 本文が Mac にキャッシュされているか（されていれば arXiv にアクセスせずに開ける）
    pub cached: bool,
    /// 付箋を貼っているか
    #[serde(default)]
    pub bookmarked: bool,
}

/// 論文キャッシュの使用量。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct PaperCacheStats {
    pub papers: i64,
    pub html_bytes: i64,
    /// 図（画像）の数と大きさ
    pub assets: i64,
    pub asset_bytes: i64,
}

/// `GET /api/papers` の応答（最後に開いた順）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RecentPapersResponse {
    pub papers: Vec<RecentPaper>,
    pub cache: PaperCacheStats,
}

/// `DELETE /api/papers?id=&purge=` のクエリ。purge なら本文と図のキャッシュも消す。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeletePaperQuery {
    pub id: String,
    #[serde(default)]
    pub purge: bool,
}

/// `GET /api/health` の応答。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HealthResponse {
    pub server: bool,
    /// LLM ランタイムに疎通できたか（未確認なら `None`）
    pub llm: Option<bool>,
    /// 設定されているモデル名（LLM_MODEL）
    #[serde(default)]
    pub model: String,
    /// LLM ランタイムにそのモデルがあるか（疎通できなければ `None`）
    #[serde(default)]
    pub model_available: Option<bool>,
    /// サーバーのバージョン（Cargo.toml の version）
    #[serde(default)]
    pub version: String,
    /// サーバーをビルドしたコミットの短い Git ハッシュ（分からなければ空文字）
    #[serde(default)]
    pub git_hash: String,
    /// そのコミットの日付（YYYY-MM-DD。分からなければ空文字）
    #[serde(default)]
    pub git_date: String,
    /// チャットの Web 検索が使えるか（OLLAMA_API_KEY が設定されているか）
    #[serde(default)]
    pub web_search: bool,
    /// アプリから Claude Code で Issue を実装できるか（DEV_RUNNER_ENABLED=true のときだけ）
    #[serde(default)]
    pub dev_runner: bool,
    /// 不具合・要望（フィードバック）を書けるか（FEEDBACK_ENABLED=true か。既定は無効）
    #[serde(default)]
    pub feedback: bool,
    /// 全分野の検索（OpenAlex）が使えるか（OPENALEX_SEARCH が無効でないか）
    #[serde(default)]
    pub openalex: bool,
}

/// `GET /api/dict?word=` のクエリ。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DictQuery {
    pub word: String,
}

/// 辞書の 1 項目。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DictEntry {
    pub headword: String,
    /// 元データの " / " 区切りで分割した訳。`『』` は重要な訳を示す（元データの記法）
    pub meanings: Vec<String>,
}

/// `GET /api/dict` の応答。見つからなければ `headword` は `None`、`meanings` は空。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DictResponse {
    /// 正規化（記号除去・小文字化）した検索語
    pub query: String,
    pub headword: Option<String>,
    pub meanings: Vec<String>,
    /// 関連する見出し語（"running" に対する "run"、"went" に対する "go" など）
    #[serde(default)]
    pub related: Vec<DictEntry>,
    /// 単語帳に保存した情報（カタカナの読み、辞書に無い語の訳、検索回数）。
    /// 見出し語があればその語、無ければ検索語について
    #[serde(default)]
    pub note: Option<WordNote>,
    /// 単語帳の使用量
    #[serde(default)]
    pub store: Option<WordStoreStats>,
}

impl DictResponse {
    /// 単語帳の見出し（辞書にあれば見出し語、無ければ検索語）。
    pub fn note_word(&self) -> &str {
        self.headword.as_deref().unwrap_or(&self.query)
    }

    /// AI に訳を頼むべきか（辞書に無く、保存した訳も無い）。
    pub fn needs_ai_meanings(&self) -> bool {
        self.headword.is_none() && self.note.as_ref().is_none_or(|n| n.meanings.is_empty())
    }

    /// AI に訳・読みを頼むべきか。一度頼んだ語は（結果が空でも）頼み直さない。
    pub fn wants_ai(&self, want_kana: bool) -> bool {
        if !self.query.chars().any(|c| c.is_ascii_alphabetic()) {
            return false;
        }
        if self.note.as_ref().is_some_and(|n| n.ai_checked) {
            return false;
        }
        let no_kana = self.note.as_ref().is_none_or(|n| n.kana.is_none());
        self.needs_ai_meanings() || (want_kana && no_kana)
    }
}

/// 単語帳の情報をだれが書いたか。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum WordSource {
    /// ローカル LLM が推定した
    Llm,
    /// 利用者が登録した
    User,
}

impl WordSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Llm => "llm",
            Self::User => "user",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "llm" => Some(Self::Llm),
            "user" => Some(Self::User),
            _ => None,
        }
    }
}

/// 単語帳の 1 語（検索回数と、辞書を補う情報）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WordNote {
    pub word: String,
    /// カタカナの読み（英語の発音をカタカナで表したもの）
    pub kana: Option<String>,
    pub kana_source: Option<WordSource>,
    /// 辞書に無い語の訳（AI 訳か、自分で登録した訳）
    pub meanings: Vec<String>,
    pub meanings_source: Option<WordSource>,
    /// 辞書で引いた回数
    pub lookup_count: i64,
    /// 最後に引いた時刻（UNIX 秒）
    pub last_looked_at: i64,
    /// AI に訳・読みを問い合わせ済みか
    #[serde(default)]
    pub ai_checked: bool,
    /// ローカル辞書の最初の訳（単語帳の一覧で使う。辞書に無ければ `None`）
    #[serde(default)]
    pub dict_summary: Option<String>,
}

impl WordNote {
    /// 自分で登録した情報があるか（自動では消さない）。
    pub fn is_user(&self) -> bool {
        self.kana_source == Some(WordSource::User) || self.meanings_source == Some(WordSource::User)
    }
}

/// 単語帳の使用量。
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct WordStoreStats {
    pub count: i64,
    /// 上限（これを超えると、検索回数の少ない語から自動で消す。自分で登録した語は消さない）
    pub max: i64,
}

impl WordStoreStats {
    /// 上限の 9 割を超えた（整理するか確かめる）。
    pub fn near_full(&self) -> bool {
        self.max > 0 && self.count * 10 >= self.max * 9
    }
}

/// `POST /api/dict/ai` の body。辞書に無い語の訳と、カタカナの読みを LLM に推定させて単語帳に保存する。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DictAiRequest {
    pub word: String,
    /// 単語を含む段落（訳を文脈に合わせるため。長ければサーバーで切り詰める）
    #[serde(default)]
    pub context: String,
}

/// 単語帳の並び順。
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum WordSort {
    /// 検索回数の多い順
    #[default]
    Count,
    /// 最近引いた順
    Recent,
    /// アルファベット順
    Alpha,
}

/// `GET /api/words` のクエリ。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WordListQuery {
    /// 見出しの前方一致
    #[serde(default)]
    pub q: String,
    #[serde(default)]
    pub sort: WordSort,
    #[serde(default)]
    pub offset: i64,
}

/// 単語帳の 1 ページで返す数
pub const WORD_PAGE_SIZE: i64 = 100;

/// `GET /api/words` の応答。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct WordListResponse {
    pub items: Vec<WordNote>,
    /// 条件に合う語の数
    pub total: i64,
    pub store: WordStoreStats,
}

/// `POST /api/words` の body（自分で登録・編集する）。空の項目は変えない。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WordUpsert {
    pub word: String,
    #[serde(default)]
    pub kana: String,
    /// 訳（1 行に 1 つ、または「、」「;」区切り）
    #[serde(default)]
    pub meanings: String,
}

/// `POST /api/words/delete` の body。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WordDelete {
    pub words: Vec<String>,
}

/// `POST /api/words/prune` の body。検索回数の少ない順に `count` 語を消す（自分で登録した語は残す）。
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct WordPrune {
    pub count: i64,
}

/// 削除の結果。
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct WordDeleteResult {
    pub deleted: i64,
    pub store: WordStoreStats,
}

/// 単語帳の訳の入力を、1 つずつの訳に分ける（改行・「、」「;」「/」区切り）。
pub fn split_user_meanings(s: &str) -> Vec<String> {
    s.split(['\n', '、', ';', '；', '/'])
        .map(|m| normalize_whitespace(m).trim().to_string())
        .filter(|m| !m.is_empty())
        .collect()
}

/// カタカナの読みとして使える文字だけか（カタカナ・長音・中黒・空白）。
pub fn is_kana_reading(s: &str) -> bool {
    !s.trim().is_empty()
        && s.chars()
            .all(|c| matches!(c, '\u{30A1}'..='\u{30FA}' | 'ー' | '・' | ' ' | '\u{3000}'))
}

/// 解説のモード。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Word,
    Sentence,
    /// 数式（`text` は LaTeX）。選び方で決まるので、`detect` はこれを返さない
    Formula,
}

impl Mode {
    /// 選択文字列から mode を判定する。空白で区切った語が 1 つなら `Word`。
    pub fn detect(text: &str) -> Mode {
        if text.split_whitespace().count() <= 1 {
            Mode::Word
        } else {
            Mode::Sentence
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Word => "word",
            Mode::Sentence => "sentence",
            Mode::Formula => "formula",
        }
    }
}

/// 解説の種類。`Standard` は対象に合わせた解説（単語・英文は英語の解説、数式は数式の解説）、
/// `Academic` は内容（概念・背景・論文の中での役割）の解説で、利用者が選んだときだけ使う。
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum ExplainStyle {
    #[default]
    Standard,
    Academic,
}

impl ExplainStyle {
    pub fn as_str(self) -> &'static str {
        match self {
            ExplainStyle::Standard => "standard",
            ExplainStyle::Academic => "academic",
        }
    }
}

/// 利用者が個別にオン・オフできる機能（`GET/PUT /api/settings`）。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Feature {
    /// 英語: 単語の辞書・AI 訳と、語・英文の英語の解説
    English,
    /// 数式: 数式の解説
    Formula,
    /// 学術: 概念・背景・論文の中での位置づけの解説
    Academic,
}

impl Feature {
    /// 既定の優先順
    pub const ALL: [Feature; 3] = [Feature::English, Feature::Formula, Feature::Academic];

    pub fn label(self) -> &'static str {
        match self {
            Feature::English => "英語",
            Feature::Formula => "数式",
            Feature::Academic => "学術",
        }
    }

    /// この選択に使える機能か（英語は語・英文、数式は数式、学術はどれにも使える）。
    pub fn applies_to(self, mode: Mode) -> bool {
        match self {
            Feature::English => matches!(mode, Mode::Word | Mode::Sentence),
            Feature::Formula => mode == Mode::Formula,
            Feature::Academic => true,
        }
    }

    /// この機能で解説するときの解説の種類。
    pub fn style(self) -> ExplainStyle {
        match self {
            Feature::English | Feature::Formula => ExplainStyle::Standard,
            Feature::Academic => ExplainStyle::Academic,
        }
    }
}

/// 機能のオン・オフと優先順（利用者ごとに保存する）。
///
/// - オフの機能は、選択しても動かさない（英語がオフなら単語の辞書も引かない）
/// - 1 つの選択に複数の機能が使えるとき（英文なら英語と学術）は、`priority` で先のものを最初の解説にする
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct FeatureSettings {
    pub english: bool,
    pub formula: bool,
    pub academic: bool,
    /// 先のものほど優先する。`normalized` で 3 つが 1 回ずつ並ぶ形にそろえる
    pub priority: Vec<Feature>,
    /// 補助輪モード（英語が苦手な人・初めての人向け）。操作の案内を多めに出し、
    /// オンにしたときに「選択したら自動で解説」とスラッシュリーディングをオンにする
    pub guided: bool,
}

impl Default for FeatureSettings {
    /// いままでと同じ動き（すべてオン。英語・数式の解説が先で、学術は選んだときだけ。補助輪はオフ）
    fn default() -> Self {
        Self {
            english: true,
            formula: true,
            academic: true,
            priority: Feature::ALL.to_vec(),
            guided: false,
        }
    }
}

impl FeatureSettings {
    pub fn enabled(&self, f: Feature) -> bool {
        match f {
            Feature::English => self.english,
            Feature::Formula => self.formula,
            Feature::Academic => self.academic,
        }
    }

    pub fn set_enabled(&mut self, f: Feature, on: bool) {
        match f {
            Feature::English => self.english = on,
            Feature::Formula => self.formula = on,
            Feature::Academic => self.academic = on,
        }
    }

    /// 優先順の重なりを除き、足りない機能を既定の順で後ろに足す。
    pub fn normalized(mut self) -> Self {
        let mut order = Vec::with_capacity(Feature::ALL.len());
        for f in self.priority.iter().chain(Feature::ALL.iter()) {
            if !order.contains(f) {
                order.push(*f);
            }
        }
        self.priority = order;
        self
    }

    /// この選択に使えて、オンになっている機能（優先順）。
    pub fn available(&self, mode: Mode) -> Vec<Feature> {
        self.priority
            .iter()
            .copied()
            .filter(|f| self.enabled(*f) && f.applies_to(mode))
            .collect()
    }

    /// 選択したときに最初に出す解説の種類。使える機能が無ければ None。
    pub fn default_style(&self, mode: Mode) -> Option<ExplainStyle> {
        self.available(mode).first().map(|f| f.style())
    }

    /// その種類の解説をこの選択に使ってよいか。
    pub fn allows(&self, mode: Mode, style: ExplainStyle) -> bool {
        self.available(mode).iter().any(|f| f.style() == style)
    }
}

/// `GET /api/settings` の応答と `PUT /api/settings` の body。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct UserSettings {
    pub features: FeatureSettings,
}

/// LLM に渡す選択文字列の上限（文字数）
pub const MAX_TEXT_CHARS: usize = 2_000;
/// LLM に渡す文脈の上限（文字数）
pub const MAX_CONTEXT_CHARS: usize = 4_000;

/// `POST /api/explain` の body。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExplainRequest {
    pub mode: Mode,
    pub text: String,
    #[serde(default)]
    pub context: String,
    /// true ならキャッシュを使わずに生成し直す
    #[serde(default)]
    pub regenerate: bool,
    /// 英文の解説にスラッシュリーディング（意味のまとまりごとの区切りと直訳）を入れる
    #[serde(default)]
    pub slash: bool,
    /// 解説の種類（省略時は対象に合わせた解説）
    #[serde(default)]
    pub style: ExplainStyle,
}

/// チャットの質問 1 件の上限（文字数）
pub const MAX_CHAT_QUESTION_CHARS: usize = 1_000;
/// チャットの回答 1 件・解説の上限（文字数。LLM に渡す分はサーバーがさらに切り詰める）
pub const MAX_CHAT_ANSWER_CHARS: usize = 12_000;
/// 一度に送るやり取りの上限（件数。質問と回答を 1 件ずつ数える）
pub const MAX_CHAT_MESSAGES: usize = 21;

/// チャットの発言者。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ChatRole {
    User,
    Assistant,
}

/// チャットの発言 1 件。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChatMessage {
    pub role: ChatRole,
    pub content: String,
}

/// `POST /api/chat` の body。解説のあとに続けて質問する。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChatRequest {
    /// 解説した対象が単語か英文か
    pub mode: Mode,
    /// 解説した対象
    pub text: String,
    #[serde(default)]
    pub context: String,
    /// 表示した解説（Markdown）
    #[serde(default)]
    pub explanation: String,
    /// 表示した解説の種類
    #[serde(default)]
    pub style: ExplainStyle,
    /// これまでのやり取り。質問と回答が交互で、最後が今回の質問
    pub messages: Vec<ChatMessage>,
    /// 今回の質問の前に Web 検索（ollama.com）し、結果を出典つきで添える
    #[serde(default)]
    pub web_search: bool,
}

/// Web 検索の結果 1 件（回答の出典として画面に出す）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WebSource {
    pub title: String,
    pub url: String,
}

/// 送る件数の上限に収まるよう、古いやり取りから除く（先頭は質問のまま）。
pub fn recent_chat_messages(messages: &[ChatMessage]) -> &[ChatMessage] {
    let mut start = messages.len().saturating_sub(MAX_CHAT_MESSAGES);
    while start < messages.len() && messages[start].role != ChatRole::User {
        start += 1;
    }
    &messages[start..]
}

/// 英文の解説のスラッシュリーディングの見出し。
pub const SLASH_READING_HEADING: &str = "## スラッシュリーディング";

/// Markdown から、`heading` の行から次の「## 」見出しの手前までを取り除く（無ければそのまま）。
/// スラッシュリーディングを表示しない設定のときに使う。
pub fn without_section<'a>(markdown: &'a str, heading: &str) -> std::borrow::Cow<'a, str> {
    let mut lines = markdown.split_inclusive('\n');
    if !markdown
        .split_inclusive('\n')
        .any(|l| l.trim_end() == heading)
    {
        return std::borrow::Cow::Borrowed(markdown);
    }
    let mut out = String::with_capacity(markdown.len());
    let mut skipping = false;
    for line in lines.by_ref() {
        let t = line.trim_end();
        if t == heading {
            skipping = true;
            continue;
        }
        if skipping && t.starts_with("## ") {
            skipping = false;
        }
        if !skipping {
            out.push_str(line);
        }
    }
    std::borrow::Cow::Owned(out)
}

/// 表示できない LaTeX の矢印（LLM が書きがち）を記号に置き換える。
pub fn plain_arrows(markdown: &str) -> std::borrow::Cow<'_, str> {
    const ARROWS: [(&str, &str); 4] = [
        ("$\\rightarrow$", "→"),
        ("$\\to$", "→"),
        ("$\\Rightarrow$", "⇒"),
        ("$\\leftarrow$", "←"),
    ];
    if !markdown.contains('$') {
        return std::borrow::Cow::Borrowed(markdown);
    }
    let mut s = markdown.to_string();
    for (from, to) in ARROWS {
        s = s.replace(from, to);
    }
    std::borrow::Cow::Owned(s)
}

/// 検索の並び順。
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum SearchSort {
    /// 関連度順
    #[default]
    Relevance,
    /// 投稿日の新しい順
    Newest,
}

/// 検索先。
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum SearchSource {
    /// arXiv API（export.arxiv.org）
    #[default]
    Arxiv,
    /// OpenAlex（api.openalex.org）。arXiv・bioRxiv・medRxiv・ChemRxiv・学術誌をまとめて探す
    Openalex,
}

impl SearchSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::Arxiv => "arXiv",
            Self::Openalex => "全分野（OpenAlex）",
        }
    }
}

/// 検索結果 1 ページの件数
pub const SEARCH_PAGE_SIZE: u32 = 20;

/// `GET /api/search?q=&start=&sort=` のクエリ。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SearchQuery {
    pub q: String,
    #[serde(default)]
    pub start: u32,
    #[serde(default)]
    pub sort: SearchSort,
    #[serde(default)]
    pub source: SearchSource,
}

/// 検索結果の 1 件。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SearchItem {
    /// バージョンを除いた論文 ID（例: `1706.03762`）
    pub id: String,
    pub title: String,
    pub authors: Vec<String>,
    /// アブストラクト（空白をまとめたもの）
    pub summary: String,
    /// 初版の投稿日（YYYY-MM-DD）
    pub published: String,
    /// 主分類（例: `cs.CL`）。OpenAlex では主なトピック
    pub primary_category: String,
    /// 取得元の名前（例: `arXiv`・`bioRxiv`・掲載誌の名前）
    #[serde(default)]
    pub venue: String,
    /// 外部の論文ページ（`id` が空 = この画面で開けない論文は、ここを新しいタブで開く）
    #[serde(default)]
    pub link: String,
}

/// `GET /api/search` の応答。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SearchResponse {
    pub total: u64,
    pub start: u32,
    pub items: Vec<SearchItem>,
}

/// 入力欄の文字列が論文の URL か arXiv ID なら、`/api/paper` に渡す URL を返す。
/// それ以外（キーワード）なら `None`（検索する）。
pub fn paper_url_from_input(input: &str) -> Option<String> {
    let s = input.trim();
    let lower = s.to_ascii_lowercase();
    if lower.starts_with("https://")
        || lower.starts_with("http://")
        || lower.starts_with("arxiv.org/")
    {
        return Some(if lower.starts_with("arxiv.org/") {
            format!("https://{s}")
        } else {
            s.to_string()
        });
    }
    let id = if lower.starts_with("arxiv:") {
        &s[6..]
    } else {
        s
    };
    is_arxiv_id(id).then(|| format!("https://arxiv.org/abs/{id}"))
}

/// `1706.03762`, `2301.12345v2`, `hep-th/9901001`, `math.AG/0601001v1` のような arXiv ID か。
pub fn is_arxiv_id(s: &str) -> bool {
    let (base, _versioned) = match s.rsplit_once('v') {
        Some((b, v)) if !v.is_empty() && v.bytes().all(|c| c.is_ascii_digit()) => (b, true),
        _ => (s, false),
    };
    let digits = |t: &str| !t.is_empty() && t.bytes().all(|c| c.is_ascii_digit());
    if let Some((yymm, num)) = base.split_once('.')
        && yymm.len() == 4
        && digits(yymm)
        && (num.len() == 4 || num.len() == 5)
        && digits(num)
    {
        return true;
    }
    if let Some((archive, num)) = base.split_once('/') {
        let archive_ok = !archive.is_empty()
            && archive
                .bytes()
                .all(|c| c.is_ascii_alphabetic() || c == b'-' || c == b'.');
        return archive_ok && num.len() == 7 && digits(num);
    }
    false
}

/// フィードバックに添える、アプリの状態（「状況を添付する」をオンにしたときだけ保存する本文に載る）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct FeedbackContext {
    #[serde(default)]
    pub paper_id: Option<String>,
    #[serde(default)]
    pub paper_title: Option<String>,
    /// 選択中のテキスト
    #[serde(default)]
    pub selection: Option<String>,
    /// 表示中のタブ
    #[serde(default)]
    pub tab: String,
    /// ブラウザの User-Agent
    #[serde(default)]
    pub user_agent: String,
}

/// `POST /api/feedback/preview` の body（LLM がラベルとタイトルを付ける前の下書き）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct FeedbackDraft {
    /// 空なら LLM が付ける
    #[serde(default)]
    pub title: String,
    pub body: String,
    #[serde(default)]
    pub include_context: bool,
    #[serde(default)]
    pub context: FeedbackContext,
    /// true なら、ラベルとタイトルに加えて本文の文章も LLM が整える（web の既定）
    #[serde(default)]
    pub rewrite: bool,
}

/// `POST /api/feedback/preview` の応答。この内容でサーバーに保存する。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct FeedbackPreview {
    pub title: String,
    /// LLM が選んだラベル（付けられなければ needs-triage）
    pub labels: Vec<String>,
    /// 保存する本文（Markdown。添付した状況を含む）
    pub saved_body: String,
    /// ラベルを LLM が付けたか（失敗したら needs-triage だけ）
    pub llm_labeled: bool,
    /// 保存する本文に使った内容（整えたなら整えた文章、そうでなければ書いたまま）
    #[serde(default)]
    pub body: String,
    /// 本文の文章を LLM が整えたか
    #[serde(default)]
    pub rewritten: bool,
    /// 整えたときの、書いたままの文章で組み立てた本文（元に戻す用。整えていなければ空）
    #[serde(default)]
    pub original_saved_body: String,
}

/// `POST /api/feedback` の body（プレビューを確認・修正したもの）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct FeedbackSubmit {
    pub title: String,
    pub body: String,
    pub labels: Vec<String>,
    #[serde(default)]
    pub include_context: bool,
    #[serde(default)]
    pub context: FeedbackContext,
}

/// 保存したフィードバック 1 件。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FeedbackItem {
    pub id: i64,
    pub created_at: i64,
    pub title: String,
    pub labels: Vec<String>,
    /// "saved"。以前 GitHub に送っていたころの行は "created" / "pending" のまま
    pub status: String,
    /// 書いた利用者の名前（以前の行は「（以前の記録）」）
    #[serde(default)]
    pub author: String,
    /// 保存した本文（Markdown）
    #[serde(default)]
    pub body: String,
    /// 自分が書いたものか
    #[serde(default)]
    pub mine: bool,
    /// スクリーンショットがあるか（`GET /api/feedback/{id}/screenshot`）
    #[serde(default)]
    pub has_screenshot: bool,
    /// 管理者が GitHub の Issue にしたときの番号と URL（以前 GitHub に送っていたころの行も）
    #[serde(default)]
    pub issue_number: Option<u32>,
    #[serde(default)]
    pub issue_url: Option<String>,
}

/// `DELETE /api/feedback/{id}` の応答。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FeedbackDeleteResponse {
    pub id: i64,
}

/// ラベルの定義（表示用）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FeedbackLabel {
    pub name: String,
    /// 16 進の色（# なし）
    pub color: String,
    pub description: String,
    /// "type"（種類）, "area"（機能の場所）, "meta"（自動で付くもの）
    pub kind: String,
}

/// `GET /api/feedback` の応答。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct FeedbackListResponse {
    pub labels: Vec<FeedbackLabel>,
    /// 新しい順（管理者は全員分、それ以外は自分の分だけ）
    pub items: Vec<FeedbackItem>,
    /// 全員分の一覧か（管理者）
    #[serde(default)]
    pub all_users: bool,
}

/// フィードバック本文の上限（文字数）
pub const MAX_FEEDBACK_BODY_CHARS: usize = 4_000;
/// フィードバックのタイトルの上限（文字数）
pub const MAX_FEEDBACK_TITLE_CHARS: usize = 120;
/// フィードバックに添えるスクリーンショットの上限（バイト）
pub const MAX_FEEDBACK_SCREENSHOT_BYTES: usize = 8 * 1024 * 1024;

/// 解説した英文で検出した文法項目（SSE の tags イベント）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ExplainTag {
    pub tag_id: String,
    pub name: String,
    pub category: String,
    /// 英文中で該当する部分
    pub span: String,
    /// タグの 1 行説明（grammar_tags.yaml の hint。guide が空のときに表示する）
    #[serde(default)]
    pub hint: String,
    /// 画面に出す解説（grammar_tags.yaml の guide。無ければ空）
    #[serde(default)]
    pub guide: TagGuide,
}

/// 文法項目の解説の例文。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct TagExample {
    pub en: String,
    pub ja: String,
}

/// 文法項目の解説（TOEIC 対策向け。画面にだけ出し、LLM には渡さない）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct TagGuide {
    /// ひとことで言うと
    pub summary: String,
    /// 形
    pub form: String,
    pub examples: Vec<TagExample>,
    /// TOEIC での見分け方・解き方
    pub toeic: String,
    /// 注意（無ければ空）
    pub caution: String,
}

/// 文法タグ 1 件（`GET /api/grammar-tags`）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GrammarTagInfo {
    pub id: String,
    pub name: String,
    pub category: String,
    pub aliases: Vec<String>,
    pub hint: String,
    #[serde(default)]
    pub guide: TagGuide,
    /// 履歴に出てきた回数（その文法項目を含む英文の数）
    pub count: u64,
}

/// `GET /api/grammar-tags` の応答。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct GrammarTagsResponse {
    /// カテゴリ名（表示の順番）
    pub categories: Vec<String>,
    pub tags: Vec<GrammarTagInfo>,
}

/// 履歴の 1 件（調べた単語・解説した文）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HistoryEntry {
    pub id: i64,
    pub paper_id: String,
    pub paper_title: String,
    pub mode: Mode,
    pub text: String,
    /// 解説に使った文脈（切り詰め済み）
    pub context: String,
    /// 最後に調べた時刻（UNIX 秒）
    pub updated_at: i64,
    /// 現在のモデルで解説がキャッシュされているか
    pub has_explanation: bool,
    /// 英文で検出した文法タグの id
    #[serde(default)]
    pub tags: Vec<String>,
}

/// `POST /api/history` の body。同じ論文・mode・text なら時刻と文脈を更新する。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HistoryRecord {
    pub paper_id: String,
    pub paper_title: String,
    pub mode: Mode,
    pub text: String,
    #[serde(default)]
    pub context: String,
    /// 英文で検出した文法タグの id。空なら既存の値を残す
    #[serde(default)]
    pub tags: Vec<String>,
}

/// `GET /api/history?paper=` のクエリ。`paper` が無ければ全論文。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HistoryQuery {
    #[serde(default)]
    pub paper: Option<String>,
}

/// `GET /api/history` の応答（新しい順）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct HistoryResponse {
    pub entries: Vec<HistoryEntry>,
}

/// `/api/explain` の SSE イベント名。
pub mod sse_event {
    /// 解説の断片。data は追記する文字列
    pub const TOKEN: &str = "token";
    /// 正常終了
    pub const DONE: &str = "done";
    /// 失敗。data はエラーメッセージ
    pub const ERROR: &str = "error";
    /// 他の解説の生成待ち
    pub const QUEUED: &str = "queued";
    /// 生成開始（順番待ちが終わった）
    pub const STARTED: &str = "started";
    /// キャッシュから返す（このあと tags（英文のみ）と token と done が続く）
    pub const CACHED: &str = "cached";
    /// 英文で使われている文法項目。data は `Vec<ExplainTag>` の JSON（mode=sentence のときだけ、解説の前に送る）
    pub const TAGS: &str = "tags";
    /// 解説に添えた知識（RAG）。data は `Vec<KnowledgeRef>` の JSON（添えたときだけ、最初に送る）
    pub const KNOWLEDGE: &str = "knowledge";
    /// チャットで Web 検索した結果の出典。data は `Vec<WebSource>` の JSON（検索したときだけ、回答の前に送る）
    pub const SOURCES: &str = "sources";
}

/// 知識（RAG）1 件の上限（文字数）
pub const MAX_KNOWLEDGE_TERM_CHARS: usize = 80;
pub const MAX_KNOWLEDGE_SUMMARY_CHARS: usize = 600;

/// 解説に添えた知識（表示用）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct KnowledgeRef {
    pub id: i64,
    pub term: String,
}

/// 知識（RAG）1 件。解説から LLM が整理して登録する。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct KnowledgeItem {
    pub id: i64,
    /// 中心となる用語
    pub term: String,
    /// 日本語の要点
    pub summary: String,
    /// 登録したときに選んでいた語・英文・数式
    #[serde(default)]
    pub source_text: String,
    #[serde(default)]
    pub paper_id: Option<String>,
    pub created_at: i64,
}

/// `GET /api/knowledge` の応答。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct KnowledgeListResponse {
    /// 新しい順
    pub items: Vec<KnowledgeItem>,
    /// 登録できる上限
    pub max: i64,
    /// 埋め込みモデル（空なら知識は使えない）
    pub embed_model: String,
}

/// `POST /api/knowledge` の body。表示中の解説から知識を作って登録する。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct KnowledgeAdd {
    pub mode: Mode,
    pub text: String,
    #[serde(default)]
    pub context: String,
    /// 表示した解説（Markdown）
    pub explanation: String,
    #[serde(default)]
    pub paper_id: Option<String>,
}

/// SSE の 1 イベント。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    /// `event:` 行（無ければ "message"）
    pub event: String,
    /// `data:` 行を改行でつないだもの
    pub data: String,
}

/// 受信したバイト列（文字列化済み）を少しずつ渡すと、完成したイベントを返す SSE パーサー。
/// `\n`, `\r\n`, `\r` の改行に対応する。コメント行（`:` 始まり）は無視する。
#[derive(Debug, Default)]
pub struct SseParser {
    buf: String,
    event: Option<String>,
    data: Vec<String>,
    /// 直前のチャンクが `\r` で終わったか（次の `\n` を読み飛ばす）
    pending_cr: bool,
}

impl SseParser {
    pub fn push(&mut self, chunk: &str) -> Vec<SseEvent> {
        let mut chunk = chunk;
        if self.pending_cr {
            chunk = chunk.strip_prefix('\n').unwrap_or(chunk);
            self.pending_cr = false;
        }
        self.buf.push_str(chunk);

        let mut out = Vec::new();
        while let Some(pos) = self.buf.find(['\n', '\r']) {
            let line: String = self.buf[..pos].to_string();
            let is_cr = self.buf.as_bytes()[pos] == b'\r';
            let mut consumed = pos + 1;
            if is_cr {
                if self.buf.len() > consumed {
                    if self.buf.as_bytes()[consumed] == b'\n' {
                        consumed += 1;
                    }
                } else {
                    self.pending_cr = true;
                }
            }
            self.buf.drain(..consumed);
            if let Some(ev) = self.line(&line) {
                out.push(ev);
            }
        }
        out
    }

    fn line(&mut self, line: &str) -> Option<SseEvent> {
        if line.is_empty() {
            if self.data.is_empty() && self.event.is_none() {
                return None;
            }
            let ev = SseEvent {
                event: self.event.take().unwrap_or_else(|| "message".into()),
                data: std::mem::take(&mut self.data).join("\n"),
            };
            return Some(ev);
        }
        if line.starts_with(':') {
            return None;
        }
        let (field, value) = match line.split_once(':') {
            Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
            None => (line, ""),
        };
        match field {
            "event" => self.event = Some(value.to_string()),
            "data" => self.data.push(value.to_string()),
            _ => {}
        }
        None
    }
}

/// 文脈が `max_chars` を超えるとき、選択文字列の位置を中心に切り詰める（前後に "…" を付ける）。
pub fn clip_context(context: &str, text: &str, max_chars: usize) -> String {
    let chars: Vec<char> = context.chars().collect();
    if chars.len() <= max_chars {
        return context.to_string();
    }
    let budget = max_chars.saturating_sub(2);
    let center = context
        .find(text)
        .map(|byte| context[..byte].chars().count() + text.chars().count() / 2)
        .unwrap_or(0);
    let start = center
        .saturating_sub(budget / 2)
        .min(chars.len().saturating_sub(budget));
    let end = (start + budget).min(chars.len());
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    out.extend(&chars[start..end]);
    if end < chars.len() {
        out.push('…');
    }
    out
}

/// `GET /api/ranking` の応答。学習すべき単語と文法項目のランキング。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RankingResponse {
    /// 数え始めた時刻（UNIX 秒）。0 ならこれまでの全部
    pub since: i64,
    /// 何度も辞書で引いた語（引いた回数の多い順）
    pub words: Vec<RankedWord>,
    /// 解説した英文によく出た文法項目（英文の数の多い順）
    pub grammar: Vec<RankedGrammar>,
    /// 期間中に辞書を引いた回数
    pub lookups: i64,
    /// 期間中に解説した英文の数
    pub sentences: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RankedWord {
    pub word: String,
    pub count: i64,
    /// 単語帳の訳か辞書の最初の訳
    #[serde(default)]
    pub meaning: Option<String>,
    #[serde(default)]
    pub kana: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RankedGrammar {
    pub tag_id: String,
    pub name: String,
    pub category: String,
    pub hint: String,
    pub count: i64,
}

/// `POST /api/ranking/reset` の body。`since` から数え直す（画面がその日の 0 時を送る。0 ならこれまでの全部）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RankingReset {
    pub since: i64,
}

// ───────────── 開発（アプリから Claude Code で Issue を実装する） ─────────────

/// 開発の機能に使うトークンを送るヘッダー
pub const DEV_TOKEN_HEADER: &str = "x-dev-token";
/// 1 回に実装を頼める Issue の数
pub const MAX_DEV_ISSUES: usize = 5;

/// Claude の利用枠の 1 つ（5 時間枠・7 日枠）。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct LimitWindow {
    /// 使った割合（0〜1）
    pub utilization: f64,
    /// リセットされる時刻（UNIX 秒）
    pub resets_at: i64,
}

/// Claude の利用状況（Claude Code の rate_limit_event から取る）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ClaudeLimits {
    #[serde(default)]
    pub five_hour: Option<LimitWindow>,
    #[serde(default)]
    pub seven_day: Option<LimitWindow>,
    /// "allowed" など
    #[serde(default)]
    pub status: String,
    /// 確かめた時刻（UNIX 秒）
    pub checked_at: i64,
}

/// 1 回の実行で使ったトークンと費用の目安。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ClaudeUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_creation_tokens: u64,
    /// API の料金に換算した目安（サブスクリプションでは請求されない）
    pub cost_usd: f64,
    pub turns: u64,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DevStatus {
    Running,
    /// 利用枠（5 時間枠・7 日枠）を使い切ったので、回復を待っている（`resume_at` に続きから再開する）
    Waiting,
    Done,
    Failed,
    Stopped,
    /// Claude Code が利用者に確認を求めて止まった。回答（`POST /api/dev/reply`）が届くと同じセッションで続ける
    Asking,
}

/// 確認のやり取りで、誰の発言か。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DevSpeaker {
    Claude,
    User,
}

/// 確認のやり取りの 1 件（Claude の質問か、利用者の回答）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DevMessage {
    pub at: i64,
    pub from: DevSpeaker,
    pub text: String,
}

/// 確認への回答の文字数の上限
pub const MAX_DEV_REPLY_CHARS: usize = 4_000;

/// `POST /api/dev/reply` の body。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DevReplyRequest {
    pub message: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DevLogKind {
    /// Claude の文章
    Text,
    /// 道具の使用（コマンド・ファイル）
    Tool,
    /// 実行の始まり・終わりなど
    Info,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DevLogLine {
    pub at: i64,
    pub kind: DevLogKind,
    pub text: String,
}

/// 実行中・最後の実行。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DevRun {
    pub id: u64,
    pub issues: Vec<u32>,
    pub status: DevStatus,
    pub started_at: i64,
    #[serde(default)]
    pub finished_at: Option<i64>,
    /// 新しいものが後ろ（古いものは捨てる）
    pub log: Vec<DevLogLine>,
    /// 実行を始めたときの利用状況
    #[serde(default)]
    pub before: Option<ClaudeLimits>,
    /// 実行を終えたあとの利用状況
    #[serde(default)]
    pub after: Option<ClaudeLimits>,
    #[serde(default)]
    pub usage: Option<ClaudeUsage>,
    /// Claude の最後のまとめ（Markdown）
    #[serde(default)]
    pub summary: String,
    /// Claude Code のセッション（`claude --resume` で続きを見られる）
    #[serde(default)]
    pub session_id: String,
    /// 利用枠の回復を待っているとき、続きから再開する時刻（秒）
    #[serde(default)]
    pub resume_at: Option<i64>,
    /// 続きから再開した回数
    #[serde(default)]
    pub resumes: u32,
    /// Claude の確認と利用者の回答（古い順）
    #[serde(default)]
    pub messages: Vec<DevMessage>,
    /// 終わったらサーバーがマージ・反映するか
    #[serde(default)]
    pub auto_merge: bool,
    /// サーバーが検査して main にマージした Issue
    #[serde(default)]
    pub merged: Vec<u32>,
}

/// `GET /api/dev/state` の応答。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct DevStateResponse {
    pub run: Option<DevRun>,
    /// 最後に確かめた利用状況
    pub limits: Option<ClaudeLimits>,
}

/// 実装を頼める Issue。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DevIssue {
    pub number: u32,
    pub title: String,
    #[serde(default)]
    pub labels: Vec<String>,
    /// claude:working などの状態（無ければ None）
    #[serde(default)]
    pub status: Option<String>,
    /// 候補から外す理由（自分以外が書いた・PR 待ち）。None なら頼める
    #[serde(default)]
    pub excluded: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct DevIssuesResponse {
    pub items: Vec<DevIssue>,
}

/// `POST /api/dev/run` の body。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DevRunRequest {
    pub issues: Vec<u32>,
    /// 終わったら、サーバーが検査してから main にマージし、反映する（既定）
    #[serde(default = "default_true")]
    pub auto_merge: bool,
}

fn default_true() -> bool {
    true
}

/// 連続する空白（改行含む）を 1 つの半角スペースにまとめ、前後を削る。
pub fn normalize_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 選んだ語・文の Web 検索で送る文字数の上限
pub const MAX_WEB_SEARCH_QUERY_CHARS: usize = 200;

/// 選んだ語・文を Web で検索する URL（Google）。空白はまとめ、長い文は先頭だけにする。空なら None。
pub fn web_search_url(text: &str) -> Option<String> {
    let q: String = normalize_whitespace(text)
        .chars()
        .take(MAX_WEB_SEARCH_QUERY_CHARS)
        .collect();
    if q.is_empty() {
        return None;
    }
    Some(format!(
        "https://www.google.com/search?q={}",
        percent_encode_query(q.trim())
    ))
}

/// URL のクエリの値として、英数字と `-_.~` 以外を UTF-8 のバイトごとに %XX にする（空白は +）。
fn percent_encode_query(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// キーボードで貼り付けた（⌘V / Ctrl+V）文字列の扱い。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pasted {
    /// 論文の URL・arXiv ID だけなら、その論文を開く
    Open(String),
    /// それ以外は、本文で選んだときと同じく単語・英文として引く（空白はまとめる）
    Text { text: String, mode: Mode },
}

/// 貼り付けた文字列を、開く論文か、引く単語・英文かに分ける。空白だけなら None。
pub fn classify_paste(raw: &str) -> Option<Pasted> {
    let text = normalize_whitespace(raw);
    if text.is_empty() {
        return None;
    }
    if !text.contains(' ')
        && let Some(url) = paper_url_from_input(&text)
    {
        return Some(Pasted::Open(url));
    }
    let mode = Mode::detect(&text);
    Some(Pasted::Text { text, mode })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_paste_splits_papers_and_text() {
        assert_eq!(classify_paste("  \n "), None);
        assert_eq!(
            classify_paste(" 1706.03762 "),
            Some(Pasted::Open("https://arxiv.org/abs/1706.03762".into()))
        );
        assert_eq!(
            classify_paste("https://arxiv.org/abs/2301.12345v2"),
            Some(Pasted::Open("https://arxiv.org/abs/2301.12345v2".into()))
        );
        assert_eq!(
            classify_paste("attention\n"),
            Some(Pasted::Text {
                text: "attention".into(),
                mode: Mode::Word
            })
        );
        assert_eq!(
            classify_paste("We propose a new\n  architecture."),
            Some(Pasted::Text {
                text: "We propose a new architecture.".into(),
                mode: Mode::Sentence
            })
        );
        // URL を含む英文は論文として開かない
        assert_eq!(
            classify_paste("See https://arxiv.org/abs/1706.03762 for details."),
            Some(Pasted::Text {
                text: "See https://arxiv.org/abs/1706.03762 for details.".into(),
                mode: Mode::Sentence
            })
        );
    }

    #[test]
    fn feature_settings_default_keeps_current_behavior() {
        let s = FeatureSettings::default();
        assert_eq!(s.default_style(Mode::Word), Some(ExplainStyle::Standard));
        assert_eq!(
            s.default_style(Mode::Sentence),
            Some(ExplainStyle::Standard)
        );
        assert_eq!(s.default_style(Mode::Formula), Some(ExplainStyle::Standard));
        assert!(s.allows(Mode::Sentence, ExplainStyle::Academic));
        assert_eq!(
            s.available(Mode::Formula),
            vec![Feature::Formula, Feature::Academic]
        );
    }

    #[test]
    fn feature_settings_priority_and_off() {
        let s = FeatureSettings {
            priority: vec![Feature::Academic, Feature::English, Feature::Formula],
            ..Default::default()
        };
        // 学術が先なら、英文も数式も学術の解説から出す
        assert_eq!(
            s.default_style(Mode::Sentence),
            Some(ExplainStyle::Academic)
        );
        assert_eq!(s.default_style(Mode::Formula), Some(ExplainStyle::Academic));

        let s = FeatureSettings {
            english: false,
            ..Default::default()
        };
        // 英語がオフなら、英文は学術だけ
        assert_eq!(s.default_style(Mode::Word), Some(ExplainStyle::Academic));
        assert!(!s.allows(Mode::Sentence, ExplainStyle::Standard));
        // 数式はそのまま
        assert_eq!(s.default_style(Mode::Formula), Some(ExplainStyle::Standard));

        let s = FeatureSettings {
            formula: false,
            academic: false,
            ..Default::default()
        };
        assert_eq!(s.default_style(Mode::Formula), None);
        assert!(s.available(Mode::Formula).is_empty());
        assert!(!s.allows(Mode::Word, ExplainStyle::Academic));
    }

    #[test]
    fn feature_settings_normalize() {
        let s = FeatureSettings {
            priority: vec![Feature::Formula, Feature::Formula],
            ..Default::default()
        }
        .normalized();
        assert_eq!(
            s.priority,
            vec![Feature::Formula, Feature::English, Feature::Academic]
        );
        // 欄が欠けていても既定で補う
        let s: UserSettings = serde_json::from_str(r#"{"features":{"english":false}}"#).unwrap();
        assert!(!s.features.english && s.features.formula && s.features.academic);
        assert_eq!(s.features.priority, Feature::ALL.to_vec());
        // 知らない機能名は受け付けない
        assert!(
            serde_json::from_str::<UserSettings>(r#"{"features":{"priority":["music"]}}"#).is_err()
        );
    }

    #[test]
    fn paper_open_urls() {
        assert_eq!(
            paper_open_url("2301.12345v2"),
            "https://arxiv.org/abs/2301.12345v2"
        );
        assert_eq!(
            paper_open_url("biorxiv-2024.01.15.575123v1"),
            "https://www.biorxiv.org/content/10.1101/2024.01.15.575123v1"
        );
        assert_eq!(
            paper_open_url("medrxiv-2024.01.15.24301234"),
            "https://www.medrxiv.org/content/10.1101/2024.01.15.24301234"
        );
    }

    #[test]
    fn web_search_url_encodes_and_clips() {
        assert_eq!(
            web_search_url("  NVIDIA\n RTX 4090 ").as_deref(),
            Some("https://www.google.com/search?q=NVIDIA+RTX+4090")
        );
        assert_eq!(
            web_search_url("a&b=c#d?").as_deref(),
            Some("https://www.google.com/search?q=a%26b%3Dc%23d%3F")
        );
        assert_eq!(
            web_search_url("自己").as_deref(),
            Some("https://www.google.com/search?q=%E8%87%AA%E5%B7%B1")
        );
        assert_eq!(web_search_url(" \n "), None);
        let long = "a".repeat(500);
        let url = web_search_url(&long).unwrap();
        assert_eq!(
            url.len(),
            "https://www.google.com/search?q=".len() + MAX_WEB_SEARCH_QUERY_CHARS
        );
    }

    #[test]
    fn version_labels() {
        assert_eq!(
            version_label("0.1.0", "535ee91", "2026-11-24"),
            "0.1.0 (535ee91, 2026-11-24)"
        );
        assert_eq!(version_label("0.1.0", "535ee91", ""), "0.1.0 (535ee91)");
        assert_eq!(
            version_label("0.1.0", "", "2026-11-24"),
            "0.1.0 (コミット不明)"
        );
        assert_eq!(version_label("0.1.0", " ", " "), "0.1.0 (コミット不明)");
        assert!(build_version_label().starts_with(APP_VERSION));
    }

    #[test]
    fn health_without_version_fields() {
        // 古いサーバーの応答（バージョンの項目なし）も読める
        let h: HealthResponse = serde_json::from_str(r#"{"server":true,"llm":null}"#).unwrap();
        assert_eq!(h.version, "");
        assert_eq!(h.git_hash, "");
    }

    #[test]
    fn detect_mode() {
        assert_eq!(Mode::detect("transformer"), Mode::Word);
        assert_eq!(Mode::detect("  attention\n"), Mode::Word);
        assert_eq!(Mode::detect("state-of-the-art"), Mode::Word);
        assert_eq!(Mode::detect("We propose a model."), Mode::Sentence);
        assert_eq!(Mode::detect("large\nlanguage"), Mode::Sentence);
    }

    #[test]
    fn mode_serde() {
        assert_eq!(serde_json::to_string(&Mode::Word).unwrap(), "\"word\"");
        let m: Mode = serde_json::from_str("\"sentence\"").unwrap();
        assert_eq!(m, Mode::Sentence);
        assert_eq!(
            serde_json::to_string(&Mode::Formula).unwrap(),
            "\"formula\""
        );
        assert_eq!(Mode::Formula.as_str(), "formula");
    }

    #[test]
    fn explain_style_defaults_to_standard() {
        // 古い web（style を送らない）からの要求は、これまでどおりの解説にする
        let r: ExplainRequest =
            serde_json::from_str(r#"{"mode":"sentence","text":"We propose X."}"#).unwrap();
        assert_eq!(r.style, ExplainStyle::Standard);
        let r: ExplainRequest =
            serde_json::from_str(r#"{"mode":"word","text":"X","style":"academic"}"#).unwrap();
        assert_eq!(r.style, ExplainStyle::Academic);
        assert_eq!(ExplainStyle::Academic.as_str(), "academic");
    }

    fn feed(p: &mut SseParser, chunks: &[&str]) -> Vec<SseEvent> {
        chunks.iter().flat_map(|c| p.push(c)).collect()
    }

    fn ev(event: &str, data: &str) -> SseEvent {
        SseEvent {
            event: event.into(),
            data: data.into(),
        }
    }

    #[test]
    fn sse_basic_and_split_chunks() {
        let mut p = SseParser::default();
        let got = feed(
            &mut p,
            &[
                "event: tok",
                "en\ndata: こん",
                "にちは\n",
                "\nevent: done\ndata:\n\n",
            ],
        );
        assert_eq!(got, vec![ev("token", "こんにちは"), ev("done", "")]);
    }

    #[test]
    fn sse_multiline_data_comments_crlf() {
        let mut p = SseParser::default();
        let got = feed(
            &mut p,
            &[
                ": keep-alive\r\n\r\n",
                "data: a\r",
                "\ndata: b\r\n\r\n",
                "data:  x\r\r",
            ],
        );
        assert_eq!(got, vec![ev("message", "a\nb"), ev("message", " x")]);
    }

    #[test]
    fn sse_incomplete_event_is_held() {
        let mut p = SseParser::default();
        assert!(p.push("event: token\ndata: a").is_empty());
        assert_eq!(p.push("\n\n"), vec![ev("token", "a")]);
    }

    #[test]
    fn clip() {
        assert_eq!(clip_context("short", "s", 10), "short");
        let ctx = format!("{}TARGET{}", "a".repeat(100), "b".repeat(100));
        let clipped = clip_context(&ctx, "TARGET", 22);
        assert_eq!(clipped.chars().count(), 22);
        assert!(clipped.contains("TARGET"), "{clipped}");
        assert!(clipped.starts_with('…') && clipped.ends_with('…'));
        // 見つからなければ先頭から
        let clipped = clip_context(&"x".repeat(50), "zzz", 10);
        assert!(clipped.starts_with("xxxx") && clipped.ends_with('…'));
        assert_eq!(clipped.chars().count(), 9);
    }

    #[test]
    fn section_removal() {
        let md =
            "## 和訳\n\n訳\n\n## スラッシュリーディング\nA / B\n- A → あ\n\n## 文構造\n- 主語\n";
        assert_eq!(
            without_section(md, SLASH_READING_HEADING),
            "## 和訳\n\n訳\n\n## 文構造\n- 主語\n"
        );
        // 最後の見出しでも消える。無ければそのまま（借用のまま）
        let md2 = "## 和訳\n訳\n## スラッシュリーディング\nA / B";
        assert_eq!(without_section(md2, SLASH_READING_HEADING), "## 和訳\n訳\n");
        assert!(matches!(
            without_section("## 和訳\n訳", SLASH_READING_HEADING),
            std::borrow::Cow::Borrowed(_)
        ));
        // ### の小見出しでは止まらない
        let md3 = "## スラッシュリーディング\nA\n### x\nB\n## 語句\nC";
        assert_eq!(without_section(md3, SLASH_READING_HEADING), "## 語句\nC");
    }

    #[test]
    fn arrows() {
        assert_eq!(plain_arrows("- A $\\rightarrow$ あ"), "- A → あ");
        assert_eq!(plain_arrows("x $\\to$ y $\\Rightarrow$ z"), "x → y ⇒ z");
        assert!(matches!(
            plain_arrows("- A → あ"),
            std::borrow::Cow::Borrowed(_)
        ));
        // 数式そのものは触らない
        assert_eq!(plain_arrows("$x^2$"), "$x^2$");
    }

    #[test]
    fn explain_request_defaults() {
        let r: ExplainRequest = serde_json::from_str(r#"{"mode":"word","text":"x"}"#).unwrap();
        assert_eq!(r.context, "");
        assert!(!r.regenerate);
        assert!(!r.slash);
    }

    #[test]
    fn paper_input() {
        let u = |s: &str| paper_url_from_input(s);
        assert_eq!(
            u(" https://arxiv.org/abs/1706.03762 ").as_deref(),
            Some("https://arxiv.org/abs/1706.03762")
        );
        assert_eq!(
            u("arxiv.org/pdf/1706.03762").as_deref(),
            Some("https://arxiv.org/pdf/1706.03762")
        );
        assert_eq!(
            u("1706.03762").as_deref(),
            Some("https://arxiv.org/abs/1706.03762")
        );
        assert_eq!(
            u("arXiv:2301.12345v2").as_deref(),
            Some("https://arxiv.org/abs/2301.12345v2")
        );
        assert_eq!(
            u("hep-th/9901001").as_deref(),
            Some("https://arxiv.org/abs/hep-th/9901001")
        );
        // キーワードは検索
        assert_eq!(u("attention is all you need"), None);
        assert_eq!(u("transformer"), None);
        assert_eq!(u("1706"), None);
        assert_eq!(u("12345.6789"), None);
        assert_eq!(u("vision/transformer"), None);
    }

    #[test]
    fn normalize() {
        assert_eq!(normalize_whitespace("  a \n\t b  c "), "a b c");
    }

    fn dict(headword: Option<&str>, note: Option<WordNote>) -> DictResponse {
        DictResponse {
            query: "modalities".into(),
            headword: headword.map(str::to_owned),
            meanings: Vec::new(),
            related: Vec::new(),
            note,
            store: None,
        }
    }

    fn note(kana: Option<&str>, meanings: &[&str], ai_checked: bool) -> WordNote {
        WordNote {
            word: "modality".into(),
            kana: kana.map(str::to_owned),
            kana_source: None,
            meanings: meanings.iter().map(|m| m.to_string()).collect(),
            meanings_source: None,
            lookup_count: 1,
            last_looked_at: 0,
            ai_checked,
            dict_summary: None,
        }
    }

    #[test]
    fn wants_ai() {
        // 辞書に無い → 訳を頼む（読みの設定に関係なく）
        assert!(dict(None, None).wants_ai(false));
        assert!(dict(None, Some(note(Some("モダリティ"), &[], false))).wants_ai(false));
        // 辞書にある → 読みが欲しいときだけ
        assert!(!dict(Some("modality"), None).wants_ai(false));
        assert!(dict(Some("modality"), None).wants_ai(true));
        assert!(!dict(Some("modality"), Some(note(Some("モダリティ"), &[], false))).wants_ai(true));
        // 保存した訳がある・問い合わせ済みなら頼まない
        assert!(!dict(None, Some(note(Some("モダリティ"), &["様式"], false))).wants_ai(true));
        assert!(!dict(None, Some(note(None, &[], true))).wants_ai(true));
        // 英字を含まない語は頼まない
        let mut d = dict(None, None);
        d.query = "2024".into();
        assert!(!d.wants_ai(true));
        assert_eq!(dict(None, None).note_word(), "modalities");
        assert_eq!(dict(Some("modality"), None).note_word(), "modality");
    }

    #[test]
    fn store_stats() {
        assert!(!WordStoreStats { count: 0, max: 0 }.near_full());
        assert!(
            !WordStoreStats {
                count: 89,
                max: 100
            }
            .near_full()
        );
        assert!(
            WordStoreStats {
                count: 90,
                max: 100
            }
            .near_full()
        );
    }

    #[test]
    fn user_meanings() {
        assert_eq!(
            split_user_meanings("様式、 様相\n（論文）モダリティ; /"),
            vec!["様式", "様相", "（論文）モダリティ"]
        );
        assert!(split_user_meanings("  \n、").is_empty());
    }

    #[test]
    fn kana_reading() {
        assert!(is_kana_reading("レレヴァント"));
        assert!(is_kana_reading("ステート・オブ・ジ・アート"));
        assert!(!is_kana_reading("relevant"));
        assert!(!is_kana_reading("れればんと"));
        assert!(!is_kana_reading(" "));
    }
}
