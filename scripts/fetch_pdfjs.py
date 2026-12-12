#!/usr/bin/env python3
"""PDF の表示に使う PDF.js（pdfjs-dist）を npm から取り、サーバーが /pdfjs/ で配信する場所に置く。

使い方:
    python3 scripts/fetch_pdfjs.py            # data/pdfjs に置く
    python3 scripts/fetch_pdfjs.py --dir DIR  # 置き場所を変える（.env の PDFJS_DIR と揃える）

- 端末は外部にアクセスしない。Mac でこのスクリプトを一度だけ動かし、サーバーが同一オリジンで配信する
- npm のメタデータの integrity（sha512）で、取ったファイルを確かめてから展開する
- 使うのは build/pdf.min.mjs・build/pdf.worker.min.mjs・web/pdf_viewer.css（文字のレイヤーの見た目）と、
  cmaps/（日本語などの文字の対応表）・standard_fonts/（PDF に埋め込んでいない標準のフォント）だけ。
  後の 2 つが無いと、フォントを埋め込んでいない PDF は代わりのフォントで描かれて字形が崩れ、日本語は欠けることがある
"""

import argparse
import base64
import hashlib
import io
import json
import sys
import tarfile
import urllib.request
from pathlib import Path

VERSION = "4.10.38"
REGISTRY = "https://registry.npmjs.org/pdfjs-dist"
FILES = ["build/pdf.min.mjs", "build/pdf.worker.min.mjs", "web/pdf_viewer.css"]
# 中のファイルをすべて置くディレクトリ（pdf_view.rs の cMapUrl・standardFontDataUrl）
DIRS = ["cmaps/", "standard_fonts/"]


def fetch(url: str) -> bytes:
    req = urllib.request.Request(url, headers={"User-Agent": "paper-reader-fetch-pdfjs"})
    with urllib.request.urlopen(req, timeout=120) as r:
        return r.read()


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--dir", default="data/pdfjs")
    args = ap.parse_args()
    out = Path(args.dir)

    meta = json.loads(fetch(f"{REGISTRY}/{VERSION}"))
    dist = meta["dist"]
    integrity = dist["integrity"]
    if not integrity.startswith("sha512-"):
        sys.exit(f"想定しない integrity です: {integrity}")
    tgz = fetch(dist["tarball"])
    digest = base64.b64encode(hashlib.sha512(tgz).digest()).decode()
    if digest != integrity.removeprefix("sha512-"):
        sys.exit("ダウンロードしたファイルの sha512 が一致しません")

    out.joinpath("build").mkdir(parents=True, exist_ok=True)
    out.joinpath("web").mkdir(parents=True, exist_ok=True)
    with tarfile.open(fileobj=io.BytesIO(tgz), mode="r:gz") as tar:
        for name in FILES:
            member = tar.getmember(f"package/{name}")
            data = tar.extractfile(member)
            if data is None:
                sys.exit(f"{name} を取り出せません")
            out.joinpath(name).write_bytes(data.read())
            print(f"{out / name}")
        for d in DIRS:
            members = [
                m for m in tar.getmembers()
                if m.isfile() and m.name.startswith(f"package/{d}")
                # ディレクトリの外へ書かない（素直なファイル名だけ）
                and "/" not in m.name.removeprefix(f"package/{d}")
                and not m.name.endswith("/..")
            ]
            if not members:
                sys.exit(f"{d} がパッケージにありません")
            out.joinpath(d).mkdir(parents=True, exist_ok=True)
            for m in members:
                name = m.name.removeprefix("package/")
                data = tar.extractfile(m)
                if data is None:
                    sys.exit(f"{name} を取り出せません")
                out.joinpath(name).write_bytes(data.read())
            print(f"{out / d}（{len(members)} ファイル）")
    out.joinpath("VERSION").write_text(VERSION + "\n", encoding="utf-8")
    print(f"PDF.js {VERSION} を {out} に置きました")


if __name__ == "__main__":
    main()
