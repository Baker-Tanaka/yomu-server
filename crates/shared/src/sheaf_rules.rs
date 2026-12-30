//! Sheaf の下書きの決まり（[`crate::sheaf_body`] の関数の中身）: 変更の一覧・反映・差し戻し・引用の照合・書き出し。

use std::collections::HashSet;

use crate::sheaf_body::{
    DraftChange, DraftPaper, DraftRevision, DraftState, MAX_COLUMN_CHARS, MAX_COLUMNS,
    MAX_CONCLUSION, MAX_HINT_CHARS, MAX_OPEN_POINT_CHARS, MAX_OPEN_POINTS, MAX_QUESTION,
    MAX_QUOTE_CHARS, MAX_REVISIONS, MAX_VALUE_CHARS, QuoteCheck, SheafBody, SheafCell, SheafColumn,
    SheafDraft, cell_change_id, paper_change_id,
};

/// 照らす引用の、いちばん短い長さ（文字と数だけで数える。短いとどこにでも当たるため）
const MIN_QUOTE_LETTERS: usize = 10;

impl DraftState {
    /// AI が書く前に呼ぶ。直しの指示があれば、前の案を残して次の案にする。
    pub fn begin_edit(&mut self, now: i64) {
        if self.revision == 0 {
            self.revision = 1;
        }
        if !self.request.is_empty() {
            self.keep(now);
            self.revision += 1;
            self.request.clear();
        }
        self.ready = false;
        self.updated_at = now;
    }

    /// 前の案に戻す（今の案も残す）。無ければ false。
    pub fn restore(&mut self, revision: u32, now: i64) -> bool {
        let Some(old) = self.history.iter().find(|h| h.revision == revision) else {
            return false;
        };
        let draft = old.draft.clone();
        self.keep(now);
        self.draft = draft;
        self.revision += 1;
        self.request.clear();
        self.ready = true;
        self.updated_at = now;
        true
    }

    /// 今の案を、前の案として残す（古いものから捨てる）。
    fn keep(&mut self, now: i64) {
        self.history.push(DraftRevision {
            revision: self.revision,
            draft: self.draft.clone(),
            request: self.request.clone(),
            at: now,
        });
        let extra = self.history.len().saturating_sub(MAX_REVISIONS);
        self.history.drain(..extra);
    }
}

impl DraftPaper {
    /// 版なしの ID（読めない ID はそのまま）。
    pub fn key(&self) -> String {
        let id = crate::paper_packet::openable_id(&self.paper.id)
            .unwrap_or_else(|| self.paper.id.trim().to_string());
        crate::library::arxiv_base_id(&id)
            .unwrap_or(&id)
            .to_string()
    }
}

/// 今の中身と違う所を並べる（論文・マス・系統図も）。
pub fn changes(now: &SheafBody, draft: &SheafDraft) -> Vec<DraftChange> {
    let mut out = Vec::new();
    let mut push = |id: String, label: &str, before: &str, after: &str| {
        if before != after {
            out.push(DraftChange {
                id,
                label: label.to_string(),
                before: before.to_string(),
                after: after.to_string(),
            });
        }
    };
    if let Some(q) = &draft.question {
        push("question".into(), "知りたいこと", &now.question, q);
    }
    if let Some(c) = &draft.conclusion {
        push("conclusion".into(), "今の結論", &now.conclusion, c);
    }
    if let Some(o) = &draft.open_points {
        push(
            "open_points".into(),
            "未解決の点",
            &now.open_points.join("\n"),
            &o.join("\n"),
        );
    }
    for p in &draft.papers {
        let after = if p.reason.is_empty() {
            &p.paper.title
        } else {
            &p.reason
        };
        push(paper_change_id(&p.key()), &p.paper.title, "", after);
    }
    for c in &draft.cells {
        let before = now
            .cell(&c.paper, &c.column)
            .map_or("", |x| x.value.as_str());
        push(
            cell_change_id(&c.paper, &c.column),
            &c.column,
            before,
            &c.value,
        );
    }
    if let Some(l) = &draft.lineage {
        push("lineage".into(), "系統図", "", &l.title);
    }
    if let Some(g) = &draft.graph {
        push("graph".into(), "論文グラフ", "", &g.name);
    }
    out
}

/// 利用者の手が入っている所を書き換える変更（はじめは反映しない側にする）。
pub fn conflicts(now: &SheafBody, base: &SheafBody, draft: &SheafDraft) -> Vec<String> {
    changes(now, draft)
        .into_iter()
        .map(|c| c.id)
        .filter(|id| match id.as_str() {
            "question" => protected(now, id, &now.question, &base.question),
            "conclusion" => protected(now, id, &now.conclusion, &base.conclusion),
            "open_points" => protected(
                now,
                id,
                &now.open_points.join("\n"),
                &base.open_points.join("\n"),
            ),
            _ => now
                .cells
                .iter()
                .find(|c| cell_change_id(&c.paper, &c.column) == *id)
                .is_some_and(|c| {
                    c.confirmed || !c.by_ai || base.cell(&c.paper, &c.column) != Some(c)
                }),
        })
        .collect()
}

/// 利用者の手が入った欄か（下書きのあとに変わった、または AI の反映ではない中身がある）。
fn protected(now: &SheafBody, id: &str, value: &str, base: &str) -> bool {
    value != base || (!value.is_empty() && !now.ai_written.iter().any(|x| x == id))
}

/// 下書きを反映した中身。`skip` は反映しない変更の印。`papers` は、反映したあとの Sheaf の論文の鍵。
pub fn apply(
    now: &SheafBody,
    draft: &SheafDraft,
    skip: &HashSet<String>,
    papers: &HashSet<String>,
) -> SheafBody {
    let on = |id: &str| !skip.contains(id);
    let mut out = now.clone();
    if let Some(q) = draft.question.as_ref().filter(|_| on("question")) {
        out.question = q.clone();
        mark_ai(&mut out, "question", q != &now.question);
    }
    if let Some(c) = draft.conclusion.as_ref().filter(|_| on("conclusion")) {
        out.conclusion = c.clone();
        mark_ai(&mut out, "conclusion", c != &now.conclusion);
    }
    if let Some(o) = draft.open_points.as_ref().filter(|_| on("open_points")) {
        out.open_points = o.clone();
        mark_ai(&mut out, "open_points", o != &now.open_points);
    }
    for c in &draft.columns {
        if !out.columns.iter().any(|x| x.name == c.name) {
            out.columns.push(c.clone());
        }
    }
    for c in &draft.cells {
        if !on(&cell_change_id(&c.paper, &c.column))
            || !on(&paper_change_id(&c.paper))
            || !papers.contains(&c.paper)
            || !out.columns.iter().any(|x| x.name == c.column)
        {
            continue;
        }
        match out.cells.iter_mut().find(|x| x.is(&c.paper, &c.column)) {
            // 値が同じなら、確認済みの印などを消さない
            Some(x) if x.value == c.value && x.confirmed => {}
            Some(x) => *x = c.clone(),
            None => out.cells.push(c.clone()),
        }
    }
    out
}

fn mark_ai(b: &mut SheafBody, id: &str, changed: bool) {
    if changed && !b.ai_written.iter().any(|x| x == id) {
        b.ai_written.push(id.to_string());
    }
}

/// 欄を戻したら、だれが書いたかの印も戻す。
fn restore_mark(out: &mut SheafBody, before: &SheafBody, id: &str) {
    out.ai_written.retain(|x| x != id);
    out.ai_written
        .extend(before.ai_written.iter().filter(|x| *x == id).cloned());
}

/// 1 回分の反映を戻す。そのあと手を入れた所は残し、残した数を返す。
pub fn revert(before: &SheafBody, after: &SheafBody, now: &SheafBody) -> (SheafBody, usize) {
    let mut kept = 0;
    let mut out = now.clone();
    let mut back = |same: bool, changed: bool| {
        if changed && !same {
            kept += 1;
        }
        changed && same
    };
    if back(
        now.question == after.question,
        before.question != after.question,
    ) {
        out.question = before.question.clone();
        restore_mark(&mut out, before, "question");
    }
    if back(
        now.conclusion == after.conclusion,
        before.conclusion != after.conclusion,
    ) {
        out.conclusion = before.conclusion.clone();
        restore_mark(&mut out, before, "conclusion");
    }
    if back(
        now.open_points == after.open_points,
        before.open_points != after.open_points,
    ) {
        out.open_points = before.open_points.clone();
        restore_mark(&mut out, before, "open_points");
    }
    for a in &after.cells {
        let old = before.cell(&a.paper, &a.column);
        let cur = now.cell(&a.paper, &a.column);
        // 利用者がもう消したマスは、そのままにする
        if old == Some(a) || cur.is_none() || !back(cur == Some(a), true) {
            continue;
        }
        out.cells.retain(|x| !x.is(&a.paper, &a.column));
        out.cells.extend(old.cloned());
    }
    let cells = &out.cells;
    out.columns.retain(|c| {
        let has = |b: &SheafBody| b.columns.iter().any(|x| x.name == c.name);
        // この回で足した列は、マスが残っていなければ消す
        has(before) || !has(after) || cells.iter().any(|x| x.column == c.name)
    });
    (out, kept)
}

fn half_width(c: char) -> char {
    match c {
        '！'..='～' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
        c => c,
    }
}

/// 文字と数だけを、小文字・半角でつなぐ。
fn letters(s: &str) -> String {
    s.chars()
        .map(half_width)
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// 引用が原文にあるか。空白・記号・大文字小文字・ハイフンの違いは見ない。`texts` は順に並んだ段落（無ければ空）。
pub fn check_quote(value: &str, quote: &str, texts: &[&str]) -> QuoteCheck {
    let wanted = letters(quote);
    if wanted.is_empty() {
        return QuoteCheck::NoQuote;
    }
    if texts.is_empty() {
        return QuoteCheck::NoText;
    }
    let all: String = texts.iter().map(|t| letters(t)).collect();
    if wanted.chars().count() < MIN_QUOTE_LETTERS || !all.contains(&wanted) {
        return QuoteCheck::Missing;
    }
    let half = |s: &str| expand_units(&s.chars().map(half_width).collect::<String>());
    if crate::passage::unsupported_numbers(&half(value), &[&half(quote)]).is_empty() {
        QuoteCheck::Matched
    } else {
        QuoteCheck::NumbersDiffer
    }
}

/// 「450万」「4.5 million」「12k」を同じ数の書き方にそろえる。
fn expand_units(s: &str) -> String {
    const UNITS: &[(&str, f64)] = &[
        ("thousand", 1e3),
        ("million", 1e6),
        ("billion", 1e9),
        ("万", 1e4),
        ("億", 1e8),
        ("兆", 1e12),
        ("k", 1e3),
        ("M", 1e6),
    ];
    let chars: Vec<char> = s.replace([',', '，'], "").chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if !chars[i].is_ascii_digit() {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
            i += 1;
        }
        let number: String = chars[start..i].iter().collect();
        let rest: String = chars[i..].iter().take(10).collect();
        let tail = rest.trim_start();
        // 「4.5 Meters」のような語の頭は単位にしない
        let unit = UNITS.iter().find(|(u, _)| {
            tail.strip_prefix(u).is_some_and(|after| {
                !u.is_ascii() || !after.starts_with(|c: char| c.is_ascii_alphabetic())
            })
        });
        match (unit, number.trim_end_matches('.').parse::<f64>()) {
            (Some((u, scale)), Ok(v)) => {
                out.push_str(&format!("{}", (v * scale).round()));
                i += rest.chars().count() - tail.chars().count() + u.chars().count();
            }
            _ => out.push_str(&number),
        }
    }
    out
}

/// 改行を残して整える（長すぎ・制御文字は Err）。
fn clean(s: &str, max: usize, what: &str) -> Result<String, String> {
    let s = s.replace("\r\n", "\n");
    let s = s.trim();
    if s.chars().any(|c| c.is_control() && c != '\n') {
        return Err(format!("{what}に使えない文字があります"));
    }
    if s.chars().count() > max {
        return Err(format!("{what}は {max} 文字までです"));
    }
    Ok(s.to_string())
}

fn clean_line(s: &str, max: usize, what: &str) -> Result<String, String> {
    Ok(crate::normalize_whitespace(&clean(s, max, what)?))
}

/// 長さと数の上限・重なりを確かめて整える。だめなら理由。
pub fn clean_body(b: &SheafBody) -> Result<SheafBody, String> {
    let mut out = SheafBody {
        question: clean(&b.question, MAX_QUESTION, "知りたいこと")?,
        conclusion: clean(&b.conclusion, MAX_CONCLUSION, "結論")?,
        ai_written: b.ai_written.clone(),
        ..Default::default()
    };
    for o in &b.open_points {
        let o = clean_line(o, MAX_OPEN_POINT_CHARS, "未解決の点")?;
        if !o.is_empty() {
            out.open_points.push(o);
        }
    }
    if out.open_points.len() > MAX_OPEN_POINTS {
        return Err(format!("未解決の点は {MAX_OPEN_POINTS} 件までです"));
    }
    for c in &b.columns {
        let name = clean_line(&c.name, MAX_COLUMN_CHARS, "列の名前")?;
        if !name.is_empty() && !out.columns.iter().any(|x| x.name == name) {
            let hint = clean_line(&c.hint, MAX_HINT_CHARS, "列の説明")?;
            out.columns.push(SheafColumn { name, hint });
        }
    }
    if out.columns.len() > MAX_COLUMNS {
        return Err(format!("比較表の列は {MAX_COLUMNS} 個までです"));
    }
    for c in &b.cells {
        let column = crate::normalize_whitespace(&c.column);
        let value = clean(&c.value, MAX_VALUE_CHARS, "表の値")?;
        if value.is_empty() || !out.columns.iter().any(|x| x.name == column) {
            continue;
        }
        let cell = SheafCell {
            quote: clean(&c.quote, MAX_QUOTE_CHARS, "引用")?,
            column,
            value,
            ..c.clone()
        };
        out.cells.retain(|x| !x.is(&cell.paper, &cell.column));
        out.cells.push(cell);
    }
    Ok(out)
}

/// ほかの人・AI に見せる中身。社外秘の論文が 1 つでもあれば、そのマスと、結論・未解決の点を除く。
pub fn public_body(b: &SheafBody, hidden: &HashSet<String>, has_hidden: bool) -> SheafBody {
    let mut out = b.clone();
    out.cells.retain(|c| !hidden.contains(&c.paper));
    if has_hidden {
        // 結論は社外秘の論文から書いたかもしれないので、見せない
        out.conclusion.clear();
        out.open_points.clear();
    }
    out
}

/// 持ち主の書き出し用: 社外秘の論文の題名に印を付け、あれば注意の文を返す。
pub fn mark_confidential(
    papers: &[(String, String)],
    secret: &[String],
) -> (Vec<(String, String)>, Option<String>) {
    let marked: Vec<(String, String)> = papers
        .iter()
        .map(|(k, t)| match secret.contains(k) {
            true => (k.clone(), format!("【社外秘】{t}")),
            false => (k.clone(), t.clone()),
        })
        .collect();
    let any = papers.iter().any(|(k, _)| secret.contains(k));
    let notice = any.then(|| {
        "この資料は社外秘の論文を含みます（題名に【社外秘】を付けています）。社外に出さないでください。"
            .to_string()
    });
    (marked, notice)
}

/// CSV の 1 マス。表計算ソフトが式として実行しないようにする。
fn csv_field(s: &str) -> String {
    let s = if s.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{s}")
    } else {
        s.to_string()
    };
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s
    }
}

/// 比較表の CSV（Excel で開ける。論文は `papers` の順）。
pub fn table_csv(b: &SheafBody, papers: &[(String, String)]) -> String {
    let mut head = vec!["ID".to_string(), "題名".to_string()];
    for c in &b.columns {
        head.push(csv_field(&c.name));
        head.push(csv_field(&format!("{}（確かさ）", c.name)));
        head.push(csv_field(&format!("{}（引用）", c.name)));
    }
    let mut out = format!("\u{feff}{}\r\n", head.join(","));
    for (key, title) in papers {
        let mut row = vec![csv_field(key), csv_field(title)];
        for c in &b.columns {
            row.extend(match b.cell(key, &c.name) {
                Some(x) => [
                    csv_field(&x.value),
                    csv_field(x.mark()),
                    csv_field(&x.quote),
                ],
                None => Default::default(),
            });
        }
        out.push_str(&row.join(","));
        out.push_str("\r\n");
    }
    out
}

/// Markdown の表の 1 マス。
fn md_cell(s: &str) -> String {
    crate::normalize_whitespace(s).replace('|', "\\|")
}

/// 報告（Markdown）。`papers` は（鍵, 題名）、`skipped` は（題名, 理由）、`notices` は日付の下に出す注意。
pub fn report(
    name: &str,
    date: &str,
    b: &SheafBody,
    papers: &[(String, String)],
    skipped: &[(String, String)],
    notices: &[&str],
) -> String {
    let mut out = format!(
        "# {}\n\n作成日: {date}\n",
        crate::normalize_whitespace(name)
    );
    for n in notices {
        out.push_str(&format!("\n> {n}\n"));
    }
    for (title, text) in [("知りたいこと", &b.question), ("結論", &b.conclusion)] {
        if !text.is_empty() {
            out.push_str(&format!("\n## {title}\n\n{text}\n"));
        }
    }
    if !b.open_points.is_empty() {
        out.push_str("\n## 未解決の点\n\n");
        for o in &b.open_points {
            out.push_str(&format!("- {o}\n"));
        }
    }
    out.push_str(&report_table(b, papers));
    if !skipped.is_empty() {
        out.push_str("\n## 見送った論文\n\n| 題名 | 理由 |\n|---|---|\n");
        for (t, r) in skipped {
            out.push_str(&format!("| {} | {} |\n", md_cell(t), md_cell(r)));
        }
    }
    if !papers.is_empty() {
        out.push_str("\n## 文献\n\n");
        for (i, (key, title)) in papers.iter().enumerate() {
            out.push_str(&format!("{}. {}（{key}）\n", i + 1, md_cell(title)));
        }
    }
    out
}

/// 報告の比較表（値のある論文だけ。無ければ空）。
fn report_table(b: &SheafBody, papers: &[(String, String)]) -> String {
    let rows: Vec<&(String, String)> = papers
        .iter()
        .filter(|(k, _)| b.cells.iter().any(|c| &c.paper == k))
        .collect();
    if rows.is_empty() {
        return String::new();
    }
    let mut out = String::from("\n## 比較表\n\n| 論文 |");
    for c in &b.columns {
        out.push_str(&format!(" {} |", md_cell(&c.name)));
    }
    out.push_str(&format!("\n|---|{}\n", "---|".repeat(b.columns.len())));
    for (key, title) in &rows {
        out.push_str(&format!("| {} |", md_cell(title)));
        for c in &b.columns {
            match b.cell(key, &c.name) {
                Some(x) => out.push_str(&format!(" {}（{}） |", md_cell(&x.value), x.mark())),
                None => out.push_str(" — |"),
            }
        }
        out.push('\n');
    }
    let unverified = b
        .cells
        .iter()
        .filter(|c| c.unverified() && rows.iter().any(|r| r.0 == c.paper))
        .count();
    if unverified > 0 {
        out.push_str(&format!(
            "\n**未確認の値が {unverified} 件あります。使う前に原文で確かめてください。**\n"
        ));
    }
    out
}
