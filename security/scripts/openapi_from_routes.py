#!/usr/bin/env python3
"""crates/server/src/main.rs のルートから、ZAP に渡す OpenAPI 3 の骨組み（YAML）を標準出力に書く（標準ライブラリだけ）。

sec-recon は、これに crates/shared の型（body・クエリ）を足して security/out/recon/openapi.yaml にする。
JSON は YAML の一部なので、JSON で書き出す。
"""

from __future__ import annotations

import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(Path(__file__).resolve().parent))
import smoke  # noqa: E402


def main() -> None:
    routes = smoke.parse_routes((ROOT / "crates/server/src/main.rs").read_text(encoding="utf-8"))
    paths: dict[str, dict] = {}
    for method, path in routes:
        if smoke.EXPECT.get((method, path)) == "disabled":
            continue
        sample = smoke.SAMPLE.get((method, path), {})
        op: dict = {"summary": f"{method} /api{path}（{smoke.EXPECT.get((method, path), '?')}）",
                    "responses": {"default": {"description": "応答"}}}
        params = [{"name": n, "in": "path", "required": True, "schema": {"type": "string"},
                   "example": sample.get(n, "1")} for n in ("id", "key") if "{" + n + "}" in path]
        for kv in (sample.get("query") or "").split("&"):
            if "=" in kv:
                k, v = kv.split("=", 1)
                params.append({"name": k, "in": "query", "schema": {"type": "string"}, "example": v})
        if params:
            op["parameters"] = params
        body = sample.get("body")
        if body is not None and method in ("POST", "PUT", "PATCH"):
            op["requestBody"] = {"content": {"application/json": {"example": body}}}
        elif sample.get("raw") is not None:
            op["requestBody"] = {"content": {"application/pdf": {"schema": {"type": "string", "format": "binary"}}}}
        paths.setdefault("/api" + path, {})[method.lower()] = op
    doc = {"openapi": "3.0.3", "info": {"title": "paper-reader（ペネトレーションテスト用の骨組み）", "version": "0"},
           "servers": [{"url": "http://127.0.0.1:18080"}], "paths": paths}
    json.dump(doc, sys.stdout, ensure_ascii=False, indent=1)
    print()


if __name__ == "__main__":
    main()
