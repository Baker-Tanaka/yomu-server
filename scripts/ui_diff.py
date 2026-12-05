#!/usr/bin/env python3
"""UI レビュー用: 変更前後のスクリーンショット（ui_snap.py の <label> どうし）を画素で比べ、変わった所だけを切り出す。
変わっていない画面はモデルに見せずに済むので、画像のトークンを大きく減らせる（macOS の sips と標準ライブラリだけ）。

使い方:
  scripts/ui_diff.py [--before before] [--after after] [--max-regions 4] [--min-cells 2]

出力（target/ui-review/diff/）:
  report.md  … 画面ごとに「変化なし」か、変わった割合と切り出し画像の組（before/after）
  <画面>_r<N>_before.jpg / _after.jpg … 変わった範囲（周りに余白を足す）。幅 960 まで縮める
"""

from __future__ import annotations

import argparse
import shutil
import struct
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
WORK = ROOT / "target" / "ui-review"
CELL = 16  # 比べる升目（px）
PAD = 24  # 切り出しの余白（px）
VIEW_MAX_W = 960


def die(msg: str) -> None:
    print(f"ui_diff: {msg}", file=sys.stderr)
    sys.exit(1)


def sips(*args: str) -> None:
    r = subprocess.run(["sips", *args], capture_output=True, text=True)
    if r.returncode != 0:
        die(f"sips が失敗: {r.stderr.strip()[:200]}")


def load(png: Path, tmp: Path) -> tuple[int, int, int, list[bytes]]:
    """PNG を sips で BMP にして、(幅, 高さ, 1 画素のバイト数, 行ごとの画素（上から順。BGR(A)）) を返す。"""
    bmp = tmp / (png.stem + str(abs(hash(str(png)))) + ".bmp")
    sips("-s", "format", "bmp", str(png), "--out", str(bmp))
    b = bmp.read_bytes()
    off = struct.unpack_from("<I", b, 10)[0]
    w, h = struct.unpack_from("<ii", b, 18)
    bpp = struct.unpack_from("<H", b, 28)[0] // 8
    stride = (w * bpp + 3) & ~3
    rows = [b[off + y * stride: off + y * stride + w * bpp] for y in range(abs(h))]
    if h > 0:  # 下から上の並び
        rows.reverse()
    return w, abs(h), bpp, rows


def to_rgb(rows: list[bytes]) -> list[bytes]:
    """32bit を 24bit にそろえる（前後で形式が違うときだけ。遅いので普段は通らない）。"""
    return [b"".join(r[i:i + 3] for i in range(0, len(r), 4)) for r in rows]


def changed_cells(a: list[bytes], b: list[bytes], w: int, h: int, bpp: int) -> set[tuple[int, int]]:
    cells: set[tuple[int, int]] = set()
    cw = CELL * bpp
    for y in range(h):
        ra, rb = a[y], b[y]
        if ra == rb:
            continue
        cy = y // CELL
        for cx in range((w + CELL - 1) // CELL):
            if (cx, cy) not in cells and ra[cx * cw:(cx + 1) * cw] != rb[cx * cw:(cx + 1) * cw]:
                cells.add((cx, cy))
    return cells


def regions(cells: set[tuple[int, int]], max_regions: int, min_cells: int) -> list[tuple[int, int, int, int]]:
    """隣り合う（1 升の隙間も含む）升目をまとめて矩形（升目単位）にする。小さすぎるもの（カーソルの点滅など）は捨てる。"""
    seen: set[tuple[int, int]] = set()
    out = []
    for c in cells:
        if c in seen:
            continue
        stack, comp = [c], []
        seen.add(c)
        while stack:
            x, y = stack.pop()
            comp.append((x, y))
            for dx in (-2, -1, 0, 1, 2):
                for dy in (-2, -1, 0, 1, 2):
                    n = (x + dx, y + dy)
                    if n in cells and n not in seen:
                        seen.add(n)
                        stack.append(n)
        if len(comp) >= min_cells:
            xs, ys = [p[0] for p in comp], [p[1] for p in comp]
            out.append((min(xs), min(ys), max(xs) + 1, max(ys) + 1))
    out.sort(key=lambda r: (r[2] - r[0]) * (r[3] - r[1]), reverse=True)
    if len(out) > max_regions:  # 多すぎるときは残りを 1 つにまとめる
        rest = out[max_regions - 1:]
        out = out[:max_regions - 1] + [(min(r[0] for r in rest), min(r[1] for r in rest),
                                        max(r[2] for r in rest), max(r[3] for r in rest))]
    return out


def crop(png: Path, box: tuple[int, int, int, int], w: int, h: int, dest: Path) -> str:
    x0 = max(0, box[0] * CELL - PAD)
    y0 = max(0, box[1] * CELL - PAD)
    x1 = min(w, box[2] * CELL + PAD)
    y1 = min(h, box[3] * CELL + PAD)
    tmp = dest.with_suffix(".png")
    sips("-c", str(y1 - y0), str(x1 - x0), "--cropOffset", str(y0), str(x0), str(png), "--out", str(tmp))
    args = ["-s", "format", "jpeg", "-s", "formatOptions", "70"]
    if x1 - x0 > VIEW_MAX_W:
        args += ["--resampleWidth", str(VIEW_MAX_W)]
    sips(*args, str(tmp), "--out", str(dest))
    tmp.unlink(missing_ok=True)
    return f"x{x0} y{y0} {x1 - x0}x{y1 - y0}"


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--before", default="before")
    ap.add_argument("--after", default="after")
    ap.add_argument("--max-regions", type=int, default=4)
    ap.add_argument("--min-cells", type=int, default=2)
    a = ap.parse_args()
    bdir, adir = WORK / "shots" / a.before, WORK / "shots" / a.after
    for d in (bdir, adir):
        if not d.is_dir():
            die(f"{d} がありません（scripts/ui_snap.py --label で撮る）")
    out = WORK / "diff"
    shutil.rmtree(out, ignore_errors=True)
    out.mkdir(parents=True)
    bset = {p.relative_to(bdir) for p in bdir.rglob("*.png")}
    aset = {p.relative_to(adir) for p in adir.rglob("*.png")}
    lines = [f"# UI の差分: {a.before} → {a.after}", ""]
    same, changed = [], 0
    with tempfile.TemporaryDirectory() as t:
        tmp = Path(t)
        for rel in sorted(bset & aset):
            key = str(rel.with_suffix("")).replace("/", "__")
            wb, hb, pb, rb = load(bdir / rel, tmp)
            wa, ha, pa, ra = load(adir / rel, tmp)
            if pb != pa:
                rb, ra, pa = (to_rgb(rb) if pb == 4 else rb), (to_rgb(ra) if pa == 4 else ra), 3
            if (wb, hb) != (wa, ha):
                changed += 1
                lines.append(f"- **{rel.with_suffix('')}**: 大きさが違う {wb}x{hb} → {wa}x{ha}"
                             f"（全体: {(adir / rel).with_suffix('.jpg').relative_to(ROOT)}）")
                continue
            cells = changed_cells(rb, ra, wa, ha, pa)
            boxes = regions(cells, a.max_regions, a.min_cells)
            if not boxes:
                same.append(str(rel.with_suffix("")))
                continue
            changed += 1
            total = ((wa + CELL - 1) // CELL) * ((ha + CELL - 1) // CELL)
            lines.append(f"- **{rel.with_suffix('')}**: {len(cells) * 100 / total:.1f}% の升目が変化、{len(boxes)} か所")
            for i, box in enumerate(boxes, 1):
                bj = out / f"{key}_r{i}_before.jpg"
                aj = out / f"{key}_r{i}_after.jpg"
                where = crop(bdir / rel, box, wa, ha, bj)
                crop(adir / rel, box, wa, ha, aj)
                lines.append(f"  - r{i} {where}: {bj.relative_to(ROOT)} / {aj.relative_to(ROOT)}")
    for rel in sorted(aset - bset):
        lines.append(f"- **{rel.with_suffix('')}**: 変更後にだけある → {(adir / rel).with_suffix('.jpg').relative_to(ROOT)}")
    for rel in sorted(bset - aset):
        lines.append(f"- **{rel.with_suffix('')}**: 変更前にだけある")
    if same:
        lines += ["", f"変化なし（{len(same)}）: " + ", ".join(same)]
    (out / "report.md").write_text("\n".join(lines) + "\n")
    print(f'{{"report": "{(out / "report.md").relative_to(ROOT)}", "changed": {changed}, "same": {len(same)}}}')


if __name__ == "__main__":
    main()
