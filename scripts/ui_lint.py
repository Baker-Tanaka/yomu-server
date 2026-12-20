#!/usr/bin/env python3
"""UI レビュー用の静的な点検（標準ライブラリだけ）。既定では main との差分で「足された行」だけを見て、指摘を path:line で返す。
画面を撮らなくても分かることを先に機械で拾い、レビューするエージェントにコード全体を読ませずに済ませる。

使い方:
  scripts/ui_lint.py [--base main] [--all]     --all なら差分ではなく crates/web の全体を見る

点検すること:
  en-text?    UI 呼び出しの外（match の腕・定数）にある英語だけの文（単語 2 つ以上。画面に出るかは要確認）
  en-text     UI の文言（label・button・hover・hint など）が日本語を含まない英語だけ（略語・固有名詞は除く）
  color       theme.rs 以外での色の直書き（Color32::from_rgb など）。配色（ライト・ダーク）がそろわなくなる
  font-size   11 未満の文字の大きさ（このアプリの小さい文字は 11〜11.5）（egui の FontId・size、CSS の font-size）
  css-px      paper.css の固定幅（width: NNNpx で 400px 超）。スマホ（幅 390）ではみ出しやすい
  unwrap      web クレートの unwrap()/expect(（wasm では panic で画面が止まる）
  font-glyph  egui が描けない文字（埋め込みの Noto Sans JP のサブセットにも egui の既定のフォントにも無い。□ になる）
  title-ja    index.html の文言・aria-label・title が英語だけ
"""

from __future__ import annotations

import argparse
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
WEB = "crates/web"
JA = re.compile(r"[぀-ヿ㐀-鿿＀-￯]")
# 英語のままでよい語（固有名詞・略語・キー名）
OK_WORDS = {
    "pdf", "arxiv", "biorxiv", "medrxiv", "chemrxiv", "url", "id", "llm", "ai", "web", "github", "esc", "enter",
    "tab", "shift", "ctrl", "cmd", "alt", "api", "html", "latex", "doi", "ok", "rag", "ollama", "claude", "code",
    "issue", "pr", "e", "s", "x", "webgpu", "webllm", "sse", "json", "csv", "mathml", "abstract", "dev",
    "token", "main", "push", "fmt", "clippy", "tailscale", "pdf.js", "gitlab", "issue_token_key", "reporter",
}
UI_CALL = re.compile(
    r"(?:\.(?:label|button|small_button|heading|selectable_label|checkbox|radio_value|radio|hint_text|on_hover_text|"
    r"on_disabled_hover_text|collapsing|menu_button|link|hyperlink_to)|\b(?:RichText|Window|Button)::new)"
    r"\(\s*(?:&mut [^,]+,\s*)?(?:[^,()]+,\s*)?\"((?:[^\"\\]|\\.)*)\""
)
COLOR = re.compile(r"Color32::(?:from_rgb|from_rgba_unmultiplied|from_rgba_premultiplied|from_gray|from_hex)\s*\(")
FONT = re.compile(r"(?:FontId::(?:proportional|monospace|new)\(\s*|\.size\(\s*)(\d+(?:\.\d+)?)")
CSS_FONT = re.compile(r"font-size\s*:\s*(\d+(?:\.\d+)?)px")
CSS_WIDTH = re.compile(r"(?<![-\w])(?:min-)?width\s*:\s*(\d+)px")
# UI 呼び出しの外（match の腕・定数など）にある、単語 2 つ以上の英語だけの文字列。識別子・パス・CSS クラスらしいものは除く
STR_LIT = re.compile(r'"((?:[^"\\]|\\.)*)"')
PROSE = re.compile(r"^[A-Za-z][A-Za-z']*(?: [A-Za-z0-9'&]+)+[.!?…]?$")
UNWRAP = re.compile(r"\.(?:unwrap|expect)\(")
# ★ ☆（評価の星）は文字として使う
EMOJI = re.compile("[\U0001F300-\U0001FAFF\u2600-\u2604\u2607-\u26FF]")
# アプリの名前（固有名詞なので英字のままでよい）
BRAND = {"Yomu"}
HTML_TEXT = re.compile(r"(?:aria-label|title|placeholder)=\"([^\"]+)\"|>([^<>{}]*[A-Za-z][^<>{}]*)<")


def cmap_chars(path: Path) -> set[int]:
    """TrueType / OpenType の cmap（format 4 と 12）から、描ける文字のコードポイントを読む。"""
    import struct

    b = path.read_bytes()
    n = struct.unpack_from(">H", b, 4)[0]
    tables = {b[12 + i * 16:16 + i * 16]: struct.unpack_from(">I", b, 20 + i * 16)[0] for i in range(n)}
    base = tables.get(b"cmap")
    if base is None:
        return set()
    out: set[int] = set()
    for i in range(struct.unpack_from(">H", b, base + 2)[0]):
        off = base + struct.unpack_from(">I", b, base + 8 + i * 8)[0]
        fmt = struct.unpack_from(">H", b, off)[0]
        if fmt == 4:
            segs = struct.unpack_from(">H", b, off + 6)[0] // 2
            ends = struct.unpack_from(f">{segs}H", b, off + 14)
            starts = struct.unpack_from(f">{segs}H", b, off + 16 + segs * 2)
            for st, en in zip(starts, ends):
                if st != 0xFFFF:
                    out.update(range(st, en + 1))  # 実際に字形があるかまでは見ない（範囲で十分）
        elif fmt == 12:
            groups = struct.unpack_from(">I", b, off + 12)[0]
            for g in range(groups):
                st, en, _ = struct.unpack_from(">III", b, off + 16 + g * 12)
                out.update(range(st, en + 1))
    return out


def font_set() -> set[int] | None:
    """egui が描ける文字: 埋め込みの日本語フォント（crates/web/assets/fonts）と、egui の既定のフォント
    （Cargo.lock の epaint_default_fonts。cargo のレジストリにあれば）。読めなければ None（点検しない）。"""
    lock = (ROOT / "Cargo.lock").read_text()
    m = re.search(r'name = "epaint_default_fonts"\nversion = "([^"]+)"', lock)
    reg = Path.home() / ".cargo" / "registry" / "src"
    default = sorted(reg.glob(f"*/epaint_default_fonts-{m.group(1)}/fonts/*.tt[fc]")) if m else []
    files = sorted((ROOT / WEB / "assets" / "fonts").glob("*.[ot]tf")) + default
    if not default or not files:
        return None
    chars: set[int] = set()
    for f in files:
        try:
            chars |= cmap_chars(f)
        except Exception:
            return None
    return chars


def missing_glyphs(text: str, chars: set[int] | None) -> str:
    if chars is None:
        return ""
    return "".join(sorted({c for c in text if ord(c) > 0x7F and ord(c) not in chars
                           and not (0xFE00 <= ord(c) <= 0xFE0F or ord(c) == 0x200D)}))


def english_only(s: str) -> bool:
    if s.strip() in BRAND:
        return False
    if JA.search(s) or not re.search(r"[A-Za-z]{2,}", s):
        return False
    if "{" in s:  # format! の部品（{} の中身）だけのものは対象外
        s = re.sub(r"\{[^}]*\}", "", s)
    words = [w.lower() for w in re.findall(r"[A-Za-z][A-Za-z_.]*", s)]
    return any(w not in OK_WORDS for w in words)


def added_lines(base: str, all_files: bool) -> dict[str, list[tuple[int, str]]]:
    files: dict[str, list[tuple[int, str]]] = {}
    if all_files:
        for p in sorted((ROOT / WEB).rglob("*")):
            if p.suffix in (".rs", ".css", ".html") and "dist" not in p.parts:
                rel = str(p.relative_to(ROOT))
                files[rel] = list(enumerate(p.read_text(errors="replace").splitlines(), 1))
        return files
    # コミット済みの差分と、作業ツリーの未コミットの差分の両方（main...HEAD と HEAD..作業ツリー）
    merge_base = subprocess.run(["git", "merge-base", base, "HEAD"], cwd=ROOT, capture_output=True, text=True)
    if merge_base.returncode != 0:
        print(f"ui_lint: {base} が見つかりません", file=sys.stderr)
        sys.exit(1)
    diff = subprocess.run(
        ["git", "diff", "-U0", "--no-color", merge_base.stdout.strip(), "--", WEB],
        cwd=ROOT, capture_output=True, text=True,
    ).stdout
    untracked = subprocess.run(
        ["git", "ls-files", "--others", "--exclude-standard", "--", WEB], cwd=ROOT, capture_output=True, text=True
    ).stdout.split()
    cur, line = None, 0
    for d in diff.splitlines():
        if d.startswith("+++ "):
            cur = d[6:] if d.startswith("+++ b/") else None
        elif d.startswith("@@") and cur:
            m = re.search(r"\+(\d+)", d)
            line = int(m.group(1)) if m else 0
        elif cur and d.startswith("+") and not d.startswith("+++"):
            files.setdefault(cur, []).append((line, d[1:]))
            line += 1
    for rel in untracked:
        p = ROOT / rel
        if p.suffix in (".rs", ".css", ".html"):
            files[rel] = list(enumerate(p.read_text(errors="replace").splitlines(), 1))
    return files


def lint(files: dict[str, list[tuple[int, str]]]) -> list[str]:
    out = []
    glyphs = font_set()
    for path, lines in files.items():
        is_rs, is_css, is_html = path.endswith(".rs"), path.endswith(".css"), path.endswith(".html")
        in_test = False
        for n, text in lines:
            code = text.split("//", 1)[0] if is_rs else text
            if is_rs and "#[cfg(test)]" in text:
                in_test = True
            if in_test:
                continue
            where = f"{path}:{n}"
            if is_rs:
                flagged = set()
                for m in UI_CALL.finditer(code):
                    if english_only(m.group(1)):
                        flagged.add(m.group(1))
                        out.append(f"en-text {where}: \"{m.group(1)[:60]}\" が英語だけ（UI の文言は日本語）")
                if not re.search(r"\b(?:tracing|log|format_args|concat|assert\w*|debug|warn|error|info)!?\(|#\[", code):
                    for m in STR_LIT.finditer(code):
                        t = m.group(1)
                        if t not in flagged and PROSE.match(t) and english_only(t):
                            out.append(f"en-text? {where}: \"{t[:60]}\" が英語だけ（画面に出るなら日本語に。要確認）")
                for m in STR_LIT.finditer(code):
                    if EMOJI.search(m.group(1)):
                        out.append(f"emoji {where}: 絵文字のアイコン。Phosphor の文字（\\u{{E...}}、assets/fonts/Phosphor-NOTICE.txt）を使う")
                    miss = missing_glyphs(m.group(1), glyphs)
                    if miss:
                        out.append(f"font-glyph {where}: フォントのサブセットに無い文字「{miss}」（egui では □ になる。"
                                   "言い換えるか scripts/font_chars.py に足して scripts/subset_font.sh）")
                if COLOR.search(code) and not path.endswith("theme.rs"):
                    out.append(f"color {where}: 色の直書き。theme.rs の色を使う（ライト・ダークでそろえる）")
                for m in FONT.finditer(code):
                    if not path.endswith("theme.rs"):
                        out.append(f"font-size {where}: 文字の大きさ {m.group(1)} の直書き。theme の caption・body・title・heading・display を使う")
                    elif float(m.group(1)) < 12:
                        out.append(f"font-size {where}: 文字の大きさ {m.group(1)}（12 未満はスマホで読みにくい）")
                if UNWRAP.search(code):
                    out.append(f"unwrap {where}: unwrap/expect（wasm では panic で画面が止まる）")
            elif is_css:
                for m in CSS_FONT.finditer(code):
                    if float(m.group(1)) < 11:
                        out.append(f"font-size {where}: font-size {m.group(1)}px（11 未満）")
                for m in CSS_WIDTH.finditer("" if "@media" in code else code):
                    if int(m.group(1)) > 400:
                        out.append(f"css-px {where}: 固定幅 {m.group(1)}px（スマホの幅 390 ではみ出しやすい。max-width や % を検討）")
            elif is_html:
                for m in HTML_TEXT.finditer(code):
                    s = (m.group(1) or m.group(2) or "").strip()
                    if s and english_only(s):
                        out.append(f"title-ja {where}: \"{s[:60]}\" が英語だけ")
    return out


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--base", default="main")
    ap.add_argument("--all", action="store_true")
    a = ap.parse_args()
    files = added_lines(a.base, a.all)
    found = lint(files)
    scope = "crates/web 全体" if a.all else f"{a.base} からの差分（{sum(len(v) for v in files.values())} 行）"
    print(f"ui_lint: {scope} / 指摘 {len(found)} 件")
    limit = 60
    for f in found[:limit]:
        print(f)
    if len(found) > limit:
        print(f"…ほか {len(found) - limit} 件")


if __name__ == "__main__":
    main()
