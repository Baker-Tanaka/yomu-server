//! 画面の枠（PC の共通ヘッダーとアイコンバー）の決まりごと。web の app_chrome.rs が使う。
//!
//! - アイコンバー（リボン）は画面の左端か右端に固定し、どちらに置くかは利用者が選ぶ（VSCode のアクティビティバーのように）
//! - ヘッダーは読む画面と論文ライブラリで共通。論文に関わるもの（文字サイズ・付箋・共有）は読んでいるときだけ出す
//! - 論文（arXiv などの HTML）の文字の大きさは段階で変える（#71）

/// アイコンバーを置く側。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum RibbonSide {
    #[default]
    Left,
    Right,
}

impl RibbonSide {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
        }
    }

    /// 保存した値を読む（知らない値・無ければ左）。
    pub fn parse(v: Option<&str>) -> Self {
        match v {
            Some("right") => Self::Right,
            _ => Self::Left,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Left => "左",
            Self::Right => "右",
        }
    }
}

/// 読んでいる論文の種類（ヘッダーに出すものが変わる）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaperKind {
    /// arXiv などの HTML（付箋・文字の大きさが使える）
    Html,
    /// アップロードした PDF（文字の大きさの代わりに、PDF の道具の行で拡大する）
    Pdf,
}

/// ヘッダーに出すもの。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HeaderModel {
    pub font_size: bool,
    pub bookmark: bool,
    pub share: bool,
}

/// いまの画面からヘッダーに出すものを決める。論文に関わるものは、読む画面で論文を開いているときだけ。
pub fn header_model(library_open: bool, paper: Option<PaperKind>) -> HeaderModel {
    match (library_open, paper) {
        (false, Some(kind)) => HeaderModel {
            font_size: kind == PaperKind::Html,
            // PDF の付箋はページとページの中の位置で貼る（#112）
            bookmark: true,
            share: true,
        },
        _ => HeaderModel::default(),
    }
}

/// 論文の文字の大きさの段階（1 = 既定）
pub const FONT_SCALES: [f32; 7] = [0.85, 1.0, 1.15, 1.3, 1.5, 1.75, 2.0];

/// 文字の大きさを 1 段変える（dir > 0 で大きく、< 0 で小さく、0 なら既定）。
pub fn step_font_scale(scale: f32, dir: i32) -> f32 {
    const EPS: f32 = 1e-4;
    match dir.signum() {
        0 => 1.0,
        1 => FONT_SCALES
            .into_iter()
            .find(|s| *s > scale + EPS)
            .unwrap_or(FONT_SCALES[FONT_SCALES.len() - 1]),
        _ => FONT_SCALES
            .into_iter()
            .rev()
            .find(|s| *s < scale - EPS)
            .unwrap_or(FONT_SCALES[0]),
    }
}

/// 保存した文字の大きさを読む。段階に無い値はいちばん近い段階にする（数でなければ既定）。
pub fn parse_font_scale(v: Option<&str>) -> f32 {
    let Some(x) = v
        .and_then(|v| v.trim().parse::<f32>().ok())
        .filter(|x| x.is_finite())
    else {
        return 1.0;
    };
    FONT_SCALES
        .into_iter()
        .min_by(|a, b| (a - x).abs().total_cmp(&(b - x).abs()))
        .unwrap_or(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ribbon_side_round_trips_and_defaults_to_left() {
        for side in [RibbonSide::Left, RibbonSide::Right] {
            assert_eq!(RibbonSide::parse(Some(side.as_str())), side);
        }
        assert_eq!(RibbonSide::parse(None), RibbonSide::Left);
        assert_eq!(RibbonSide::parse(Some("top")), RibbonSide::Left);
        assert_eq!(RibbonSide::Right.label(), "右");
    }

    #[test]
    fn header_shows_paper_tools_only_while_reading() {
        let html = header_model(false, Some(PaperKind::Html));
        assert_eq!(
            html,
            HeaderModel {
                font_size: true,
                bookmark: true,
                share: true
            }
        );
        // PDF は文字の大きさを使えない（拡大は PDF の道具の行）。付箋はページと位置で貼れる（#112）
        let pdf = header_model(false, Some(PaperKind::Pdf));
        assert_eq!(
            pdf,
            HeaderModel {
                font_size: false,
                bookmark: true,
                share: true
            }
        );
        // 論文を開いていない・ライブラリを開いているときは出さない
        assert_eq!(header_model(false, None), HeaderModel::default());
        assert_eq!(
            header_model(true, Some(PaperKind::Html)),
            HeaderModel::default()
        );
    }

    #[test]
    fn font_scale_steps_and_clamps() {
        assert_eq!(step_font_scale(1.0, 1), 1.15);
        assert_eq!(step_font_scale(1.0, -1), 0.85);
        assert_eq!(step_font_scale(2.0, 1), 2.0);
        assert_eq!(step_font_scale(0.85, -1), 0.85);
        assert_eq!(step_font_scale(1.5, 0), 1.0);
        // 段階の間の値からも次の段階へ
        assert_eq!(step_font_scale(1.2, 1), 1.3);
        assert_eq!(step_font_scale(1.2, -1), 1.15);
    }

    #[test]
    fn saved_font_scale_snaps_to_a_step() {
        assert_eq!(parse_font_scale(Some("1.3")), 1.3);
        assert_eq!(parse_font_scale(Some("1.28")), 1.3);
        assert_eq!(parse_font_scale(Some("9")), 2.0);
        assert_eq!(parse_font_scale(Some("abc")), 1.0);
        assert_eq!(parse_font_scale(Some("NaN")), 1.0);
        assert_eq!(parse_font_scale(None), 1.0);
    }
}
