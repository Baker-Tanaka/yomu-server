//! Issue を QR コードで別の Yomu サーバーへ運ぶ（#80）。
//!
//! - 1 件の Issue（題名・本文・ラベル）を JSON にし、base64url にして、決まった長さで小分けにする
//! - 1 枚の QR の文字列は `YOMU1:<ID 8 桁>:<番号>/<枚数>:<中身>`。ID は JSON の 32 ビットのハッシュ（FNV-1a）
//! - 読み取る側（iPhone のカメラ）は [`Assembler`] に読めた文字列を順に入れる。同じ枚をもう一度読んでも数えない（二重認識を防ぐ）。
//!   全部そろったら組み立て、ハッシュが ID と合うか・題名と本文の長さを確かめてから返す。取り込んだ Issue をもう一度読んでも取り込まない

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

/// QR の文字列の頭
pub const QR_PREFIX: &str = "YOMU1";
/// 1 枚の QR に入れる中身（base64url）の文字数。iPhone のカメラで読みやすい大きさ（QR の型 12 前後）に抑える
pub const QR_CHUNK_CHARS: usize = 300;
/// 1 件の Issue の QR の枚数の上限
pub const MAX_QR_CHUNKS: usize = 60;
/// 運ぶ Issue の題名・本文の上限（文字数。本文は書いたときの状況を含む）
pub const MAX_PACKET_TITLE_CHARS: usize = 200;
pub const MAX_PACKET_BODY_CHARS: usize = 8_000;
/// 運ぶラベルの数の上限
pub const MAX_PACKET_LABELS: usize = 10;
/// 読みかけにしておく Issue の数の上限（ほかの QR をたくさん読まされても、覚える量が増えないように）
pub const MAX_PENDING_ISSUES: usize = 4;

/// 運ぶ Issue。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IssuePacket {
    pub title: String,
    pub body: String,
    #[serde(default)]
    pub labels: Vec<String>,
}

/// 読めた 1 枚。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chunk {
    pub id: String,
    pub index: usize,
    pub total: usize,
    pub data: String,
}

/// 読み取りの結果（`T` は組み立てたもの。Issue なら [`IssuePacket`]、論文なら `paper_packet::PaperPacket`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanEvent<T = IssuePacket> {
    /// このアプリの QR ではない
    NotOurs,
    /// もう読んだ枚（数えない）
    Duplicate { have: usize, total: usize },
    /// 新しい枚を読んだ
    Progress { have: usize, total: usize },
    /// 前に取り込んだ Issue の QR（もう一度は取り込まない）
    AlreadyImported,
    /// そろったが中身が壊れていた（ハッシュ違い・読めない JSON・長すぎる）
    Corrupt(String),
    /// そろった
    Complete(T),
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// base64url（`=` なし）にする。
pub fn base64url_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        let chars = c.len() + 1;
        for k in 0..chars {
            out.push(B64[((n >> (18 - 6 * k)) & 0x3f) as usize] as char);
        }
    }
    out
}

/// base64url（`=` なし）を戻す。使えない文字・長さなら None。
pub fn base64url_decode(s: &str) -> Option<Vec<u8>> {
    if s.len() % 4 == 1 {
        return None;
    }
    let val = |b: u8| -> Option<u32> { B64.iter().position(|&c| c == b).map(|v| v as u32) };
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    for c in s.as_bytes().chunks(4) {
        let mut n = 0u32;
        for (k, &b) in c.iter().enumerate() {
            n |= val(b)? << (18 - 6 * k);
        }
        for k in 0..c.len() - 1 {
            out.push((n >> (16 - 8 * k)) as u8);
        }
    }
    Some(out)
}

/// 32 ビットの FNV-1a を 8 桁の 16 進で。
pub fn packet_id(bytes: &[u8]) -> String {
    let mut h: u32 = 0x811c_9dc5;
    for &b in bytes {
        h ^= u32::from(b);
        h = h.wrapping_mul(0x0100_0193);
    }
    format!("{h:08x}")
}

/// 題名・本文・ラベルを確かめる（長さ・空・制御文字）。
pub fn validate_packet(p: &IssuePacket) -> Result<(), String> {
    let bad = |s: &str, multiline: bool| {
        s.chars()
            .any(|c| c.is_control() && !(multiline && (c == '\n' || c == '\t' || c == '\r')))
    };
    if p.title.trim().is_empty() || p.body.trim().is_empty() {
        return Err("題名と本文が要ります".into());
    }
    if p.title.chars().count() > MAX_PACKET_TITLE_CHARS {
        return Err(format!("題名は {MAX_PACKET_TITLE_CHARS} 文字までです"));
    }
    if p.body.chars().count() > MAX_PACKET_BODY_CHARS {
        return Err(format!("本文は {MAX_PACKET_BODY_CHARS} 文字までです"));
    }
    if p.labels.len() > MAX_PACKET_LABELS {
        return Err(format!("ラベルは {MAX_PACKET_LABELS} 個までです"));
    }
    if bad(&p.title, false) || bad(&p.body, true) || p.labels.iter().any(|l| bad(l, false)) {
        return Err("使えない文字があります".into());
    }
    Ok(())
}

/// Issue を QR の文字列に小分けにする（`chunk_chars` は 1 枚の中身の文字数）。枚数が多すぎれば理由を返す。
pub fn encode_chunks(p: &IssuePacket, chunk_chars: usize) -> Result<Vec<String>, String> {
    validate_packet(p)?;
    let json = serde_json::to_vec(p).map_err(|e| e.to_string())?;
    encode_bytes(QR_PREFIX, &json, chunk_chars)
}

/// 中身（JSON のバイト列）を、頭が `prefix` の QR の文字列に小分けにする。
pub fn encode_bytes(prefix: &str, json: &[u8], chunk_chars: usize) -> Result<Vec<String>, String> {
    let id = packet_id(json);
    let data = base64url_encode(json);
    let chunk_chars = chunk_chars.max(4);
    let total = data.len().div_ceil(chunk_chars);
    if total > MAX_QR_CHUNKS {
        return Err(format!(
            "長すぎて QR にできません（{total} 枚。{MAX_QR_CHUNKS} 枚まで）"
        ));
    }
    // base64url は ASCII なので、バイトで切ってよい
    Ok(data
        .as_bytes()
        .chunks(chunk_chars)
        .enumerate()
        .map(|(i, part)| {
            format!(
                "{prefix}:{id}:{i}/{total}:{}",
                String::from_utf8_lossy(part)
            )
        })
        .collect())
}

/// QR の文字列を読む。このアプリの形でなければ None。
pub fn parse_chunk(s: &str) -> Option<Chunk> {
    parse_chunk_for(QR_PREFIX, s)
}

/// 頭が `prefix` の QR の文字列を読む。
pub fn parse_chunk_for(prefix: &str, s: &str) -> Option<Chunk> {
    let mut it = s.trim().splitn(4, ':');
    if it.next()? != prefix {
        return None;
    }
    let id = it.next()?;
    let (index, total) = it.next()?.split_once('/')?;
    let data = it.next()?;
    let (index, total): (usize, usize) = (index.parse().ok()?, total.parse().ok()?);
    let ok = id.len() == 8
        && id.bytes().all(|b| b.is_ascii_hexdigit())
        && (1..=MAX_QR_CHUNKS).contains(&total)
        && index < total
        && !data.is_empty()
        && data.len() <= QR_CHUNK_CHARS * 2
        && data
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    ok.then(|| Chunk {
        id: id.to_ascii_lowercase(),
        index,
        total,
        data: data.to_string(),
    })
}

/// 読めた QR を集めて、中身のバイト列（ハッシュを確かめたもの）に組み立てる。Issue と論文（#96）で使う。
#[derive(Debug)]
pub struct RawAssembler {
    prefix: &'static str,
    /// ID ごとの（枚数, 読めた中身）
    parts: HashMap<String, (usize, Vec<Option<String>>)>,
    /// 取り込んだ ID
    done: HashSet<String>,
}

impl RawAssembler {
    pub fn new(prefix: &'static str) -> Self {
        Self {
            prefix,
            parts: HashMap::new(),
            done: HashSet::new(),
        }
    }

    /// 読めた文字列を 1 つ入れる。そろってハッシュが合えば中身のバイト列を返す。
    pub fn push(&mut self, text: &str) -> ScanEvent<(String, Vec<u8>)> {
        let Some(c) = parse_chunk_for(self.prefix, text) else {
            return ScanEvent::NotOurs;
        };
        if self.done.contains(&c.id) {
            return ScanEvent::AlreadyImported;
        }
        if !self.parts.contains_key(&c.id) && self.parts.len() >= MAX_PENDING_ISSUES {
            self.parts.clear();
        }
        let entry = self
            .parts
            .entry(c.id.clone())
            .or_insert_with(|| (c.total, vec![None; c.total]));
        // 同じ ID で枚数が違う（読み違い・別の書き出し）なら、その ID は読み直す
        if entry.0 != c.total {
            *entry = (c.total, vec![None; c.total]);
        }
        let have_before = entry.1.iter().filter(|x| x.is_some()).count();
        if entry.1[c.index].is_some() {
            return ScanEvent::Duplicate {
                have: have_before,
                total: c.total,
            };
        }
        entry.1[c.index] = Some(c.data);
        let have = have_before + 1;
        if have < c.total {
            return ScanEvent::Progress {
                have,
                total: c.total,
            };
        }
        let data: String = entry.1.iter().flatten().map(String::as_str).collect();
        self.parts.remove(&c.id);
        match base64url_decode(&data).filter(|bytes| packet_id(bytes) == c.id) {
            Some(bytes) => ScanEvent::Complete((c.id, bytes)),
            None => ScanEvent::Corrupt(
                "QR の中身が壊れています（もう一度、書き出した画面から読んでください）".into(),
            ),
        }
    }

    /// 組み立てた中身を取り込んだ（同じ QR をもう一度読んでも取り込まない）。
    pub fn mark_done(&mut self, id: String) {
        self.done.insert(id);
    }

    /// 読みかけを捨てる（取り込んだ ID は覚えたまま）。
    pub fn reset_partial(&mut self) {
        self.parts.clear();
    }
}

/// 読めた QR を集めて Issue に組み立てる。
#[derive(Debug)]
pub struct Assembler {
    raw: RawAssembler,
}

impl Default for Assembler {
    fn default() -> Self {
        Self {
            raw: RawAssembler::new(QR_PREFIX),
        }
    }
}

impl Assembler {
    /// 読めた文字列を 1 つ入れる。
    pub fn push(&mut self, text: &str) -> ScanEvent {
        match self.raw.push(text) {
            ScanEvent::Complete((id, bytes)) => {
                let packet = serde_json::from_slice::<IssuePacket>(&bytes)
                    .map_err(|_| "QR の中身を読めませんでした".to_string())
                    .and_then(|p| validate_packet(&p).map(|()| p));
                match packet {
                    Ok(p) => {
                        self.raw.mark_done(id);
                        ScanEvent::Complete(p)
                    }
                    Err(e) => ScanEvent::Corrupt(e),
                }
            }
            ScanEvent::NotOurs => ScanEvent::NotOurs,
            ScanEvent::Duplicate { have, total } => ScanEvent::Duplicate { have, total },
            ScanEvent::Progress { have, total } => ScanEvent::Progress { have, total },
            ScanEvent::AlreadyImported => ScanEvent::AlreadyImported,
            ScanEvent::Corrupt(e) => ScanEvent::Corrupt(e),
        }
    }

    /// 読みかけを捨てる（取り込んだ ID は覚えたまま）。
    pub fn reset_partial(&mut self) {
        self.raw.reset_partial();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(body: &str) -> IssuePacket {
        IssuePacket {
            title: "画面が白くなる".into(),
            body: body.into(),
            labels: vec!["bug".into(), "area:paper".into()],
        }
    }

    #[test]
    fn base64url_round_trips_all_lengths() {
        for n in 0..70u8 {
            let bytes: Vec<u8> = (0..n).map(|i| i.wrapping_mul(37).wrapping_add(n)).collect();
            let enc = base64url_encode(&bytes);
            assert!(
                enc.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            );
            assert_eq!(base64url_decode(&enc).unwrap(), bytes, "長さ {n}");
        }
        assert_eq!(base64url_encode(b"hi?>"), "aGk_Pg");
        assert!(base64url_decode("a").is_none(), "1 文字余りはあり得ない");
        assert!(base64url_decode("ab=c").is_none());
        assert!(base64url_decode("ab+c").is_none(), "base64 の + は使わない");
    }

    #[test]
    fn chunks_carry_id_index_and_total_and_reassemble() {
        let p = packet(&"長い本文です。".repeat(80));
        let chunks = encode_chunks(&p, QR_CHUNK_CHARS).unwrap();
        assert!(chunks.len() > 1);
        let first = parse_chunk(&chunks[0]).unwrap();
        assert_eq!((first.index, first.total), (0, chunks.len()));
        assert!(chunks.iter().all(|c| c.starts_with("YOMU1:")));
        assert!(
            chunks
                .iter()
                .all(|c| parse_chunk(c).unwrap().data.len() <= QR_CHUNK_CHARS)
        );
        // 逆の順に読んでも組み立てられる
        let mut a = Assembler::default();
        let mut last = ScanEvent::NotOurs;
        for c in chunks.iter().rev() {
            last = a.push(c);
        }
        assert_eq!(last, ScanEvent::Complete(p));
    }

    #[test]
    fn duplicate_scans_are_not_counted() {
        let p = packet(&"x".repeat(900));
        let chunks = encode_chunks(&p, 300).unwrap();
        let total = chunks.len();
        assert!(total >= 4);
        let mut a = Assembler::default();
        assert_eq!(a.push(&chunks[0]), ScanEvent::Progress { have: 1, total });
        assert_eq!(a.push(&chunks[0]), ScanEvent::Duplicate { have: 1, total });
        assert_eq!(a.push(&chunks[2]), ScanEvent::Progress { have: 2, total });
        assert_eq!(a.push(&chunks[2]), ScanEvent::Duplicate { have: 2, total });
        for (i, c) in chunks.iter().enumerate().take(total - 1) {
            if i != 0 && i != 2 {
                assert!(matches!(a.push(c), ScanEvent::Progress { .. }));
            }
        }
        assert!(matches!(a.push(&chunks[total - 1]), ScanEvent::Complete(_)));
        // 取り込んだあとに同じ QR を読んでも、もう一度は取り込まない
        assert_eq!(a.push(&chunks[1]), ScanEvent::AlreadyImported);
    }

    #[test]
    fn foreign_or_broken_codes_are_ignored() {
        let mut a = Assembler::default();
        for bad in [
            "https://example.com",
            "YOMU1:zzzzzzzz:0/1:aGk",
            "YOMU1:0011aabb:1/1:aGk",
            "YOMU1:0011aabb:0/0:aGk",
            "YOMU1:0011aabb:0/61:aGk",
            "YOMU1:0011aabb:0/2:a+b",
            "YOMU2:0011aabb:0/1:aGk",
            "YOMU1:0011aabb:0/1:",
        ] {
            assert_eq!(a.push(bad), ScanEvent::NotOurs, "{bad}");
        }
    }

    #[test]
    fn tampered_content_is_reported_as_corrupt() {
        let p = packet("本文");
        let chunks = encode_chunks(&p, 300).unwrap();
        let c = parse_chunk(&chunks[0]).unwrap();
        // 中身だけ別の Issue に差し替える（ID と合わない）
        let other = encode_chunks(&packet("別の本文"), 300).unwrap();
        let o = parse_chunk(&other[0]).unwrap();
        let forged = format!("YOMU1:{}:0/1:{}", c.id, o.data);
        let mut a = Assembler::default();
        assert!(matches!(a.push(&forged), ScanEvent::Corrupt(_)));
    }

    #[test]
    fn a_different_total_for_the_same_id_restarts_that_issue() {
        let mut a = Assembler::default();
        assert_eq!(
            a.push("YOMU1:0011aabb:0/3:aGk"),
            ScanEvent::Progress { have: 1, total: 3 }
        );
        assert_eq!(
            a.push("YOMU1:0011aabb:1/2:aGk"),
            ScanEvent::Progress { have: 1, total: 2 }
        );
        a.reset_partial();
        assert_eq!(
            a.push("YOMU1:0011aabb:1/2:aGk"),
            ScanEvent::Progress { have: 1, total: 2 }
        );
    }

    #[test]
    fn pending_issues_are_capped() {
        let mut a = Assembler::default();
        for i in 0..MAX_PENDING_ISSUES + 3 {
            a.push(&format!("YOMU1:{i:08x}:0/2:aGk"));
            assert!(a.raw.parts.len() <= MAX_PENDING_ISSUES);
        }
    }

    #[test]
    fn packets_are_validated() {
        assert!(validate_packet(&packet("ok")).is_ok());
        assert!(
            validate_packet(&IssuePacket {
                title: " ".into(),
                ..packet("ok")
            })
            .is_err()
        );
        assert!(validate_packet(&packet("  ")).is_err());
        assert!(validate_packet(&packet(&"x".repeat(MAX_PACKET_BODY_CHARS + 1))).is_err());
        assert!(
            validate_packet(&IssuePacket {
                title: "a\u{0}b".into(),
                ..packet("ok")
            })
            .is_err()
        );
        let many = IssuePacket {
            labels: (0..=MAX_PACKET_LABELS).map(|i| format!("l{i}")).collect(),
            ..packet("ok")
        };
        assert!(validate_packet(&many).is_err());
        // 本文の改行・タブは使える
        assert!(validate_packet(&packet("1 行目\n\t2 行目")).is_ok());
    }

    #[test]
    fn too_many_chunks_are_refused() {
        let p = packet(&"x".repeat(MAX_PACKET_BODY_CHARS));
        assert!(encode_chunks(&p, 50).is_err());
        assert!(encode_chunks(&p, QR_CHUNK_CHARS).is_ok());
    }

    /// 画面と同じ作り方（誤り訂正 M）で QR にし、1 モジュール 4 画素の画像にして rqrr で読み戻す。
    fn render_and_read(text: &str) -> String {
        let code = qrcode::QrCode::with_error_correction_level(text, qrcode::EcLevel::M).unwrap();
        let (w, quiet, scale) = (code.width(), 4, 4);
        let dark: Vec<bool> = code
            .to_colors()
            .into_iter()
            .map(|c| c == qrcode::Color::Dark)
            .collect();
        let side = (w + quiet * 2) * scale;
        let mut img = rqrr::PreparedImage::prepare_from_greyscale(side, side, |x, y| {
            let (mx, my) = (x / scale, y / scale);
            let inside = mx >= quiet && my >= quiet && mx < w + quiet && my < w + quiet;
            if inside && dark[(my - quiet) * w + (mx - quiet)] {
                0
            } else {
                255
            }
        });
        let grids = img.detect_grids();
        assert_eq!(grids.len(), 1);
        grids[0].decode().unwrap().1
    }

    #[test]
    fn generated_qr_codes_read_back_and_reassemble() {
        let p = packet(&"日本語の本文と English text が混ざった報告です。\n".repeat(40));
        let chunks = encode_chunks(&p, QR_CHUNK_CHARS).unwrap();
        assert!(chunks.len() >= 3);
        let mut a = Assembler::default();
        let mut last = ScanEvent::NotOurs;
        for c in &chunks {
            let read = render_and_read(c);
            assert_eq!(&read, c);
            // 同じ QR を 2 回ずつ読んでも数えない
            last = a.push(&read);
            if !matches!(last, ScanEvent::Complete(_)) {
                assert!(matches!(a.push(&read), ScanEvent::Duplicate { .. }));
            }
        }
        assert_eq!(last, ScanEvent::Complete(p));
    }

    #[test]
    fn packet_id_is_eight_hex_digits() {
        let id = packet_id(b"abc");
        assert_eq!(id.len(), 8);
        assert_eq!(id, "1a47e90b");
    }
}
