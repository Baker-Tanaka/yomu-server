#!/usr/bin/env python3
"""ペネトレーションテスト用の偽の OpenAI 互換 LLM（標準ライブラリだけ）。

security/target.sh が 127.0.0.1 の別ポートで起動し、テスト用サーバーの LLM_BASE_URL に指定する。
本物の LLM（Ollama 127.0.0.1:11434）には触れない。

- GET  /v1/models             … LLM_MODEL と埋め込みモデルの名前を返す
- POST /v1/chat/completions   … stream なら SSE（delta）、そうでなければ message。
                                response_format が json_schema なら、スキーマを満たす最小の JSON を返す
- POST /v1/embeddings         … 入力の SHA-256 から作った決まった 16 次元のベクトル
- 受け取ったプロンプトの先頭は security/out/target/mock_llm.log に書く（プロンプトインジェクションの経路を調べる用）

使い方: python3 security/mock_llm.py --port 18089 --model mock-model [--log path]
"""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import sys
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

REPLY = (
    "## 和訳\nこれはテスト用の偽の LLM の応答です。\n\n"
    "## 文構造\nS + V + O（第3文型）\n\n"
    "## 文法ポイント\n- 偽の解説です。本物の LLM ではありません。\n"
)


def minimal(schema: dict) -> object:
    """JSON Schema を満たす最小の値（enum は先頭、文字列は短い日本語）。"""
    if not isinstance(schema, dict):
        return None
    if "enum" in schema and schema["enum"]:
        return schema["enum"][0]
    if "const" in schema:
        return schema["const"]
    for key in ("anyOf", "oneOf"):
        if schema.get(key):
            return minimal(schema[key][0])
    t = schema.get("type")
    if isinstance(t, list):
        t = next((x for x in t if x != "null"), "null")
    if t == "object":
        props = schema.get("properties", {})
        req = schema.get("required", list(props))
        return {k: minimal(props[k]) for k in req if k in props}
    if t == "array":
        n = schema.get("minItems", 0)
        return [minimal(schema.get("items", {})) for _ in range(n)]
    if t == "string":
        return "テスト"
    if t in ("integer", "number"):
        return schema.get("minimum", 0)
    if t == "boolean":
        return False
    return None


def embedding(text: str, dims: int = 16) -> list[float]:
    digest = hashlib.sha256(text.encode("utf-8")).digest()
    v = [(digest[i % len(digest)] - 128) / 128.0 for i in range(dims)]
    norm = math.sqrt(sum(x * x for x in v)) or 1.0
    return [x / norm for x in v]


class Handler(BaseHTTPRequestHandler):
    server_version = "mock-llm/1"
    model = "mock-model"
    log_path: Path | None = None

    def log_message(self, fmt: str, *args: object) -> None:  # 標準エラーを汚さない
        pass

    def send_json(self, obj: object, status: int = 200) -> None:
        body = json.dumps(obj, ensure_ascii=False).encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def read_json(self) -> dict:
        n = int(self.headers.get("Content-Length") or 0)
        if n > 8 * 1024 * 1024:
            return {}
        try:
            return json.loads(self.rfile.read(n) or b"{}")
        except json.JSONDecodeError:
            return {}

    def record(self, kind: str, payload: object) -> None:
        if not self.log_path:
            return
        try:
            with self.log_path.open("a", encoding="utf-8") as f:
                f.write(json.dumps({"at": int(time.time()), "kind": kind, "body": payload},
                                   ensure_ascii=False)[:20000] + "\n")
        except OSError:
            pass

    def do_GET(self) -> None:  # noqa: N802
        if self.path.rstrip("/").endswith("/models"):
            self.send_json({"object": "list", "data": [
                {"id": self.model, "object": "model"},
                {"id": "mock-embed", "object": "model"},
            ]})
        else:
            self.send_json({"error": {"message": "not found"}}, 404)

    def do_POST(self) -> None:  # noqa: N802
        req = self.read_json()
        if self.path.endswith("/embeddings"):
            inputs = req.get("input", [])
            if isinstance(inputs, str):
                inputs = [inputs]
            self.record("embeddings", {"n": len(inputs)})
            self.send_json({"object": "list", "model": req.get("model"), "data": [
                {"object": "embedding", "index": i, "embedding": embedding(str(t))}
                for i, t in enumerate(inputs)
            ]})
            return
        if not self.path.endswith("/chat/completions"):
            self.send_json({"error": {"message": "not found"}}, 404)
            return
        self.record("chat", {"messages": req.get("messages"), "response_format": req.get("response_format")})
        fmt = req.get("response_format") or {}
        if fmt.get("type") == "json_schema":
            content = json.dumps(minimal(fmt.get("json_schema", {}).get("schema", {})), ensure_ascii=False)
        elif fmt.get("type") == "json_object":
            content = "{}"
        else:
            content = REPLY
        if req.get("stream"):
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.send_header("Cache-Control", "no-cache")
            self.end_headers()
            chunks = [content[i:i + 40] for i in range(0, len(content), 40)] or [""]
            try:
                for c in chunks:
                    ev = {"choices": [{"index": 0, "delta": {"content": c}, "finish_reason": None}]}
                    self.wfile.write(f"data: {json.dumps(ev, ensure_ascii=False)}\n\n".encode("utf-8"))
                    self.wfile.flush()
                done = {"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}],
                        "usage": {"prompt_tokens": 1, "completion_tokens": 1}}
                self.wfile.write(f"data: {json.dumps(done)}\n\ndata: [DONE]\n\n".encode("utf-8"))
                self.wfile.flush()
            except (BrokenPipeError, ConnectionResetError):
                pass
            return
        self.send_json({
            "id": "mock", "object": "chat.completion", "model": self.model,
            "choices": [{"index": 0, "message": {"role": "assistant", "content": content}, "finish_reason": "stop"}],
            "usage": {"prompt_tokens": 1, "completion_tokens": 1},
        })


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--port", type=int, default=18089)
    ap.add_argument("--model", default="mock-model")
    ap.add_argument("--log")
    a = ap.parse_args()
    if a.port in (8080, 11434):
        sys.exit("mock_llm: 本番のポート（8080・11434）は使えません")
    Handler.model = a.model
    Handler.log_path = Path(a.log) if a.log else None
    srv = ThreadingHTTPServer(("127.0.0.1", a.port), Handler)
    print(f"mock_llm: http://127.0.0.1:{a.port}/v1 model={a.model}", flush=True)
    try:
        srv.serve_forever()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
