//! 抄読会: グループのメンバーが、論文の場所にコメントを付けて話し合う。議論は Markdown にして持ち出せる。

use serde::{Deserialize, Serialize};

pub const MAX_COMMENT_CHARS: usize = 2_000;
pub const MAX_QUOTE_CHARS: usize = 300;
/// 1 つの論文に付けられるコメントの数（グループごと）
pub const MAX_COMMENTS: i64 = 1_000;

/// コメント 1 つ。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Comment {
    pub id: i64,
    /// 返信先（0 なら始まり）
    #[serde(default)]
    pub parent_id: i64,
    pub author: String,
    /// 本文の場所（HTML は段落、PDF はページ）
    pub loc: u32,
    #[serde(default)]
    pub quote: String,
    pub body: String,
    pub created_at: i64,
    #[serde(default)]
    pub can_delete: bool,
}

/// `POST /api/groups/{id}/comments` の body。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct CommentPut {
    pub key: String,
    pub title: String,
    pub loc: u32,
    #[serde(default)]
    pub quote: String,
    pub body: String,
    #[serde(default)]
    pub parent_id: i64,
}

/// `GET /api/groups/{id}/comments?key=` の応答（始まりは場所の順、返信は古い順）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct CommentsResponse {
    pub comments: Vec<Comment>,
}

/// グループで話し合っている論文。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Discussion {
    pub key: String,
    pub title: String,
    pub count: i64,
    pub last_at: i64,
}

/// 話の始まりと、その返信に分ける（返信先が消えたものは始まりとして出す）。
pub fn threads(comments: &[Comment]) -> Vec<(&Comment, Vec<&Comment>)> {
    let is_root = |c: &Comment| c.parent_id == 0 || !comments.iter().any(|x| x.id == c.parent_id);
    let mut roots: Vec<&Comment> = comments.iter().filter(|c| is_root(c)).collect();
    roots.sort_by_key(|c| (c.loc, c.created_at, c.id));
    roots
        .into_iter()
        .map(|r| {
            let mut replies: Vec<&Comment> = comments
                .iter()
                .filter(|c| c.parent_id == r.id && !is_root(c))
                .collect();
            replies.sort_by_key(|c| (c.created_at, c.id));
            (r, replies)
        })
        .collect()
}

/// 議論を Markdown にする（議事録に貼る）。`time` は時刻を読める形にする関数。
pub fn to_markdown(
    title: &str,
    key: &str,
    comments: &[Comment],
    time: impl Fn(i64) -> String,
) -> String {
    let mut out = format!("# {title}\n");
    for (root, replies) in threads(comments) {
        out.push_str(&format!(
            "\n## {}\n\n",
            crate::passage::loc_label(key, root.loc)
        ));
        if !root.quote.is_empty() {
            out.push_str(&format!("> {}\n\n", root.quote.replace('\n', " ")));
        }
        for (i, c) in std::iter::once(root).chain(replies).enumerate() {
            let indent = if i == 0 { "" } else { "  " };
            let body = c.body.replace('\n', &format!("\n{indent}  "));
            out.push_str(&format!(
                "{indent}- **{}**（{}）: {body}\n",
                c.author,
                time(c.created_at)
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(id: i64, parent_id: i64, loc: u32, at: i64) -> Comment {
        Comment {
            id,
            parent_id,
            loc,
            created_at: at,
            author: format!("u{id}"),
            body: format!("b{id}"),
            ..Default::default()
        }
    }

    #[test]
    fn groups_replies_under_their_start() {
        let list = [
            c(1, 0, 5, 1),
            c(2, 0, 2, 2),
            c(3, 1, 5, 4),
            c(4, 1, 5, 3),
            c(5, 99, 9, 5),
        ];
        let t = threads(&list);
        assert_eq!(t.iter().map(|(r, _)| r.id).collect::<Vec<_>>(), [2, 1, 5]);
        assert_eq!(t[1].1.iter().map(|c| c.id).collect::<Vec<_>>(), [4, 3]);
        let md = to_markdown("T", "pdf:x", &list, |t| t.to_string());
        assert!(md.contains("## p. 5\n\n- **u1**（1）: b1\n  - **u4**（3）: b4\n"));
    }
}
