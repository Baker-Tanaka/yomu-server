//! 論文ツリー・読み進めた道すじを 1 枚の画像（PNG）にする・選んだ論文の枝だけを目立たせるための、
//! 行の組み立て（#78）。描くのは画面側（Canvas 2D）。

use std::collections::HashSet;

use crate::library::{LibraryNode, descendants, tree_order};
use crate::trail::Trail;

/// 画像の 1 行（1 論文）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// 字下げの段
    pub depth: usize,
    /// 行頭の印（○ ● ↳ 📎 など。論文ツリーは空）
    pub mark: &'static str,
    /// 題名（長すぎるものは切って … を付ける）
    pub title: String,
    /// 下に小さく出す補足（arXiv ID など）
    pub note: String,
    /// 選んだ論文・いま読んでいる論文（強調する）
    pub strong: bool,
    /// 選んだ論文の枝の外（薄くする）
    pub dimmed: bool,
}

/// 画像の 1 行の題名の上限（文字数）
pub const TITLE_CHARS: usize = 60;

/// `id` の枝（自分・祖先・子孫）。選んだ論文以外を薄くするときに、薄くしない論文の集まり。
pub fn branch_of(nodes: &[LibraryNode], id: &str) -> HashSet<String> {
    let mut out = descendants(nodes, id);
    // 祖先を親へたどる（輪になっていても止まるよう、見た論文は数えない）
    let mut cur = id.to_string();
    while let Some(parent) = nodes
        .iter()
        .find(|n| n.paper_id == cur)
        .and_then(|n| n.parent_id.clone())
    {
        if !out.insert(parent.clone()) {
            break;
        }
        cur = parent;
    }
    out
}

/// 論文ツリーの行。`focus` があれば、その枝の外の論文を薄くする。
pub fn library_lines(nodes: &[LibraryNode], focus: Option<&str>) -> Vec<Line> {
    // ツリーに無い論文を選んでいた（外した後など）なら、選んでいないのと同じ
    let focus = focus.filter(|f| nodes.iter().any(|n| n.paper_id == *f));
    let branch = focus.map(|f| branch_of(nodes, f));
    tree_order(nodes)
        .into_iter()
        .map(|(i, depth)| {
            let n = &nodes[i];
            Line {
                depth,
                mark: "",
                title: clip_title(&n.title, TITLE_CHARS),
                note: format!("arXiv:{}", n.paper_id),
                strong: focus == Some(n.paper_id.as_str()),
                dimmed: branch.as_ref().is_some_and(|b| !b.contains(&n.paper_id)),
            }
        })
        .collect()
}

/// 読み進めた道すじの行（いま読んでいる論文を強調する）。
pub fn trail_lines(trail: &Trail) -> Vec<Line> {
    let current = trail.current();
    trail
        .order()
        .into_iter()
        .map(|(i, depth)| {
            let n = &trail.nodes()[i];
            let mark = if Some(i) == current {
                "●"
            } else if n.via_citation {
                "📎"
            } else if n.parent.is_some() {
                "↳"
            } else {
                "○"
            };
            Line {
                depth,
                mark,
                title: clip_title(&n.title, TITLE_CHARS),
                note: n.id.clone(),
                strong: Some(i) == current,
                dimmed: false,
            }
        })
        .collect()
}

/// 題名を `max` 文字までにする（前後の空白を除き、超えたら … を付ける）。
pub fn clip_title(title: &str, max: usize) -> String {
    let t = title.trim();
    if t.chars().count() <= max {
        return t.to_string();
    }
    let mut out: String = t.chars().take(max).collect();
    out.push('…');
    out
}

/// 保存するファイル名（`kind` は "paper-tree" など、`ymd` は "2026-12-14"）。
pub fn file_name(kind: &str, ymd: &str) -> String {
    format!("{kind}-{ymd}.png")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str, parent: Option<&str>, at: i64) -> LibraryNode {
        LibraryNode {
            paper_id: id.into(),
            parent_id: parent.map(Into::into),
            title: format!("Title {id}"),
            authors: vec![],
            summary: String::new(),
            added_at: at,
        }
    }

    /// a ─ b ─ c / a ─ e / d
    fn sample() -> Vec<LibraryNode> {
        vec![
            node("a", None, 1),
            node("b", Some("a"), 2),
            node("c", Some("b"), 3),
            node("d", None, 4),
            node("e", Some("a"), 5),
        ]
    }

    #[test]
    fn branch_of_contains_self_ancestors_and_descendants_only() {
        let b = branch_of(&sample(), "b");
        let want: HashSet<String> = ["a", "b", "c"].iter().map(|s| s.to_string()).collect();
        assert_eq!(b, want, "兄弟の e と別の木の d は入らない");
    }

    #[test]
    fn branch_of_survives_a_cycle() {
        let nodes = vec![node("x", Some("y"), 1), node("y", Some("x"), 2)];
        let b = branch_of(&nodes, "x");
        assert!(b.contains("x") && b.contains("y"));
    }

    #[test]
    fn branch_of_unknown_id_is_just_itself() {
        let b = branch_of(&sample(), "zz");
        assert_eq!(b.len(), 1);
    }

    #[test]
    fn library_lines_without_focus_dims_nothing() {
        let lines = library_lines(&sample(), None);
        let order: Vec<(&str, usize)> = lines.iter().map(|l| (l.note.as_str(), l.depth)).collect();
        assert_eq!(
            order,
            vec![
                ("arXiv:a", 0),
                ("arXiv:b", 1),
                ("arXiv:c", 2),
                ("arXiv:e", 1),
                ("arXiv:d", 0)
            ]
        );
        assert!(lines.iter().all(|l| !l.dimmed && !l.strong));
        assert_eq!(lines[0].title, "Title a");
    }

    #[test]
    fn library_lines_with_focus_dims_outside_the_branch() {
        let lines = library_lines(&sample(), Some("b"));
        let dimmed: Vec<&str> = lines
            .iter()
            .filter(|l| l.dimmed)
            .map(|l| l.note.as_str())
            .collect();
        assert_eq!(dimmed, vec!["arXiv:e", "arXiv:d"]);
        let strong: Vec<&str> = lines
            .iter()
            .filter(|l| l.strong)
            .map(|l| l.note.as_str())
            .collect();
        assert_eq!(strong, vec!["arXiv:b"]);
    }

    #[test]
    fn library_lines_with_stale_focus_dims_nothing() {
        // 選んでいた論文をツリーから外した後
        let lines = library_lines(&sample(), Some("gone"));
        assert!(lines.iter().all(|l| !l.dimmed && !l.strong));
    }

    #[test]
    fn trail_lines_marks_current_and_citation_branches() {
        let mut t = Trail::default();
        t.arrive("1", "Root", false);
        t.arrive("2", "Cited", true);
        t.back();
        t.arrive("1", "Root", false);
        let lines = trail_lines(&t);
        assert_eq!(lines.len(), 2);
        assert_eq!(
            (lines[0].mark, lines[0].depth, lines[0].strong),
            ("●", 0, true)
        );
        assert_eq!(
            (lines[1].mark, lines[1].depth, lines[1].strong),
            ("📎", 1, false)
        );
        assert!(lines.iter().all(|l| !l.dimmed));
    }

    #[test]
    fn clip_title_counts_chars_not_bytes() {
        assert_eq!(clip_title("あいうえお", 3), "あいう…");
        assert_eq!(clip_title("abc", 3), "abc");
        assert_eq!(clip_title("  spaced  ", 10), "spaced");
    }

    #[test]
    fn file_name_is_safe_and_dated() {
        assert_eq!(
            file_name("paper-tree", "2026-12-14"),
            "paper-tree-2026-12-14.png"
        );
    }
}
