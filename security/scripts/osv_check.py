#!/usr/bin/env python3
"""Cargo.lock の crates と PDF.js を OSV（https://api.osv.dev）で照会する（cargo-audit / cargo-deny が無くても使える。標準ライブラリだけ）。

- Cargo.lock の crates.io のパッケージ（名前と版）と、scripts/fetch_pdfjs.py が固定している pdfjs-dist（npm）を送る
- 送るのはパッケージ名と版だけ（コードやリポジトリの名前は送らない）
- 結果: security/out/static/osv.json と osv.md。見つかれば終了コード 1、照会できなければ 3

使い方: python3 security/scripts/osv_check.py
"""

from __future__ import annotations

import json
import re
import sys
import tomllib
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "security" / "out" / "static"
API = "https://api.osv.dev/v1"
CRATES_IO = "registry+https://github.com/rust-lang/crates.io-index"


def packages() -> list[dict]:
    lock = tomllib.loads((ROOT / "Cargo.lock").read_text(encoding="utf-8"))
    out = [{"package": {"name": p["name"], "ecosystem": "crates.io"}, "version": p["version"]}
           for p in lock.get("package", []) if p.get("source") == CRATES_IO]
    m = re.search(r'^VERSION\s*=\s*"([^"]+)"', (ROOT / "scripts/fetch_pdfjs.py").read_text(encoding="utf-8"), re.M)
    if m:
        out.append({"package": {"name": "pdfjs-dist", "ecosystem": "npm"}, "version": m.group(1)})
    return out


def post(path: str, body: dict) -> dict:
    req = urllib.request.Request(f"{API}{path}", data=json.dumps(body).encode(), method="POST",
                                 headers={"Content-Type": "application/json", "User-Agent": "paper-reader-security-check"})
    with urllib.request.urlopen(req, timeout=60) as r:  # noqa: S310（宛先は固定）
        return json.load(r)


def get(path: str) -> dict:
    req = urllib.request.Request(f"{API}{path}", headers={"User-Agent": "paper-reader-security-check"})
    with urllib.request.urlopen(req, timeout=60) as r:  # noqa: S310
        return json.load(r)


def main() -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    pkgs = packages()
    found: list[dict] = []
    try:
        for i in range(0, len(pkgs), 500):
            chunk = pkgs[i:i + 500]
            res = post("/querybatch", {"queries": chunk})
            for q, r in zip(chunk, res.get("results", [])):
                for v in r.get("vulns", []) or []:
                    found.append({"name": q["package"]["name"], "ecosystem": q["package"]["ecosystem"],
                                  "version": q["version"], "id": v["id"]})
        for f in found:
            try:
                d = get(f"/vulns/{f['id']}")
                f["summary"] = d.get("summary") or (d.get("details") or "")[:200]
                f["aliases"] = d.get("aliases", [])
                f["withdrawn"] = bool(d.get("withdrawn"))
            except OSError:
                f["summary"] = "（詳細を取得できません）"
    except OSError as e:
        print(f"osv_check: OSV に照会できません: {e}", file=sys.stderr)
        sys.exit(3)
    found = [f for f in found if not f.get("withdrawn")]
    (OUT / "osv.json").write_text(json.dumps({"checked": len(pkgs), "vulns": found}, ensure_ascii=False, indent=1),
                                  encoding="utf-8")
    lines = ["# OSV の照会結果", "", f"- 照会したパッケージ: {len(pkgs)}（Cargo.lock の crates.io と pdfjs-dist）",
             f"- 見つかった脆弱性: {len(found)}", ""]
    if found:
        lines += ["| パッケージ | 版 | ID | 別名 | 概要 |", "|---|---|---|---|---|"]
        lines += [f"| {f['name']} ({f['ecosystem']}) | {f['version']} | {f['id']} | {', '.join(f.get('aliases', []))} | "
                  f"{(f.get('summary') or '').replace('|', '/')} |" for f in found]
    (OUT / "osv.md").write_text("\n".join(lines) + "\n", encoding="utf-8")
    print("\n".join(lines))
    sys.exit(1 if found else 0)


if __name__ == "__main__":
    main()
