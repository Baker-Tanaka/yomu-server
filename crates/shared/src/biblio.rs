//! 書誌（題名・著者・掲載誌・年・DOI・文書番号）と、BibTeX・RIS の読み書き。
//! Zotero・Mendeley・EndNote との受け渡しと、PDF・社内報告・特許の管理に使う。

use serde::{Deserialize, Serialize};

/// 1 回に読み込める件数の上限
pub const MAX_REFERENCES: usize = 500;

/// 文書の種類。
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum BiblioKind {
    /// 学術誌・会議の論文
    #[default]
    Article,
    /// プレプリント
    Preprint,
    /// 特許
    Patent,
    /// 社内の技術報告など
    Report,
}

impl BiblioKind {
    pub const ALL: [Self; 4] = [Self::Article, Self::Preprint, Self::Patent, Self::Report];

    pub fn label(self) -> &'static str {
        match self {
            Self::Article => "論文",
            Self::Preprint => "プレプリント",
            Self::Patent => "特許",
            Self::Report => "技術報告",
        }
    }
}

/// 書誌。分からない項目は空。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Biblio {
    pub kind: BiblioKind,
    pub title: String,
    pub authors: Vec<String>,
    /// 掲載誌・会議・発行元（技術報告は部署など）
    pub venue: String,
    /// 発行年（4 桁）
    pub year: String,
    pub volume: String,
    pub issue: String,
    pub pages: String,
    pub doi: String,
    /// 特許番号・報告書の番号
    pub number: String,
    pub url: String,
}

impl Biblio {
    /// 文字を整える（空白をまとめ、長さを切り、DOI・年・URL の形を確かめる）。
    pub fn cleaned(self) -> Self {
        let c = |s: &str, max: usize| -> String {
            crate::normalize_whitespace(s)
                .chars()
                .filter(|c| !c.is_control())
                .take(max)
                .collect()
        };
        let year = c(&self.year, 4);
        let url = c(&self.url, 1000);
        Self {
            kind: self.kind,
            title: c(&self.title, 500),
            authors: self
                .authors
                .iter()
                .map(|a| c(a, 200))
                .filter(|a| !a.is_empty())
                .take(100)
                .collect(),
            venue: c(&self.venue, 300),
            year: if year.len() == 4 && year.bytes().all(|b| b.is_ascii_digit()) {
                year
            } else {
                String::new()
            },
            volume: c(&self.volume, 50),
            issue: c(&self.issue, 50),
            pages: c(&self.pages, 50),
            doi: clean_doi(&self.doi).unwrap_or_default(),
            number: c(&self.number, 100),
            url: if url.starts_with("https://") || url.starts_with("http://") {
                url
            } else {
                String::new()
            },
        }
    }
}

/// 入力（DOI・doi.org の URL・`doi:…`）が DOI ならその形にそろえる（小文字）。
pub fn clean_doi(input: &str) -> Option<String> {
    let s = input.trim();
    let lower = s.to_ascii_lowercase();
    let rest = [
        "https://doi.org/",
        "http://doi.org/",
        "https://dx.doi.org/",
        "http://dx.doi.org/",
        "doi.org/",
        "doi:",
    ]
    .iter()
    .find_map(|p| lower.strip_prefix(p))
    .unwrap_or(&lower)
    .trim();
    is_doi(rest).then(|| rest.to_string())
}

/// `10.<4〜9 桁>/<後半>` の形か（空白・制御文字・HTML の記号は入れない）。
fn is_doi(s: &str) -> bool {
    let Some((prefix, suffix)) = s.strip_prefix("10.").and_then(|r| r.split_once('/')) else {
        return false;
    };
    let registrant = prefix.split('.').next().unwrap_or("");
    (4..=9).contains(&registrant.len())
        && prefix.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        && !suffix.is_empty()
        && s.len() <= 200
        && s.chars()
            .all(|c| c.is_ascii_graphic() && !matches!(c, '<' | '>' | '"' | '\\' | '`' | '{' | '}'))
}

/// 文章（PDF の 1 ページ目など）から最初の DOI を探す。
pub fn find_doi(text: &str) -> Option<String> {
    for (i, _) in text.match_indices("10.") {
        // 「110.1」のような数の途中は見ない
        if text[..i].ends_with(|c: char| c.is_ascii_digit() || c == '.') {
            continue;
        }
        let end = text[i..]
            .find(|c: char| c.is_whitespace() || !c.is_ascii())
            .map_or(text.len(), |n| i + n);
        let word = text[i..end].trim_end_matches(['.', ',', ';', ')', ']', ':']);
        if let Some(d) = clean_doi(word) {
            return Some(d);
        }
    }
    None
}

/// `GET /api/doi?doi=`
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DoiQuery {
    pub doi: String,
}

/// DOI で引いた論文。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct DoiInfo {
    pub biblio: Biblio,
    #[serde(default)]
    pub summary: String,
    /// この画面で開ける論文の ID（arXiv 版があるなど。無ければ空）
    #[serde(default)]
    pub paper_id: String,
    /// 無料で読める版の URL（無ければ空）
    #[serde(default)]
    pub oa_url: String,
    /// 無料で読める版の PDF を、サーバーが取り込めるか（許可したサイトだけ）
    #[serde(default)]
    pub importable: bool,
}

/// `PUT /api/biblio` の body。鍵はタグと同じ。題名が空なら消す。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BiblioPut {
    pub key: String,
    pub biblio: Biblio,
}

/// 読み込みの結果。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReferencesResult {
    /// マイライブラリに登録した件数
    pub added: usize,
    /// 開ける場所（arXiv の ID・DOI・URL）が無く、登録しなかったものの題名
    pub skipped: Vec<String>,
}

// ───────────── 書き出し ─────────────

fn tex_escape(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '&' | '%' | '$' | '#' | '_' => {
                out.push('\\');
                out.push(c);
            }
            '{' | '}' | '\\' => {}
            _ => out.push(c),
        }
    }
    out
}

/// 引用キー（姓 + 年 + 題名の最初の語。英数字が無ければ `item`）。
fn cite_key(b: &Biblio) -> String {
    let alnum = |s: &str| -> String {
        s.chars()
            .filter(char::is_ascii_alphanumeric)
            .collect::<String>()
            .to_ascii_lowercase()
    };
    let family = b.authors.first().map_or("", |a| match a.split_once(',') {
        Some((f, _)) => f,
        None => a.rsplit(' ').next().unwrap_or(""),
    });
    let word = b
        .title
        .split_whitespace()
        .map(alnum)
        .find(|w| w.len() > 3)
        .unwrap_or_default();
    let key = format!("{}{}{}", alnum(family), b.year, word);
    if key.is_empty() { "item".into() } else { key }
}

/// BibTeX にする（引用キーが重なったら a, b… を付ける）。
pub fn to_bibtex(items: &[Biblio]) -> String {
    let mut used: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut out = String::new();
    for b in items {
        let base = cite_key(b);
        let n = used.entry(base.clone()).or_insert(0);
        *n += 1;
        let key = if *n == 1 { base } else { format!("{base}-{n}") };
        let (entry, venue) = match b.kind {
            BiblioKind::Article => ("article", "journal"),
            BiblioKind::Preprint => ("misc", "howpublished"),
            BiblioKind::Patent => ("misc", "howpublished"),
            BiblioKind::Report => ("techreport", "institution"),
        };
        let authors = b.authors.join(" and ");
        let pages = b.pages.replace('-', "--");
        out.push_str(&format!("@{entry}{{{key},\n"));
        for (name, value) in [
            ("title", b.title.as_str()),
            ("author", &authors),
            (venue, &b.venue),
            ("year", &b.year),
            ("volume", &b.volume),
            (
                "number",
                if b.number.is_empty() {
                    &b.issue
                } else {
                    &b.number
                },
            ),
            ("pages", &pages),
        ] {
            if !value.is_empty() {
                out.push_str(&format!("  {name} = {{{}}},\n", tex_escape(value)));
            }
        }
        // DOI と URL は記号を変えると壊れるので、そのまま入れる
        for (name, value) in [("doi", &b.doi), ("url", &b.url)] {
            if !value.is_empty() {
                out.push_str(&format!("  {name} = {{{value}}},\n"));
            }
        }
        out.push_str("}\n\n");
    }
    out
}

/// RIS にする。
pub fn to_ris(items: &[Biblio]) -> String {
    let mut out = String::new();
    let mut line = |tag: &str, v: &str| {
        if !v.is_empty() || tag == "ER" {
            out.push_str(&format!("{tag}  - {v}\r\n"));
        }
    };
    for b in items {
        line(
            "TY",
            match b.kind {
                BiblioKind::Article => "JOUR",
                BiblioKind::Preprint => "UNPB",
                BiblioKind::Patent => "PAT",
                BiblioKind::Report => "RPRT",
            },
        );
        line("TI", &b.title);
        for a in &b.authors {
            line("AU", a);
        }
        line(
            if b.kind == BiblioKind::Article {
                "JO"
            } else {
                "PB"
            },
            &b.venue,
        );
        line("PY", &b.year);
        line("VL", &b.volume);
        line(
            "IS",
            if b.number.is_empty() {
                &b.issue
            } else {
                &b.number
            },
        );
        let (start, end) = b.pages.split_once('-').unwrap_or((&b.pages, ""));
        line("SP", start.trim());
        line("EP", end.trim_matches(['-', ' ']));
        line("DO", &b.doi);
        line("UR", &b.url);
        line("ER", "");
    }
    out
}

// ───────────── 読み込み ─────────────

/// BibTeX か RIS（中身で見分ける）から書誌を読む。
pub fn parse_references(text: &str) -> Result<Vec<Biblio>, String> {
    let text = text.trim_start_matches('\u{feff}');
    let items = if text.lines().any(|l| l.starts_with("TY  -")) {
        parse_ris(text)
    } else if text.contains('@') {
        parse_bibtex(text)
    } else {
        return Err("BibTeX か RIS のファイルを選んでください".into());
    };
    if items.is_empty() {
        return Err("書誌が見つかりませんでした".into());
    }
    if items.len() > MAX_REFERENCES {
        return Err(format!("一度に読み込めるのは {MAX_REFERENCES} 件までです"));
    }
    Ok(items)
}

fn parse_ris(text: &str) -> Vec<Biblio> {
    let mut out = Vec::new();
    let mut cur: Option<Biblio> = None;
    let mut end_page = String::new();
    for l in text.lines() {
        let Some((tag, value)) = l.split_once("  -") else {
            continue;
        };
        let value = value.trim();
        if tag == "TY" {
            cur = Some(Biblio {
                kind: match value {
                    "PAT" => BiblioKind::Patent,
                    "RPRT" => BiblioKind::Report,
                    "UNPB" => BiblioKind::Preprint,
                    _ => BiblioKind::Article,
                },
                ..Default::default()
            });
            end_page.clear();
            continue;
        }
        let Some(b) = cur.as_mut() else { continue };
        match tag {
            "TI" | "T1" => b.title = value.into(),
            "AU" | "A1" => b.authors.push(value.into()),
            "JO" | "JF" | "T2" | "PB" if b.venue.is_empty() => b.venue = value.into(),
            "PY" | "Y1" | "DA" if b.year.is_empty() => b.year = value.chars().take(4).collect(),
            "VL" => b.volume = value.into(),
            "IS" => b.issue = value.into(),
            "SP" => b.pages = value.into(),
            "EP" => end_page = value.into(),
            "DO" => b.doi = value.into(),
            "UR" if b.url.is_empty() => b.url = value.into(),
            "ER" => {
                if let Some(mut b) = cur.take() {
                    if !end_page.is_empty() {
                        b.pages = format!("{}-{end_page}", b.pages);
                    }
                    push_valid(&mut out, b);
                }
            }
            _ => {}
        }
    }
    out
}

fn push_valid(out: &mut Vec<Biblio>, b: Biblio) {
    let b = b.cleaned();
    if !b.title.is_empty() {
        out.push(b);
    }
}

fn parse_bibtex(text: &str) -> Vec<Biblio> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find('@') {
        rest = &rest[at + 1..];
        let Some(open) = rest.find('{') else { break };
        let entry = rest[..open].trim().to_ascii_lowercase();
        let Some(len) = balanced(&rest[open..]) else {
            continue;
        };
        let body = &rest[open + 1..open + len - 1];
        rest = &rest[open + len..];
        if matches!(entry.as_str(), "comment" | "string" | "preamble") {
            continue;
        }
        // 最初の「,」までは引用キー
        let Some((_, fields)) = body.split_once(',') else {
            continue;
        };
        push_valid(&mut out, bibtex_entry(&entry, &bibtex_fields(fields)));
    }
    out
}

/// `{` で始まる文字列の、対になる `}` までの長さ。
fn balanced(s: &str) -> Option<usize> {
    let mut depth = 0i32;
    let mut escaped = false;
    for (i, c) in s.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            _ => {}
        }
    }
    None
}

/// `名前 = {値}, …`（値は `{}`・`""`・裸の語）。
fn bibtex_fields(mut s: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    while let Some((name, after)) = s.split_once('=') {
        let name = name
            .trim_matches([',', ' ', '\n', '\r', '\t'])
            .to_ascii_lowercase();
        let after = after.trim_start();
        let (value, used) = if after.starts_with('{') {
            let Some(n) = balanced(after) else { break };
            (&after[1..n - 1], n)
        } else if let Some(q) = after.strip_prefix('"') {
            let Some(n) = q.find('"') else { break };
            (&q[..n], n + 2)
        } else {
            let n = after.find([',', '\n']).unwrap_or(after.len());
            (after[..n].trim(), n)
        };
        let clean: String = value
            .replace("\\&", "&")
            .replace("\\_", "_")
            .replace("\\%", "%")
            .replace("--", "-")
            .chars()
            .filter(|c| !matches!(c, '{' | '}'))
            .collect();
        out.push((name, clean));
        s = &after[used..];
    }
    out
}

fn bibtex_entry(entry: &str, fields: &[(String, String)]) -> Biblio {
    let get = |names: &[&str]| -> String {
        names
            .iter()
            .find_map(|n| fields.iter().find(|(k, _)| k == n))
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    };
    let eprint = get(&["eprint"]);
    let url = match (get(&["url"]), crate::is_arxiv_id(&eprint)) {
        (_, true) => format!("https://arxiv.org/abs/{eprint}"),
        (u, false) => u,
    };
    let authors = crate::normalize_whitespace(&get(&["author"]));
    Biblio {
        kind: match entry {
            "techreport" | "report" => BiblioKind::Report,
            "patent" => BiblioKind::Patent,
            "misc" | "unpublished" | "online" => BiblioKind::Preprint,
            _ => BiblioKind::Article,
        },
        title: get(&["title"]),
        authors: authors
            .split(" and ")
            .map(str::to_string)
            .filter(|a| !a.trim().is_empty())
            .collect(),
        venue: get(&[
            "journal",
            "journaltitle",
            "booktitle",
            "institution",
            "publisher",
        ]),
        year: {
            let y = get(&["year", "date"]);
            y.chars().take(4).collect()
        },
        volume: get(&["volume"]),
        issue: get(&["number"]),
        pages: get(&["pages"]),
        doi: get(&["doi"]),
        number: String::new(),
        url,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Biblio {
        Biblio {
            title: "Deep learning & {batteries}".into(),
            authors: vec!["Yann LeCun".into(), "Hinton, Geoffrey".into()],
            venue: "Nature".into(),
            year: "2015".into(),
            volume: "521".into(),
            issue: "7553".into(),
            pages: "436-444".into(),
            doi: "10.1038/nature14539".into(),
            ..Default::default()
        }
    }

    #[test]
    fn recognizes_dois_only() {
        for s in [
            "10.1038/nature14539",
            "https://doi.org/10.1038/NATURE14539",
            "doi: 10.1038/nature14539",
        ] {
            assert_eq!(clean_doi(s).as_deref(), Some("10.1038/nature14539"), "{s}");
        }
        for s in [
            "10.1/x",
            "1706.03762",
            "10.1038/",
            "10.1038/a b",
            "10.1038/<x>",
            "batteries",
        ] {
            assert_eq!(clean_doi(s), None, "{s}");
        }
        assert_eq!(
            find_doi("Vol. 110.1/3, https://doi.org/10.14888/jjfpss.55.6_258. All").as_deref(),
            Some("10.14888/jjfpss.55.6_258")
        );
    }

    #[test]
    fn bibtex_round_trips() {
        let tex = to_bibtex(&[sample(), sample()]);
        assert!(tex.contains("@article{lecun2015deep,"));
        assert!(tex.contains("@article{lecun2015deep-2,"));
        let back = parse_references(&tex).unwrap();
        assert_eq!(back.len(), 2);
        assert_eq!(back[0].title, "Deep learning & batteries");
        assert_eq!(back[0].authors.len(), 2);
        assert_eq!(back[0].pages, "436-444");
        assert_eq!(back[0].doi, "10.1038/nature14539");
    }

    #[test]
    fn ris_round_trips() {
        let mut b = sample();
        b.title = "全固体電池".into();
        let back = parse_references(&to_ris(&[b.clone()])).unwrap();
        assert_eq!(back, vec![b]);
    }

    #[test]
    fn reads_bibtex_written_by_other_tools() {
        let t = "@comment{x}\n@misc{a,\n title = \"{BERT}: Pre-training\",\n year = 2018,\n eprint={1810.04805}, archivePrefix = {arXiv}\n}\n@article{broken, title={x";
        let r = parse_references(t).unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].title, "BERT: Pre-training");
        assert_eq!(r[0].year, "2018");
        assert_eq!(r[0].url, "https://arxiv.org/abs/1810.04805");
        assert!(parse_references("ただの文章").is_err());
    }

    #[test]
    fn cleaning_drops_unsafe_values() {
        let b = Biblio {
            title: "a\n b".into(),
            year: "平成1".into(),
            url: "javascript:alert(1)".into(),
            doi: "x".into(),
            ..Default::default()
        }
        .cleaned();
        assert_eq!((b.title.as_str(), b.year.as_str()), ("a b", ""));
        assert!(b.url.is_empty() && b.doi.is_empty());
    }
}
