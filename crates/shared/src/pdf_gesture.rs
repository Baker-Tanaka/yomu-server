//! PDF を指で動かすときの、向きの固定・慣性・ピンチ（docs/pdf-reading-design.md の 7）。
//!
//! 毎フレームの指の状態を渡すと、表示をどう動かすかを返す。長さは画面の px、時刻はミリ秒。
//! 動く量は「中身の位置」の向き（指を上に動かすと正 = 先へ進む）。

/// 動き始めとみなす指の動き（px）
const SLOP: f32 = 10.0;
/// 読む表示で、縦に動かしたとみなす傾き（縦の動きに対する横の動き。60°）
const READING_SLOPE: f32 = 1.732;
/// 紙面で、縦・横のどちらかに固定する傾き（30°）
const LOCK_SLOPE: f32 = 0.577;
/// 離したときの速さを求める、直前の時間（ミリ秒）
const VELOCITY_WINDOW: f64 = 80.0;
/// 慣性の減り方（1 ミリ秒ごと。iPhone の標準のスクロールと同じ）と、止める速さ・上限（px/ミリ秒）
const DECAY: f32 = 0.998;
const MIN_SPEED: f32 = 0.03;
const MAX_SPEED: f32 = 6.0;

pub type V2 = (f32, f32);

/// 2 本の指（前のフレームからの変化）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pinch {
    /// 2 本の指の真ん中
    pub center: V2,
    /// 指の間隔の比
    pub zoom: f32,
    /// 真ん中の動き
    pub pan: V2,
}

/// 1 フレームの指の状態。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Input {
    pub time: f64,
    /// 触れている 1 本目の指の位置
    pub at: Option<V2>,
    pub pinch: Option<Pinch>,
    /// 1 本でも触れているか
    pub touching: bool,
    /// 読む表示か（縦に固定し、横はのぞくだけ）
    pub reading: bool,
    /// 長押しの選択中・部品の上など、動かさないとき
    pub blocked: bool,
}

/// 表示の動かし方。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Move {
    None,
    Scroll(V2),
    /// 読む表示で、列の外をのぞく（横だけ）
    Peek(f32),
    Pinch(Pinch),
    /// ピンチを終えた
    PinchEnd,
    /// 1 本の指を離した（置いてからの動き。慣性はこのあと Scroll で続く）
    Lift(V2),
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
enum Phase {
    #[default]
    Idle,
    /// 指を置いたが、まだ向きが決まらない
    Undecided,
    Vertical,
    Horizontal,
    Free,
    Peek,
    Pinch,
    /// 指を全部離すまで何もしない
    Wait,
    Coast,
}

#[derive(Debug, Clone, Default)]
pub struct Gesture {
    phase: Phase,
    start: V2,
    last: V2,
    time: f64,
    /// 直前の動き（時刻, 位置）
    trail: Vec<(f64, V2)>,
    speed: V2,
    /// 流れているのを止めるために触れた（この 1 回は押したとみなさない）
    stopped: bool,
}

impl Gesture {
    /// 指か慣性で動いている途中か。
    pub fn is_active(&self) -> bool {
        self.phase != Phase::Idle
    }

    /// 指を置いて動かしている・ピンチしている途中か（慣性は含まない）。
    pub fn is_held(&self) -> bool {
        !matches!(self.phase, Phase::Idle | Phase::Coast)
    }

    /// 動かす・ピンチすると決まった指か（語の長押しとみなさない）。
    pub fn owns_finger(&self) -> bool {
        !matches!(self.phase, Phase::Idle | Phase::Coast | Phase::Undecided)
    }

    /// 流れを止めるために触れただけか（語や図を押したことにしない）。
    pub fn swallows_tap(&self) -> bool {
        self.stopped
    }

    /// 慣性を止める（端に着いた・別の場所へ移る）。
    pub fn stop(&mut self) {
        if self.phase == Phase::Coast {
            self.phase = Phase::Idle;
        }
        self.speed = (0.0, 0.0);
    }

    pub fn step(&mut self, input: &Input) -> Move {
        let dt = (input.time - self.time).clamp(0.0, 100.0) as f32;
        self.time = input.time;
        if !input.touching {
            return self.released(dt);
        }
        if input.blocked {
            self.phase = Phase::Wait;
            return Move::None;
        }
        if let Some(p) = input.pinch {
            if self.phase == Phase::Wait {
                return Move::None;
            }
            self.phase = Phase::Pinch;
            self.stopped = false;
            return Move::Pinch(p);
        }
        if self.phase == Phase::Pinch {
            // 1 本だけ残った指では動かさない（離した瞬間に飛ばない）
            self.phase = Phase::Wait;
            return Move::PinchEnd;
        }
        match input.at {
            Some(at) => self.one_finger(at, input),
            None => Move::None,
        }
    }

    fn one_finger(&mut self, at: V2, input: &Input) -> Move {
        if matches!(self.phase, Phase::Idle | Phase::Coast) {
            self.stopped = self.phase == Phase::Coast;
            self.phase = Phase::Undecided;
            self.speed = (0.0, 0.0);
            self.start = at;
            self.last = at;
            self.trail = vec![(input.time, at)];
            return Move::None;
        }
        self.trail.push((input.time, at));
        let recent = input.time - VELOCITY_WINDOW;
        self.trail.retain(|(t, _)| *t >= recent);
        if self.phase == Phase::Undecided {
            let d = (at.0 - self.start.0, at.1 - self.start.1);
            if d.0.hypot(d.1) < SLOP {
                return Move::None;
            }
            self.phase = decide(d, input.reading);
            // 決まるまでの動きは捨てる（急に飛ばない）
            self.last = at;
            return Move::None;
        }
        let d = (self.last.0 - at.0, self.last.1 - at.1);
        self.last = at;
        match self.phase {
            Phase::Vertical => Move::Scroll((0.0, d.1)),
            Phase::Horizontal => Move::Scroll((d.0, 0.0)),
            Phase::Free => Move::Scroll(d),
            Phase::Peek => Move::Peek(d.0),
            _ => Move::None,
        }
    }

    fn released(&mut self, dt: f32) -> Move {
        match self.phase {
            Phase::Idle => {
                self.stopped = false;
                Move::None
            }
            Phase::Coast => self.coast(dt),
            Phase::Pinch => {
                self.phase = Phase::Idle;
                Move::PinchEnd
            }
            Phase::Undecided | Phase::Wait => {
                // 押したかどうかを見る側が、このフレームで `swallows_tap` を確かめる
                self.phase = Phase::Idle;
                Move::None
            }
            Phase::Peek => {
                self.phase = Phase::Idle;
                Move::Lift((self.start.0 - self.last.0, 0.0))
            }
            Phase::Vertical | Phase::Horizontal | Phase::Free => {
                self.speed = self.fling();
                self.phase = if self.speed == (0.0, 0.0) {
                    Phase::Idle
                } else {
                    Phase::Coast
                };
                Move::Lift((self.start.0 - self.last.0, self.start.1 - self.last.1))
            }
        }
    }

    /// 離したときの速さ（px/ミリ秒）。止めてから離したら 0。
    fn fling(&self) -> V2 {
        let (Some(first), Some(last)) = (self.trail.first(), self.trail.last()) else {
            return (0.0, 0.0);
        };
        let held = self.time - last.0;
        let span = (last.0 - first.0) as f32;
        if span < 8.0 || held > VELOCITY_WINDOW {
            return (0.0, 0.0);
        }
        let v = |a: f32, b: f32| ((a - b) / span).clamp(-MAX_SPEED, MAX_SPEED);
        let v = (v(first.1.0, last.1.0), v(first.1.1, last.1.1));
        let v = match self.phase {
            Phase::Vertical => (0.0, v.1),
            Phase::Horizontal => (v.0, 0.0),
            _ => v,
        };
        if v.0.hypot(v.1) < MIN_SPEED * 3.0 {
            (0.0, 0.0)
        } else {
            v
        }
    }

    fn coast(&mut self, dt: f32) -> Move {
        let k = DECAY.powf(dt);
        // 速さ v·DECAY^t を dt だけ足した長さ
        let length = (k - 1.0) / DECAY.ln();
        let d = (self.speed.0 * length, self.speed.1 * length);
        self.speed = (self.speed.0 * k, self.speed.1 * k);
        if self.speed.0.hypot(self.speed.1) < MIN_SPEED {
            self.stop();
        }
        Move::Scroll(d)
    }
}

fn decide(d: V2, reading: bool) -> Phase {
    let (x, y) = (d.0.abs(), d.1.abs());
    if reading {
        return if x <= y * READING_SLOPE {
            Phase::Vertical
        } else {
            Phase::Peek
        };
    }
    if x <= y * LOCK_SLOPE {
        Phase::Vertical
    } else if y <= x * LOCK_SLOPE {
        Phase::Horizontal
    } else {
        Phase::Free
    }
}

/// ピンチを終えた倍率が、列の幅に合わせた倍率の近く（この割合以内）なら、読む表示に吸い付く
const SNAP: f32 = 0.12;

pub fn snaps(scale: f32, reading_scale: f32) -> bool {
    reading_scale > 0.0 && (scale / reading_scale - 1.0).abs() <= SNAP
}

/// 0〜1 の進み具合を、終わりに向けてゆっくり止まる形にする。
pub fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(time: f64, at: Option<V2>, reading: bool) -> Input {
        Input {
            time,
            at,
            pinch: None,
            touching: at.is_some(),
            reading,
            blocked: false,
        }
    }

    /// `to` まで `n` フレームで動かして離す。離すまでに動いた量の合計。
    fn drag(g: &mut Gesture, to: V2, n: usize, reading: bool) -> (V2, f32) {
        let (mut sum, mut peek) = ((0.0, 0.0), 0.0);
        for i in 0..=n {
            let k = i as f32 / n as f32;
            let at = (200.0 + to.0 * k, 400.0 + to.1 * k);
            match g.step(&input(i as f64 * 16.0, Some(at), reading)) {
                Move::Scroll(d) => sum = (sum.0 + d.0, sum.1 + d.1),
                Move::Peek(d) => peek += d,
                _ => {}
            }
        }
        (sum, peek)
    }

    #[test]
    fn reading_never_moves_sideways_when_dragged_up_at_a_slant() {
        let mut g = Gesture::default();
        // 縦から 30° ほど傾いた動き
        let (sum, peek) = drag(&mut g, (110.0, -200.0), 20, true);
        assert_eq!((sum.0, peek), (0.0, 0.0));
        assert!(sum.1 > 180.0 && sum.1 <= 200.0, "{sum:?}");
        // 慣性も縦だけ
        assert!(matches!(g.step(&input(336.0, None, true)), Move::Lift(_)));
        let Move::Scroll(d) = g.step(&input(352.0, None, true)) else {
            panic!("流れない");
        };
        assert!(d.0 == 0.0 && d.1 > 0.0);
    }

    #[test]
    fn a_clearly_sideways_drag_peeks_without_coasting() {
        let mut g = Gesture::default();
        let (sum, peek) = drag(&mut g, (-150.0, 20.0), 15, true);
        assert_eq!(sum, (0.0, 0.0));
        assert!(peek > 130.0);
        g.step(&input(260.0, None, true));
        assert!(!g.is_active());
    }

    #[test]
    fn paper_locks_to_an_axis_but_moves_freely_on_a_diagonal() {
        let run = |to| drag(&mut Gesture::default(), to, 20, false).0;
        assert_eq!(run((40.0, -200.0)).0, 0.0);
        assert_eq!(run((-200.0, 40.0)).1, 0.0);
        let d = run((-150.0, -150.0));
        assert!(d.0 > 100.0 && d.1 > 100.0);
    }

    #[test]
    fn a_tap_does_not_move_and_does_not_coast() {
        let mut g = Gesture::default();
        let (sum, peek) = drag(&mut g, (3.0, -4.0), 5, true);
        assert_eq!((sum, peek), ((0.0, 0.0), 0.0));
        assert_eq!(g.step(&input(100.0, None, true)), Move::None);
        assert!(!g.is_active() && !g.swallows_tap());
    }

    #[test]
    fn stopping_before_lifting_does_not_coast() {
        let mut g = Gesture::default();
        drag(&mut g, (0.0, -200.0), 10, true);
        for i in 0..20 {
            g.step(&input(
                176.0 + f64::from(i) * 16.0,
                Some((200.0, 200.0)),
                true,
            ));
        }
        g.step(&input(500.0, None, true));
        assert!(!g.is_active());
    }

    #[test]
    fn coasting_slows_down_and_stops_and_a_touch_catches_it() {
        let mut g = Gesture::default();
        drag(&mut g, (0.0, -200.0), 8, true);
        g.step(&input(140.0, None, true));
        let mut last = f32::MAX;
        let mut t = 140.0;
        while g.is_active() {
            t += 16.0;
            if let Move::Scroll(d) = g.step(&input(t, None, true)) {
                assert!(d.1 <= last && d.1 >= 0.0);
                last = d.1;
            }
            assert!(t < 10_000.0, "止まらない");
        }
        drag(&mut g, (0.0, -200.0), 8, true);
        g.time = 0.0;
        g.step(&input(140.0, None, true));
        g.step(&input(156.0, Some((10.0, 10.0)), true));
        assert!(g.swallows_tap());
        assert_eq!(g.step(&input(172.0, None, true)), Move::None);
        assert!(g.swallows_tap(), "離したフレームまでは覚えておく");
        g.step(&input(188.0, None, true));
        assert!(!g.swallows_tap());
    }

    #[test]
    fn pinching_reports_the_ratio_and_the_rest_finger_is_ignored() {
        let mut g = Gesture::default();
        g.step(&input(0.0, Some((100.0, 300.0)), true));
        let p = Pinch {
            center: (200.0, 300.0),
            zoom: 1.5,
            pan: (4.0, 0.0),
        };
        let two = Input {
            pinch: Some(p),
            ..input(16.0, Some((100.0, 300.0)), true)
        };
        assert!(!g.owns_finger());
        assert_eq!(g.step(&two), Move::Pinch(p));
        // ゆっくり開いても長押しにしない。残った指でも
        assert!(g.owns_finger());
        // 1 本だけ離すと終わり。残った指を動かしても動かない
        assert_eq!(
            g.step(&input(32.0, Some((100.0, 300.0)), true)),
            Move::PinchEnd
        );
        assert_eq!(g.step(&input(48.0, Some((100.0, 100.0)), true)), Move::None);
        assert_eq!(g.step(&input(64.0, None, true)), Move::None);
        assert!(!g.is_active());
        // 2 本同時に離しても終わりを知らせる
        g.step(&Input { time: 80.0, ..two });
        assert_eq!(g.step(&input(96.0, None, true)), Move::PinchEnd);
    }

    #[test]
    fn a_long_press_selection_blocks_scrolling_until_the_finger_is_lifted() {
        let mut g = Gesture::default();
        g.step(&input(0.0, Some((100.0, 300.0)), true));
        let held = Input {
            blocked: true,
            ..input(600.0, Some((100.0, 300.0)), true)
        };
        g.step(&held);
        assert_eq!(
            g.step(&input(700.0, Some((100.0, 100.0)), true)),
            Move::None
        );
        g.step(&input(716.0, None, true));
        assert!(!g.is_active());
    }

    #[test]
    fn snapping_is_only_near_the_column_width() {
        assert!(snaps(1.05, 1.0) && snaps(0.9, 1.0));
        assert!(!snaps(1.2, 1.0) && !snaps(0.6, 1.0) && !snaps(1.0, 0.0));
        assert!(ease_out(0.0) == 0.0 && ease_out(1.0) == 1.0 && ease_out(0.5) > 0.5);
    }
}
