//! 画面の通信の状態と、遅れて届いた応答の見分け方。
//!
//! 応答は届いた順に反映すると、先に頼んだ遅い応答が今の表示を上書きする。頼むときに番号（[`Ticket`]）を取り、
//! 届いたら最新か（[`RequestSeq::is_latest`]）を確かめてから反映する。

/// 通信で読み込むものの状態。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Load<T> {
    #[default]
    NotLoaded,
    Loading,
    Loaded(T),
    Error(String),
}

/// 1 回の要求の番号。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Ticket(u64);

/// 要求の番号を発行し、応答が最新の要求のものかを答える。
#[derive(Debug, Clone, Default)]
pub struct RequestSeq {
    latest: Ticket,
}

impl RequestSeq {
    /// 新しい要求の番号を取る（前の番号はすべて古くなる）。
    pub fn issue(&mut self) -> Ticket {
        self.latest = Ticket(self.latest.0 + 1);
        self.latest
    }

    /// この番号より後に要求が始まっていないか。
    pub fn is_latest(&self, ticket: Ticket) -> bool {
        self.latest == ticket
    }

    /// いまの番号（要求を始めずに、あとで状況が変わったかを確かめる用）。
    pub fn latest(&self) -> Ticket {
        self.latest
    }
}

/// 先に画面へ反映してから保存する値。保存に失敗したとき、どの値に戻すか（戻さないか）を決める。
///
/// 戻す先は「直前の画面の値」ではなく「サーバーにあると分かっている値」。直前の操作も失敗していることがあるため。
#[derive(Debug, Clone, Default)]
pub struct Optimistic<T> {
    seq: RequestSeq,
    /// サーバーにあると分かっている値と、それを確かめた操作
    saved: T,
    saved_by: Ticket,
    /// 最後の操作が失敗し、`saved` を表示している
    reverted: bool,
}

impl<T: Clone> Optimistic<T> {
    /// 別の対象（論文）に移った。前の対象の操作の応答は、以後どれも反映しない。
    pub fn reset(&mut self, saved: T) {
        self.saved = saved;
        self.saved_by = self.seq.issue();
        self.reverted = false;
    }

    /// 操作を始める（画面には先に反映する）。読み込みも操作の 1 つとして扱う。
    pub fn begin(&mut self) -> Ticket {
        self.reverted = false;
        self.seq.issue()
    }

    /// 操作が成功し、サーバーの値が `value` になった。画面に出すべき値を返す（後の操作が表示中なら `None`）。
    pub fn succeed(&mut self, ticket: Ticket, value: T) -> Option<T> {
        if ticket <= self.saved_by {
            return None;
        }
        self.saved = value;
        self.saved_by = ticket;
        (self.reverted || self.seq.is_latest(ticket)).then(|| self.saved.clone())
    }

    /// 操作が失敗した。画面を戻す値を返す（後の操作や別の対象が表示中なら `None`）。
    pub fn fail(&mut self, ticket: Ticket) -> Option<T> {
        if !self.seq.is_latest(ticket) {
            return None;
        }
        self.reverted = true;
        Some(self.saved.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_starts_unloaded_even_if_the_value_has_no_default() {
        struct NoDefault;
        assert!(matches!(Load::<NoDefault>::default(), Load::NotLoaded));
    }

    #[test]
    fn only_the_last_request_is_latest() {
        let mut seq = RequestSeq::default();
        let a = seq.issue();
        assert!(seq.is_latest(a));
        let b = seq.issue();
        assert!(!seq.is_latest(a));
        assert!(seq.is_latest(b));
        assert_eq!(seq.latest(), b);
    }

    #[test]
    fn a_failed_edit_goes_back_to_the_saved_value() {
        let mut v = Optimistic::default();
        v.reset(Some("保存済み"));
        let t = v.begin();
        assert_eq!(v.fail(t), Some(Some("保存済み")));
    }

    #[test]
    fn an_old_failure_does_not_undo_a_newer_edit() {
        let mut v = Optimistic::default();
        v.reset(Some(0));
        let first = v.begin();
        let second = v.begin();
        assert_eq!(v.fail(first), None);
        assert_eq!(v.succeed(second, Some(2)), Some(Some(2)));
    }

    #[test]
    fn when_both_edits_fail_the_unsaved_first_one_does_not_come_back() {
        let mut v = Optimistic::default();
        v.reset(Some(0));
        let first = v.begin();
        let second = v.begin();
        assert_eq!(v.fail(first), None);
        assert_eq!(v.fail(second), Some(Some(0)));
    }

    #[test]
    fn the_first_edit_saved_after_the_second_failed_is_shown() {
        let mut v = Optimistic::default();
        v.reset(Some(0));
        let first = v.begin();
        let second = v.begin();
        assert_eq!(v.fail(second), Some(Some(0)));
        assert_eq!(v.succeed(first, Some(1)), Some(Some(1)));
    }

    #[test]
    fn a_late_success_updates_what_to_go_back_to_but_not_the_screen() {
        let mut v = Optimistic::default();
        v.reset(Some(0));
        let first = v.begin();
        let second = v.begin();
        assert_eq!(v.succeed(first, Some(1)), None);
        assert_eq!(v.fail(second), Some(Some(1)));
    }

    #[test]
    fn a_success_older_than_the_saved_value_is_ignored() {
        let mut v = Optimistic::default();
        let first = v.begin();
        let second = v.begin();
        assert_eq!(v.succeed(second, 2), Some(2));
        assert_eq!(v.succeed(first, 1), None);
        let third = v.begin();
        assert_eq!(v.fail(third), Some(2));
    }

    #[test]
    fn answers_for_the_previous_paper_are_ignored() {
        let mut v = Optimistic::default();
        v.reset(Some("A"));
        let failed = v.begin();
        let saved = v.begin();
        v.reset(Some("B"));
        assert_eq!(v.fail(failed), None);
        assert_eq!(v.succeed(saved, Some("A2")), None);
        let t = v.begin();
        assert_eq!(v.fail(t), Some(Some("B")));
    }
}
