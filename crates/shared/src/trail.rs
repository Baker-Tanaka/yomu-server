//! 読み進めた道すじ（#72）: 論文を開くたびに、今の論文の枝として木に足していく。
//!
//! - 開いた論文は（開き方に関係なく）今読んでいる論文の子にする。初めての論文は根
//! - 同じ親から同じ論文をまた開いたら、枝を増やさずその枝へ移る。今の論文を開き直したら何もしない
//! - 「戻る」や木の中の論文を押して移るときは枝を作らない（`jump_to` で行き先を決めてから開き、着いたら `arrive`）
//! - 引用（参考文献のカード）から開いた枝には印を付ける
//! - 画面の中だけで持ち、保存しない（リロードで消える）

/// 木の 1 つの論文。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrailNode {
    pub id: String,
    pub title: String,
    pub parent: Option<usize>,
    /// 親の論文の引用（参考文献）から開いた
    pub via_citation: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Trail {
    nodes: Vec<TrailNode>,
    current: Option<usize>,
    /// 「戻る」などで向かっている先（着いたら枝を作らずにそこへ移る）
    pending: Option<usize>,
}

impl Trail {
    /// 論文を開き終えた。今の論文の枝として足す（向かっている先なら、そこへ移るだけ）。今の位置を返す。
    pub fn arrive(&mut self, id: &str, title: &str, via_citation: bool) -> usize {
        // 「戻る」などで向かっていた先に着いた
        if let Some(target) = self.pending.take()
            && self.nodes.get(target).is_some_and(|n| n.id == id)
        {
            self.nodes[target].title = title.to_string();
            self.current = Some(target);
            return target;
        }
        // 今の論文を開き直した
        if let Some(cur) = self.current
            && self.nodes[cur].id == id
        {
            self.nodes[cur].title = title.to_string();
            return cur;
        }
        // 同じ親から同じ論文をまた開いた
        if let Some(i) = self
            .nodes
            .iter()
            .position(|n| n.parent == self.current && n.id == id)
        {
            self.nodes[i].title = title.to_string();
            self.current = Some(i);
            return i;
        }
        self.nodes.push(TrailNode {
            id: id.to_string(),
            title: title.to_string(),
            parent: self.current,
            via_citation: via_citation && self.current.is_some(),
        });
        let i = self.nodes.len() - 1;
        self.current = Some(i);
        i
    }

    /// 木の `idx` の論文へ移る準備をする（開く論文の ID を返す）。
    /// 題名が変わったとき。
    pub fn rename(&mut self, id: &str, title: &str) {
        for n in self.nodes.iter_mut().filter(|n| n.id == id) {
            n.title = title.to_string();
        }
    }

    pub fn jump_to(&mut self, idx: usize) -> Option<&str> {
        let node = self.nodes.get(idx)?;
        self.pending = Some(idx);
        Some(node.id.as_str())
    }

    /// 向かっていた先をやめる（開けなかったとき。あとで同じ論文を開いても、そこへは移らない）。
    pub fn cancel_pending(&mut self) {
        self.pending = None;
    }

    /// 今の論文の親へ戻る準備をする（開く論文の ID を返す）。
    pub fn back(&mut self) -> Option<&str> {
        let parent = self.nodes.get(self.current?)?.parent?;
        self.jump_to(parent)
    }

    /// 戻れる先（今の論文の親）。
    pub fn parent(&self) -> Option<&TrailNode> {
        let parent = self.nodes.get(self.current?)?.parent?;
        self.nodes.get(parent)
    }

    pub fn current(&self) -> Option<usize> {
        self.current
    }

    pub fn nodes(&self) -> &[TrailNode] {
        &self.nodes
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// 木を上から並べた順（番号, 深さ）。根は開いた順、子も開いた順。
    pub fn order(&self) -> Vec<(usize, usize)> {
        let mut out = Vec::with_capacity(self.nodes.len());
        let mut stack: Vec<(usize, usize)> = self
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| n.parent.is_none())
            .map(|(i, _)| (i, 0))
            .rev()
            .collect();
        while let Some((i, depth)) = stack.pop() {
            out.push((i, depth));
            let children = self
                .nodes
                .iter()
                .enumerate()
                .filter(|(_, n)| n.parent == Some(i))
                .map(|(c, _)| (c, depth + 1))
                .collect::<Vec<_>>();
            stack.extend(children.into_iter().rev());
        }
        out
    }

    /// この論文（版を除いた ID で比べる）を読み進めたか。読み進めたなら、引用から開いたか。
    pub fn visited(&self, id: &str) -> Option<bool> {
        let base = |s: &str| crate::library::arxiv_base_id(s).unwrap_or(s).to_string();
        let want = base(id);
        let mut found = None;
        for n in self.nodes.iter().filter(|n| base(&n.id) == want) {
            found = Some(found.unwrap_or(false) || n.via_citation);
        }
        found
    }
}

/// 道すじを線路の図で描くための 1 行（#85）。上から [`Trail::order`] の順。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RailRow {
    /// 論文の番号（[`Trail::nodes`] の添字）
    pub node: usize,
    /// 深さ（根は 0。線路の列）
    pub depth: usize,
    /// 親の論文の行（根なら None）。親から子へ線を引く
    pub parent_row: Option<usize>,
    /// 開いた順の番号（1 から）
    pub step: usize,
}

impl Trail {
    /// 線路の図の行（#85）。親の行は必ず子の行より上にある。
    pub fn rail_rows(&self) -> Vec<RailRow> {
        let order = self.order();
        let mut row_of = vec![usize::MAX; self.nodes.len()];
        for (row, &(node, _)) in order.iter().enumerate() {
            row_of[node] = row;
        }
        order
            .iter()
            .map(|&(node, depth)| RailRow {
                node,
                depth,
                parent_row: self.nodes[node].parent.map(|p| row_of[p]),
                step: node + 1,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_papers_grows_a_branch_from_the_current_one() {
        let mut t = Trail::default();
        let a = t.arrive("1706.03762", "A", false);
        let b = t.arrive("2005.14165", "B", true);
        let c = t.arrive("2203.02155", "C", false);
        assert_eq!(t.nodes()[a].parent, None);
        assert_eq!(t.nodes()[b].parent, Some(a));
        assert!(t.nodes()[b].via_citation);
        assert_eq!(t.nodes()[c].parent, Some(b));
        assert_eq!(t.current(), Some(c));
        assert_eq!(t.parent().map(|n| n.title.as_str()), Some("B"));
    }

    #[test]
    fn back_then_open_another_makes_a_sibling_branch() {
        let mut t = Trail::default();
        let a = t.arrive("A", "A", false);
        t.arrive("B", "B", false);
        // 戻る: A へ向かい、着いても枝は増やさない
        assert_eq!(t.back(), Some("A"));
        assert_eq!(t.arrive("A", "A", false), a);
        assert_eq!(t.nodes().len(), 2);
        // A から別の論文を読み進めると、A の 2 本目の枝になる
        let c = t.arrive("C", "C", false);
        assert_eq!(t.nodes()[c].parent, Some(a));
        assert_eq!(t.order(), vec![(0, 0), (1, 1), (2, 1)]);
    }

    #[test]
    fn reopening_does_not_duplicate() {
        let mut t = Trail::default();
        let a = t.arrive("A", "A", false);
        // 今の論文を開き直しても増えない（題名だけ新しくする）
        assert_eq!(t.arrive("A", "A (v2)", false), a);
        assert_eq!(t.nodes()[a].title, "A (v2)");
        let b = t.arrive("B", "B", false);
        t.back();
        t.arrive("A", "A", false);
        // 同じ親から同じ論文をまた開いたら、その枝へ移る
        assert_eq!(t.arrive("B", "B", false), b);
        assert_eq!(t.nodes().len(), 2);
    }

    #[test]
    fn jumping_moves_without_new_nodes_and_unexpected_arrival_branches() {
        let mut t = Trail::default();
        t.arrive("A", "A", false);
        t.arrive("B", "B", false);
        let c = t.arrive("C", "C", false);
        assert_eq!(t.jump_to(0), Some("A"));
        assert_eq!(t.arrive("A", "A", false), 0);
        assert_eq!(t.jump_to(c), Some("C"));
        // 向かっている途中で別の論文が開いたら、今の論文の枝にする
        let d = t.arrive("D", "D", false);
        assert_eq!(t.nodes()[d].parent, Some(0));
        assert_eq!(t.jump_to(99), None);
        let mut empty = Trail::default();
        assert_eq!(empty.back(), None);
        assert!(empty.parent().is_none());
    }

    #[test]
    fn cancelled_jump_does_not_capture_a_later_open() {
        let mut t = Trail::default();
        let a = t.arrive("A", "A", false);
        t.arrive("B", "B", false);
        // A へ戻ろうとして開けなかった
        assert_eq!(t.back(), Some("A"));
        t.cancel_pending();
        // あとで A を開いても、B の子として足す（向かっていた先へは移らない）
        let a2 = t.arrive("A", "A", false);
        assert_ne!(a2, a);
        assert_eq!(t.nodes()[a2].parent, Some(1));
    }

    #[test]
    fn visited_compares_without_versions() {
        let mut t = Trail::default();
        t.arrive("1706.03762v5", "A", false);
        t.arrive("2005.14165", "B", true);
        assert_eq!(t.visited("1706.03762"), Some(false));
        assert_eq!(t.visited("2005.14165v2"), Some(true));
        assert_eq!(t.visited("9999.00001"), None);
    }

    #[test]
    fn rail_rows_point_children_at_their_parent_rows() {
        let mut t = Trail::default();
        t.arrive("A", "A", false); // 0
        t.arrive("B", "B", true); // 1: A の子
        t.arrive("C", "C", false); // 2: B の子
        assert_eq!(t.jump_to(0), Some("A"));
        t.arrive("A", "A", false);
        t.arrive("D", "D", false); // 3: A の子（B の枝のあと）
        let rows = t.rail_rows();
        let nodes: Vec<usize> = rows.iter().map(|r| r.node).collect();
        assert_eq!(nodes, vec![0, 1, 2, 3]);
        assert_eq!(rows[0].parent_row, None);
        assert_eq!(rows[1].parent_row, Some(0));
        assert_eq!(rows[2].parent_row, Some(1));
        // D は A（0 行目）の子。B の枝を飛ばして線を引く
        assert_eq!(rows[3].parent_row, Some(0));
        assert_eq!(rows[3].depth, 1);
        assert_eq!(
            rows.iter().map(|r| r.step).collect::<Vec<_>>(),
            vec![1, 2, 3, 4]
        );
        for (i, r) in rows.iter().enumerate() {
            assert!(r.parent_row.is_none_or(|p| p < i));
        }
    }

    #[test]
    fn rail_rows_of_an_empty_trail_are_empty() {
        assert!(Trail::default().rail_rows().is_empty());
    }

    #[test]
    fn rail_rows_mark_only_the_root_without_a_parent() {
        let mut t = Trail::default();
        t.arrive("A", "A", false);
        t.arrive("B", "B", false);
        let rows = t.rail_rows();
        assert_eq!(rows.iter().filter(|r| r.parent_row.is_none()).count(), 1);
        assert_eq!(rows[1].depth, 1);
    }
}
