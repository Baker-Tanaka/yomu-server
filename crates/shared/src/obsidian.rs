//! Obsidian への書き出し（#123）: Sheaf を、結論のノート・論文ごとのノート・比較表（Bases）のフォルダにする。
//!
//! - Yomu が書くのは、印（[`START`]〜[`END`]）の間と、`yomu_keys` に挙げた属性だけ。ほかは利用者のもので、書き直しても残す
//! - 社外秘の論文は、利用者が選んだときだけ入れる。入れないときは、結論と未解決の点も書かない
//! - 比較表の値は論文のノートの属性になるので、Obsidian の中で並べ替え・絞り込みができる

use std::collections::HashSet;

use crate::sheaf_body::SheafBody;

pub const START: &str = "%% yomu:start ここから下は Yomu が書き直します %%";
pub const END: &str = "%% yomu:end ここから下は自由に書けます %%";
/// Yomu が書いた属性の名前を覚えておく属性
const KEYS: &str = "yomu_keys";
/// どの Sheaf から書いたか
const SHEAF: &str = "yomu_sheaf";
const BASE: &str = "比較表.base";
/// Yomu が書いたままの表に付ける印（Obsidian で直すと、コメントは消える）
const BASE_MARK: &str = "# Yomu が書き直します";
/// ファイル名の長さの上限（バイト。多くのファイルシステムは 255 まで）
const MAX_NAME_BYTES: usize = 180;

/// 書き出す論文。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NotePaper {
    pub key: String,
    pub title: String,
    pub authors: Vec<String>,
    /// 社外秘・極秘
    pub secret: bool,
}

/// 書き出すもの。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Export {
    pub id: i64,
    pub name: String,
    /// 書き出した日（YYYY-MM-DD）
    pub updated: String,
    pub body: SheafBody,
    pub papers: Vec<NotePaper>,
    /// 社外秘の論文も入れる
    pub with_secret: bool,
}

/// ファイル 1 つ（パスは保管庫からの相対。区切りは `/`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteFile {
    pub path: String,
    pub text: String,
}

/// ファイル名に使える形にする（Obsidian のリンクに使えない字も除く）。
pub fn file_name(s: &str) -> String {
    let spaced: String = s
        .chars()
        .map(|c| {
            if c.is_control() || "\\/:*?\"<>|#^[]%".contains(c) {
                ' '
            } else {
                c
            }
        })
        .collect();
    let mut name = String::new();
    for c in crate::normalize_whitespace(&spaced)
        .trim_matches(['.', ' '])
        .chars()
    {
        if name.len() + c.len_utf8() > MAX_NAME_BYTES {
            break;
        }
        name.push(c);
    }
    let name = name.trim_end_matches(['.', ' ']).to_string();
    // Windows で使えない名前
    let stem = name.split('.').next().unwrap_or("").to_uppercase();
    let numbered = |p: &str| {
        stem.strip_prefix(p)
            .is_some_and(|n| n.len() == 1 && n.bytes().all(|b| b.is_ascii_digit()))
    };
    let reserved =
        ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str()) || numbered("COM") || numbered("LPT");
    match (name.is_empty(), reserved) {
        (true, _) => "名前なし".into(),
        (_, true) => format!("{name}_"),
        _ => name,
    }
}

/// YAML の文字列（いつも二重引用符で囲む）。
fn yaml(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// 印の間に入れる文（論文や AI の文で、印そのものが閉じないように）。
fn inner(s: &str) -> String {
    s.replace("%%", "% %")
}

/// 属性・本文から、ノートの全文を作る。
fn note(props: &[(String, String)], body: &str) -> String {
    let keys: Vec<String> = props.iter().map(|p| yaml(&p.0)).collect();
    let mut s = String::from("---\n");
    for (k, v) in props {
        s.push_str(&format!("{}: {v}\n", key(k)));
    }
    s.push_str(&format!("{KEYS}: [{}]\n---\n", keys.join(", ")));
    s.push_str(&format!("{START}\n{}\n{END}\n", inner(body).trim_end()));
    s
}

/// 属性の名前（英数字と `_` だけなら、そのまま）。
fn key(k: &str) -> String {
    if !k.is_empty() && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return k.to_string();
    }
    yaml(k)
}

fn url_of(key: &str) -> Option<String> {
    crate::is_arxiv_id(key).then(|| format!("https://arxiv.org/abs/{key}"))
}

/// Sheaf を、書き出すファイルにする。
pub fn notes(e: &Export) -> Vec<NoteFile> {
    let hidden = !e.with_secret && e.papers.iter().any(|p| p.secret);
    let papers: Vec<&NotePaper> = e
        .papers
        .iter()
        .filter(|p| e.with_secret || !p.secret)
        .collect();
    let name = file_name(&e.name);
    let folder = format!("Yomu/{name}");
    // 同じ名前のノートを作らない（大文字と小文字だけの違いも、同じとみなす）
    let mut used: HashSet<String> = HashSet::from([name.to_lowercase()]);
    let mut names: Vec<String> = Vec::new();
    for p in &papers {
        let base = file_name(&p.title);
        let mut n = base.clone();
        let mut i = 2;
        while !used.insert(n.to_lowercase()) {
            n = format!("{base} {i}");
            i += 1;
        }
        names.push(n);
    }

    let b = &e.body;
    let mut main = format!("# {}\n\n", crate::normalize_whitespace(&e.name));
    if !b.question.is_empty() {
        main.push_str(&format!("## 知りたいこと\n\n{}\n\n", b.question));
    }
    if hidden {
        main.push_str(
            "## 今の結論\n\n社外秘の論文を含むため、結論と未解決の点は書き出していません。\n\n",
        );
    } else {
        if !b.conclusion.is_empty() {
            main.push_str(&format!("## 今の結論\n\n{}\n\n", b.conclusion));
        }
        if !b.open_points.is_empty() {
            main.push_str("## 未解決の点\n\n");
            for o in &b.open_points {
                main.push_str(&format!("- {}\n", crate::normalize_whitespace(o)));
            }
            main.push('\n');
        }
    }
    if !papers.is_empty() {
        main.push_str(&format!("## 比較表\n\n![[{folder}/{BASE}]]\n\n## 論文\n\n"));
        for n in &names {
            main.push_str(&format!("- [[{folder}/論文/{n}|{n}]]\n"));
        }
    }
    let mut out = vec![NoteFile {
        path: format!("{folder}/{name}.md"),
        text: note(
            &[
                (SHEAF.into(), e.id.to_string()),
                ("yomu_updated".into(), e.updated.clone()),
            ],
            &main,
        ),
    }];

    for (p, n) in papers.iter().zip(&names) {
        let mut props = vec![
            (SHEAF.to_string(), e.id.to_string()),
            ("題名".to_string(), yaml(&p.title)),
            (
                "著者".into(),
                format!(
                    "[{}]",
                    p.authors
                        .iter()
                        .map(|a| yaml(a))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            ),
            ("Sheaf".into(), yaml(&format!("[[{folder}/{name}|{name}]]"))),
        ];
        let mut body = String::new();
        if let Some(u) = url_of(&p.key) {
            props.push(("url".into(), yaml(&u)));
            body.push_str(&format!("[原文を開く]({u})\n\n"));
        }
        for c in &b.columns {
            let Some(cell) = b.cell(&p.key, &c.name).filter(|x| !x.value.is_empty()) else {
                continue;
            };
            if !props.iter().any(|x| x.0 == c.name) {
                props.push((c.name.clone(), yaml(&cell.value)));
            }
            body.push_str(&format!(
                "**{}**: {}（{}）\n",
                crate::normalize_whitespace(&c.name),
                crate::normalize_whitespace(&cell.value),
                cell.mark()
            ));
            if !cell.quote.is_empty() {
                body.push_str(&format!("> {}\n", crate::normalize_whitespace(&cell.quote)));
            }
            body.push('\n');
        }
        out.push(NoteFile {
            path: format!("{folder}/論文/{n}.md"),
            text: note(&props, &body),
        });
    }
    if !papers.is_empty() {
        out.push(NoteFile {
            path: format!("{folder}/{BASE}"),
            text: base(&folder, b),
        });
    }
    out
}

/// 比較表の Bases。
fn base(folder: &str, b: &SheafBody) -> String {
    let filter = format!("file.inFolder(\"{folder}/論文\")");
    let mut s = format!(
        "{BASE_MARK}\nfilters:\n  and:\n    - {}\nviews:\n  - type: table\n    name: 比較表\n    order:\n      - file.name\n",
        yaml(&filter)
    );
    for c in &b.columns {
        s.push_str(&format!("      - {}\n", yaml(&format!("note.{}", c.name))));
    }
    s
}

// ───────────── 前に書き出したものへの重ね書き ─────────────

/// 先頭の属性（`---` の間の行）と、残りの本文。属性が無ければ空。
fn split(text: &str) -> (Vec<&str>, &str) {
    let Some(rest) = text.strip_prefix("---\n") else {
        return (Vec::new(), text);
    };
    match rest.split_once("\n---\n") {
        Some((head, body)) => (head.lines().collect(), body),
        None => (Vec::new(), text),
    }
}

/// 属性の行の名前（続きの行・リストの中身なら None）。
fn key_of(line: &str) -> Option<String> {
    if line.starts_with([' ', '-', '#']) || line.is_empty() {
        return None;
    }
    if let Some(rest) = line.strip_prefix('\'') {
        // 一重引用符の中では、'' が引用符 1 つ
        let end = rest.replace("''", "\0\0").find('\'')?;
        return Some(rest[..end].replace("''", "'"));
    }
    if let Some(rest) = line.strip_prefix('"') {
        let mut out = String::new();
        let mut chars = rest.chars();
        while let Some(c) = chars.next() {
            match c {
                '\\' => out.extend(chars.next()),
                '"' => return Some(out),
                c => out.push(c),
            }
        }
        return None;
    }
    line.split_once(':').map(|(k, _)| k.trim().to_string())
}

/// `yomu_keys` に挙げた名前（1 行の書き方でも、1 つずつ改行した書き方でも読む）。
fn owned(lines: &[&str]) -> HashSet<String> {
    let mut out = HashSet::from([KEYS.to_string()]);
    let Some(at) = lines
        .iter()
        .position(|l| key_of(l).as_deref() == Some(KEYS))
    else {
        return out;
    };
    let mut rest = &lines[at][KEYS.len()..];
    while let Some(q) = rest.find('"') {
        let Some(name) = key_of(&rest[q..]) else {
            break;
        };
        rest = &rest[(q + yaml(&name).len()).min(rest.len())..];
        out.insert(name);
    }
    for line in &lines[at + 1..] {
        let Some(item) = line.trim_start().strip_prefix("- ") else {
            break;
        };
        let item = item.trim();
        let quoted = item.starts_with(['"', '\'']);
        out.extend(if quoted {
            key_of(item)
        } else {
            Some(item.to_string())
        });
    }
    out
}

/// 比較表のファイルに重ねる。利用者が Obsidian で直したもの（印のコメントが消えている）は触らない。
pub fn merge_base(old: &str, new: &str) -> Option<String> {
    (old.trim().is_empty() || old.starts_with(BASE_MARK)).then(|| new.to_string())
}

/// どの Sheaf から書いたノートか。
fn sheaf_of<'a>(lines: &[&'a str]) -> Option<&'a str> {
    let line = lines.iter().find(|l| key_of(l).as_deref() == Some(SHEAF))?;
    line.split_once(':').map(|(_, v)| v.trim())
}

/// 前のファイルに、新しい内容を重ねる。Yomu が書いた所だけを替え、ほかは残す。
/// Yomu が書いたものでないか、同じ名前の別の Sheaf のものなら None（触らない）。
pub fn merge(old: &str, new: &str) -> Option<String> {
    if old.trim().is_empty() {
        return Some(new.to_string());
    }
    let old = old.replace("\r\n", "\n");
    let (old_head, old_body) = split(&old);
    let (new_head, new_body) = split(new);
    if let (Some(a), Some(b)) = (sheaf_of(&old_head), sheaf_of(&new_head))
        && a != b
    {
        return None;
    }
    let from = old_body.find(START)?;
    let to = old_body[from..].find(END)? + from + END.len();
    let block = new_body.trim_end();
    let ours = owned(&old_head);
    let mut head: Vec<&str> = new_head.clone();
    let fresh: HashSet<String> = new_head.iter().filter_map(|l| key_of(l)).collect();
    // 利用者が足した属性は、続きの行（リスト）ごと残す
    let mut keep = false;
    for line in &old_head {
        if let Some(k) = key_of(line) {
            keep = !ours.contains(&k) && !fresh.contains(&k);
        }
        if keep {
            head.push(line);
        }
    }
    Some(format!(
        "---\n{}\n---\n{}{block}{}",
        head.join("\n"),
        &old_body[..from],
        &old_body[to..]
    ))
}

// ───────────── ZIP（フォルダに直接書けないブラウザー向け） ─────────────

fn crc32(data: &[u8]) -> u32 {
    let mut c = !0u32;
    for b in data {
        c ^= u32::from(*b);
        for _ in 0..8 {
            c = if c & 1 == 1 {
                (c >> 1) ^ 0xedb8_8320
            } else {
                c >> 1
            };
        }
    }
    !c
}

/// 圧縮しない ZIP（ファイル名は UTF-8）。
pub fn zip_of(files: &[NoteFile]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut directory = Vec::new();
    // 1980-01-01（ZIP の日付のはじまり）
    const DATE: u16 = 0x21;
    for f in files {
        let (name, data) = (f.path.as_bytes(), f.text.as_bytes());
        let at = out.len() as u32;
        let mut common = Vec::new();
        for v in [20u16, 0x0800, 0, 0, DATE] {
            common.extend(v.to_le_bytes());
        }
        for v in [crc32(data), data.len() as u32, data.len() as u32] {
            common.extend(v.to_le_bytes());
        }
        common.extend((name.len() as u16).to_le_bytes());
        common.extend(0u16.to_le_bytes());
        out.extend(b"PK\x03\x04");
        out.extend(&common);
        out.extend(name);
        out.extend(data);
        directory.extend(b"PK\x01\x02");
        directory.extend(20u16.to_le_bytes());
        directory.extend(&common);
        // コメントの長さ・ディスク番号・属性
        directory.extend([0u8; 10]);
        directory.extend(at.to_le_bytes());
        directory.extend(name);
    }
    let (count, size, start) = (files.len() as u16, directory.len() as u32, out.len() as u32);
    out.extend(directory);
    out.extend(b"PK\x05\x06");
    out.extend([0u8; 4]);
    out.extend(count.to_le_bytes());
    out.extend(count.to_le_bytes());
    out.extend(size.to_le_bytes());
    out.extend(start.to_le_bytes());
    out.extend([0u8; 2]);
    out
}

#[cfg(test)]
#[path = "obsidian_tests.rs"]
mod tests;
