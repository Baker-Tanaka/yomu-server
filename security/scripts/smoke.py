#!/usr/bin/env python3
"""ペネトレーションテストの土台: 認可の表・利用者どうしの分離・既知の弱点の回帰テスト（標準ライブラリだけ）。

security/target.sh start で立てたテスト用サーバー（127.0.0.1:18080）にだけ向ける。127.0.0.1 / localhost 以外と、
本番のポート（8080・11434）には向けられない。

- 利用者: admin（管理者）・alice・bob（一般）と、試験用の lockvictim・resetme・resetadmin を作る。
  パスワードは乱数で作り security/out/target/accounts.json に置く（DB を作り直したら作り直す）
- 認可の表: crates/server/src/main.rs のルートを読み、すべての「メソッド × パス」に期待（public / login / admin / disabled）を
  決めて、未ログイン・一般・管理者で叩く。表に無いルートがあれば失敗にする（新しい API を足したら、ここにも足す）
- 分離: alice の単語帳・後で読む・ライブラリ・履歴・知識・設定・PDF・フィードバックが bob から見えず、消せないこと
- 回帰: Host の検証・別サイトからの書き込み・防御ヘッダー・ログインのロック（並列）・パスワード再設定とセッション・
  dev 機能が無効・SSRF の入口・外へ取りに行かないこと など

使い方: python3 security/scripts/smoke.py [--base http://127.0.0.1:18080] [--only authz,isolation,regression]
結果: 画面の表と security/out/smoke/results.{json,md}。失敗があれば終了コード 1
"""

from __future__ import annotations

import argparse
import http.client
import json
import re
import secrets
import sys
import threading
import time
import urllib.parse
from dataclasses import dataclass, field
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "security" / "out"
ACCOUNTS = OUT / "target" / "accounts.json"
FORBIDDEN_PORTS = {8080, 11434}
MARK = "alicemark" + secrets.token_hex(3)


# ───────────── HTTP ─────────────


@dataclass
class Resp:
    status: int
    headers: dict[str, str]
    body: bytes
    set_cookies: list[str] = field(default_factory=list)

    def json(self) -> object:
        try:
            return json.loads(self.body or b"null")
        except json.JSONDecodeError:
            return None

    @property
    def text(self) -> str:
        return self.body.decode("utf-8", "replace")


class Client:
    def __init__(self, base: str, name: str = "anon") -> None:
        u = urllib.parse.urlsplit(base)
        self.host, self.port = u.hostname or "", u.port or 80
        self.name = name
        self.cookie: str | None = None

    def request(self, method: str, path: str, body: object = None, *, raw: bytes | None = None,
                headers: dict[str, str] | None = None, timeout: float = 30) -> Resp:
        h = {"Accept": "application/json"}
        data = raw
        if body is not None:
            data = json.dumps(body).encode("utf-8")
            h["Content-Type"] = "application/json"
        if self.cookie:
            h["Cookie"] = f"pr_session={self.cookie}"
        h.update(headers or {})
        conn = http.client.HTTPConnection(self.host, self.port, timeout=timeout)
        try:
            conn.request(method, path, body=data, headers=h)
            r = conn.getresponse()
            payload = r.read()
            cookies = [v for k, v in r.getheaders() if k.lower() == "set-cookie"]
            hdrs = {k.lower(): v for k, v in r.getheaders()}
        finally:
            conn.close()
        for c in cookies:
            m = re.match(r"pr_session=([^;]*)", c)
            if m:
                self.cookie = m.group(1) or None
        return Resp(r.status, hdrs, payload, cookies)

    def login(self, name: str, password: str) -> Resp:
        return self.request("POST", "/api/auth/login", {"name": name, "password": password})


# ───────────── 結果 ─────────────


@dataclass
class Result:
    group: str
    name: str
    ok: bool
    detail: str = ""


RESULTS: list[Result] = []


def check(group: str, name: str, ok: bool, detail: str = "") -> bool:
    RESULTS.append(Result(group, name, bool(ok), detail))
    mark = "OK  " if ok else "FAIL"
    print(f"  [{mark}] {name}" + (f" — {detail}" if detail and not ok else ""))
    return bool(ok)


# ───────────── 準備 ─────────────


def guard_base(base: str) -> str:
    u = urllib.parse.urlsplit(base)
    if u.scheme != "http" or u.hostname not in ("127.0.0.1", "localhost"):
        sys.exit("smoke.py: 127.0.0.1 / localhost の http 以外には向けません")
    if (u.port or 80) in FORBIDDEN_PORTS:
        sys.exit("smoke.py: 本番のポート（8080・11434）には向けません")
    return f"http://{u.hostname}:{u.port or 80}"


USERS = {
    # 名前: 管理者か
    "admin": True,
    "alice": False,
    "bob": False,
    "lockvictim": False,
    "resetme": False,
    "resetadmin": True,
}


def prepare_accounts(base: str) -> dict[str, dict]:
    anon = Client(base)
    me = anon.request("GET", "/api/auth/me").json() or {}
    accounts: dict[str, dict] = {}
    if ACCOUNTS.exists():
        accounts = json.loads(ACCOUNTS.read_text(encoding="utf-8"))
    if me.get("setup_required"):
        accounts = {n: {"password": "pt-" + secrets.token_urlsafe(18), "admin": a} for n, a in USERS.items()}
        admin = Client(base, "admin")
        r = admin.request("POST", "/api/auth/setup", {"name": "admin", "password": accounts["admin"]["password"]})
        if r.status != 200:
            sys.exit(f"smoke.py: 最初の管理者を作れません（HTTP {r.status}: {r.text[:200]}）")
        for name, info in accounts.items():
            if name == "admin":
                continue
            r = admin.request("POST", "/api/users", {"name": name, "password": info["password"], "admin": info["admin"]})
            if r.status != 200:
                sys.exit(f"smoke.py: 利用者 {name} を作れません（HTTP {r.status}: {r.text[:200]}）")
        ACCOUNTS.parent.mkdir(parents=True, exist_ok=True)
        ACCOUNTS.write_text(json.dumps(accounts, indent=1), encoding="utf-8")
        ACCOUNTS.chmod(0o600)
    elif not accounts:
        sys.exit("smoke.py: 利用者はいるのに accounts.json がありません。security/target.sh stop → start で DB を作り直してください")
    # id を引く
    admin = Client(base, "admin")
    if admin.login("admin", accounts["admin"]["password"]).status != 200:
        sys.exit("smoke.py: admin でログインできません。security/target.sh stop → start で DB を作り直してください")
    users = admin.request("GET", "/api/users").json() or {}
    for u in users.get("users", []):
        if u["name"] in accounts:
            accounts[u["name"]]["id"] = u["id"]
    return accounts


def session(base: str, accounts: dict, name: str) -> Client:
    c = Client(base, name)
    r = c.login(name, accounts[name]["password"])
    if r.status != 200:
        sys.exit(f"smoke.py: {name} でログインできません（HTTP {r.status}: {r.text[:200]}）")
    return c


# ───────────── 認可の表 ─────────────

# アクセスの種類: public（ログイン不要）/ login（ログインした誰でも）/ admin（管理者だけ）/ disabled（機能が無効で 404）/
# scoped（ログインが要り、範囲の外の人は 403 か 404）/ local（ログインの代わりに合言葉を確かめる。知らなければ 404）。
# main.rs のルートはすべてここに載せる（載っていない・ここにしか無いルートがあれば失敗にする）
EXPECT: dict[tuple[str, str], str] = {
    ("GET", "/health"): "public",
    ("GET", "/auth/me"): "public",
    ("POST", "/auth/login"): "public",
    ("POST", "/auth/logout"): "public",
    ("POST", "/auth/setup"): "public",
    ("POST", "/admin/reload-grammar"): "public",
    ("POST", "/auth/password"): "login",
    ("GET", "/users"): "admin",
    ("POST", "/users"): "admin",
    ("POST", "/users/{id}"): "admin",
    ("DELETE", "/users/{id}"): "admin",
    ("GET", "/feedback"): "login",
    ("POST", "/feedback"): "login",
    ("POST", "/feedback/preview"): "login",
    ("GET", "/paper"): "login",
    ("GET", "/papers"): "login",
    ("DELETE", "/papers"): "login",
    ("GET", "/paper-asset"): "login",
    ("PUT", "/bookmark"): "login",
    ("DELETE", "/bookmark"): "login",
    ("GET", "/read-later"): "login",
    ("PUT", "/read-later"): "login",
    ("DELETE", "/read-later"): "login",
    ("GET", "/my-library"): "login",
    ("PUT", "/my-library"): "login",
    ("DELETE", "/my-library"): "login",
    ("PUT", "/tags"): "login",
    ("PUT", "/tags/note"): "login",
    ("GET", "/shares"): "login",
    ("PUT", "/shares"): "login",
    ("DELETE", "/shares"): "login",
    ("GET", "/settings"): "login",
    ("PUT", "/settings"): "login",
    ("GET", "/library"): "login",
    ("PUT", "/library"): "login",
    ("DELETE", "/library"): "login",
    ("GET", "/library/citations"): "login",
    ("POST", "/library/queries"): "login",
    ("POST", "/library/auto-search"): "login",
    ("POST", "/library/investigate"): "login",
    ("GET", "/dict"): "login",
    ("POST", "/dict/ai"): "login",
    ("GET", "/words"): "login",
    ("POST", "/words"): "login",
    ("POST", "/words/delete"): "login",
    ("POST", "/words/prune"): "login",
    ("GET", "/ranking"): "login",
    ("POST", "/ranking/reset"): "login",
    ("GET", "/search"): "login",
    ("POST", "/explain"): "login",
    ("POST", "/chat"): "login",
    ("GET", "/knowledge"): "login",
    ("POST", "/knowledge"): "login",
    ("DELETE", "/knowledge"): "login",
    ("GET", "/history"): "login",
    ("POST", "/history"): "login",
    ("DELETE", "/history/{id}"): "login",
    ("GET", "/grammar-tags"): "login",
    ("GET", "/pdfs"): "login",
    ("POST", "/pdfs"): "login",
    ("POST", "/pdfs/{id}"): "login",
    ("DELETE", "/pdfs/{id}"): "login",
    ("GET", "/pdfs/{id}/file"): "login",
    ("POST", "/pdfs/shared/{key}"): "login",
    ("GET", "/issues"): "login",
    ("GET", "/issue-tracker"): "login",
    ("PUT", "/issue-tracker"): "admin",
    ("GET", "/issue-accounts"): "login",
    ("PUT", "/issue-accounts"): "login",
    ("DELETE", "/issue-accounts"): "login",
    ("POST", "/papers/delete"): "login",
    ("POST", "/my-library/delete"): "login",
    ("GET", "/notes"): "login",
    ("PUT", "/notes"): "login",
    ("POST", "/import"): "login",
    ("GET", "/dashboard"): "admin",
    ("GET", "/audit"): "admin",
    ("PUT", "/audit"): "admin",
    ("GET", "/audit/csv"): "admin",
    ("GET", "/secrecy"): "login",
    ("PUT", "/secrecy"): "login",
    ("GET", "/glossary"): "login",
    ("POST", "/glossary"): "login",
    ("POST", "/glossary/import"): "login",
    ("DELETE", "/glossary/{id}"): "login",
    ("GET", "/passages"): "login",
    ("PUT", "/passages"): "login",
    ("GET", "/card"): "login",
    ("POST", "/card"): "login",
    ("GET", "/groups/{id}/comments"): "scoped",
    ("POST", "/groups/{id}/comments"): "scoped",
    ("DELETE", "/groups/{id}/comments/{comment_id}"): "scoped",
    ("GET", "/groups/{id}/discussions"): "scoped",
    ("GET", "/watches"): "login",
    ("POST", "/watches"): "login",
    ("POST", "/watches/seen"): "login",
    ("PUT", "/watches/{id}"): "login",
    ("DELETE", "/watches/{id}"): "login",
    ("PUT", "/watches/{id}/mute"): "login",
    ("POST", "/watches/{id}/check"): "login",
    ("GET", "/layout-translate"): "login",
    ("POST", "/pdfs/{id}/layout-translate"): "login",
    ("POST", "/jobs/llm/{token}/chat/completions"): "local",
    ("GET", "/agent/settings"): "login",
    ("PUT", "/agent/settings"): "login",
    ("PUT", "/agent/policy"): "admin",
    ("POST", "/agent/call"): "login",
    ("POST", "/agent/draft"): "login",
    ("GET", "/agent/research"): "login",
    ("DELETE", "/agent/research/{id}"): "login",
    ("POST", "/agent/research/{id}/undo"): "login",
    ("GET", "/ask"): "login",
    ("POST", "/ask"): "login",
    ("GET", "/translation"): "login",
    ("POST", "/translation"): "login",
    ("POST", "/translation/block"): "login",
    ("POST", "/figure"): "login",
    ("POST", "/claim"): "login",
    ("GET", "/biblio"): "login",
    ("PUT", "/biblio"): "login",
    ("GET", "/export/references"): "login",
    ("POST", "/import/references"): "login",
    ("GET", "/doi"): "login",
    ("POST", "/doi/import"): "login",
    ("PUT", "/share-policy"): "admin",
    ("PUT", "/groups/{id}/policy"): "scoped",
    ("GET", "/backup"): "admin",
    ("PUT", "/backup"): "admin",
    ("POST", "/backup/run"): "admin",
    ("GET", "/groups"): "login",
    ("POST", "/groups"): "admin",
    ("POST", "/groups/{id}"): "scoped",
    ("DELETE", "/groups/{id}"): "admin",
    ("PUT", "/groups/{id}/members"): "scoped",
    ("DELETE", "/groups/{id}/members"): "scoped",
    ("GET", "/groups/{id}/links"): "scoped",
    ("POST", "/groups/{id}/links"): "scoped",
    ("DELETE", "/groups/{id}/links/{link_id}"): "scoped",
    ("GET", "/members"): "scoped",
    ("GET", "/lineage"): "login",
    ("POST", "/lineage"): "login",
    ("POST", "/lineage/generate"): "login",
    ("GET", "/lineage/{id}"): "login",
    ("POST", "/lineage/{id}"): "login",
    ("DELETE", "/lineage/{id}"): "login",
    ("GET", "/library/trees"): "login",
    ("POST", "/library/trees"): "login",
    ("POST", "/library/trees/{id}"): "login",
    ("DELETE", "/library/trees/{id}"): "login",
    ("GET", "/sheaves"): "login",
    ("POST", "/sheaves"): "login",
    ("GET", "/sheaves/{id}"): "login",
    ("POST", "/sheaves/{id}"): "login",
    ("DELETE", "/sheaves/{id}"): "login",
    ("PUT", "/sheaves/{id}/body"): "login",
    ("GET", "/sheaves/{id}/chat"): "login",
    ("POST", "/sheaves/{id}/chat"): "login",
    ("DELETE", "/sheaves/{id}/chat"): "login",
    ("GET", "/sheaves/{id}/runs"): "login",
    ("POST", "/sheaves/{id}/runs"): "login",
    ("GET", "/agent/seen"): "login",
    ("GET", "/agent/copilot"): "login",
    ("PUT", "/agent/copilot"): "login",
    ("DELETE", "/agent/copilot"): "login",
    ("POST", "/sheaves/{id}/runs/{run}/stop"): "login",
    ("GET", "/paper/body"): "login",
    ("DELETE", "/sheaves/{id}/draft"): "login",
    ("POST", "/sheaves/{id}/draft/apply"): "login",
    ("POST", "/sheaves/{id}/draft/revise"): "login",
    ("POST", "/sheaves/{id}/draft/restore"): "login",
    ("POST", "/library/move"): "login",
    ("POST", "/pdfs/{id}/open"): "login",
    ("POST", "/issues/import"): "login",
    ("GET", "/stored-issues"): "login",
    ("DELETE", "/stored-issues"): "login",
}

# 叩くときの中身（無ければ空）。危険な操作（ログアウトなど）はここで無害にする
SAMPLE: dict[tuple[str, str], dict] = {
    ("GET", "/paper"): {"query": "url=https://arxiv.org/abs/2401.00001"},
    ("DELETE", "/papers"): {"query": "id=2401.99999"},
    ("GET", "/paper-asset"): {"query": "url=https://arxiv.org/html/2401.00001/x1.png"},
    ("PUT", "/bookmark"): {"body": {"paper_id": "2401.99999", "block": 0, "snippet": "x"}},
    ("DELETE", "/bookmark"): {"query": "paper_id=2401.99999"},
    ("PUT", "/read-later"): {"body": {"paper_id": "2401.99999", "title": "authz"}},
    ("DELETE", "/read-later"): {"query": "paper_id=2401.99999"},
    ("PUT", "/my-library"): {"body": {"paper_id": "2401.99999", "title": "authz"}},
    ("DELETE", "/my-library"): {"query": "paper_id=2401.99999"},
    ("PUT", "/tags"): {"body": {"key": "2401.99999", "tags": ["authz"]}},
    ("PUT", "/tags/note"): {"body": {"tag": "authz", "description": "認可の表のテスト"}},
    ("PUT", "/shares"): {"body": {"kind": "paper", "ref_id": "2401.99999", "title": "authz", "listed": False}},
    ("DELETE", "/shares"): {"query": "id=999999"},
    ("PUT", "/settings"): {"body": None},  # GET の結果をそのまま戻す（下で埋める）
    ("PUT", "/library"): {"body": {"paper_id": "2401.99999", "title": "authz"}},
    ("DELETE", "/library"): {"query": "paper_id=2401.99999"},
    ("GET", "/library/citations"): {"query": "paper_id=2401.99999"},
    ("POST", "/library/queries"): {"body": {"text": "graph neural networks"}},
    ("POST", "/library/auto-search"): {"body": {}},
    ("POST", "/library/investigate"): {"body": {"paper_id": "2401.99999", "title": "t", "abstract": "a"}},
    ("GET", "/dict"): {"query": "word=test"},
    ("POST", "/dict/ai"): {"body": {"word": "testword"}},
    ("POST", "/words"): {"body": {"word": "authzword", "meanings": "テスト"}},
    ("POST", "/words/delete"): {"body": {"words": ["authzword"]}},
    ("POST", "/words/prune"): {"body": {"count": 0}},
    ("POST", "/ranking/reset"): {"body": {"since": 0}},
    ("GET", "/search"): {"query": "q=transformer"},
    ("POST", "/explain"): {"body": {"mode": "word", "text": "test", "context": "This is a test."}},
    ("POST", "/chat"): {"body": {"mode": "word", "text": "test", "context": "", "explanation": "x",
                                 "messages": [{"role": "user", "content": "?"}]}},
    ("POST", "/knowledge"): {"body": {"mode": "word", "text": "authz", "explanation": "x"}},
    ("DELETE", "/knowledge"): {"query": "id=999999"},
    ("POST", "/history"): {"body": {"paper_id": "2401.99999", "paper_title": "t", "mode": "word", "text": "authz"}},
    ("DELETE", "/history/{id}"): {"id": "999999"},
    ("POST", "/feedback"): {"body": {"title": "authz", "body": "認可の表のテスト", "labels": []}},
    ("POST", "/feedback/preview"): {"body": {"title": "", "body": "認可の表のテスト", "rewrite": False}},
    ("POST", "/pdfs"): {"query": "name=authz.pdf", "raw": b"%PDF-1.4\nauthz\n%%EOF\n"},
    ("POST", "/pdfs/{id}"): {"id": "999999", "body": {"title": "x"}},
    ("DELETE", "/pdfs/{id}"): {"id": "999999"},
    ("GET", "/pdfs/{id}/file"): {"id": "999999"},
    ("POST", "/pdfs/shared/{key}"): {"key": "0" * 64},
    ("POST", "/auth/login"): {"body": {"name": "nobody", "password": "wrongwrong"}},
    ("POST", "/auth/setup"): {"body": {"name": "x", "password": "password1234"}},
    ("POST", "/auth/password"): {"body": {"current": "wrong-password", "new": "new-password-123"}},
    ("POST", "/users"): {"body": None},  # 下で使い捨ての利用者にする
    ("POST", "/users/{id}"): {"body": {"admin": False}},
    ("DELETE", "/users/{id}"): {},
    ("GET", "/issues"): {"query": "state=open&page=1"},
    # 送り先を「使わない」にするだけ（無害）
    ("PUT", "/issue-tracker"): {"body": {"provider": None, "repo": "", "gitlab_url": ""}},
    # Issue の API はプロキシを使わないので、外へ出ないよう、形の正しくないトークンで送って 400（ハンドラまでは届く）にする
    ("PUT", "/issue-accounts"): {"body": {"provider": "github", "token": "not a token"}},
    ("DELETE", "/issue-accounts"): {"query": "provider=github"},
}


def parse_routes(main_rs: str) -> list[tuple[str, str]]:
    """main.rs の .route("/path", get(..).post(..)) から（メソッド, パス）を取り出す。"""
    out: list[tuple[str, str]] = []
    for m in re.finditer(r'\.route\(\s*"([^"]+)"\s*,', main_rs):
        path = m.group(1)
        rest = main_rs[m.end():]
        stop = re.search(r"\.route\(|\.merge\(|\.fallback|\n\s*\}|;", rest)
        seg = rest[: stop.start()] if stop else rest
        for meth in re.findall(r"\b(get|post|put|delete|patch)\(", seg):
            out.append((meth.upper(), path))
    # 重複を除く（同じルートを 2 か所で書くことは無いはず）
    seen: list[tuple[str, str]] = []
    for r in out:
        if r not in seen:
            seen.append(r)
    return seen


def reached(r: Resp) -> bool:
    """認可の手前で止められずにハンドラまで届いたか。
    未ログインの 401（「ログインしてください」）と 403 は止められた、500 はサーバーの不具合とみなす。
    502 / 503（外へ出られない・辞書が無い）や 400 / 404 は、ハンドラが判断した結果なので「届いた」とする。"""
    blocked_by_login = r.status == 401 and "ログインしてください" in r.text
    return not blocked_by_login and r.status != 403 and r.status != 500


def access_of(route: tuple[str, str]) -> str:
    return EXPECT.get(route, "unknown")


def call(c: Client, method: str, path: str, sample: dict) -> Resp:
    p = path
    for key in ("id", "key", "comment_id", "link_id", "run", "token"):
        p = p.replace("{" + key + "}", str(sample.get(key, "999999")))
    url = "/api" + p
    if sample.get("query"):
        url += "?" + sample["query"]
    if sample.get("raw") is not None:
        return c.request(method, url, raw=sample["raw"], headers={"Content-Type": "application/pdf"})
    return c.request(method, url, sample.get("body"))


def run_authz(base: str, accounts: dict) -> None:
    print("\n== 認可の表（全 API × 未ログイン・一般・管理者）")
    routes = parse_routes((ROOT / "crates/server/src/main.rs").read_text(encoding="utf-8"))
    check("authz", f"main.rs からルートを読めた（{len(routes)} 件）", len(routes) >= 40, f"{len(routes)} 件")
    missing = [r for r in routes if r not in EXPECT]
    check("authz", "main.rs のルートがすべて認可の表に載っている", not missing,
          "表に足す: " + ", ".join(f"{m} {p}" for m, p in missing))
    stale = [r for r in EXPECT if r not in routes]
    check("authz", "認可の表に、もう無いルートが残っていない", not stale,
          "表から消す: " + ", ".join(f"{m} {p}" for m, p in stale))

    anon = Client(base, "anon")
    user = session(base, accounts, "alice")
    admin = session(base, accounts, "admin")
    settings = user.request("GET", "/api/settings").json()
    SAMPLE[("PUT", "/settings")] = {"body": settings}

    for route in routes:
        method, path = route
        kind = access_of(route)
        sample = dict(SAMPLE.get(route, {}))
        label = f"{method} /api{path}"
        if route == ("POST", "/auth/logout"):
            # ログアウトは使い捨てのセッションで（未ログインでも 200）
            r = anon.request("POST", "/api/auth/logout")
            check("authz", f"{label} 未ログイン → 200", r.status == 200, f"HTTP {r.status}")
            continue
        if kind == "public":
            r = call(anon, method, path, sample)
            ok = reached(r)
            if route == ("POST", "/auth/setup"):
                ok = r.status == 409  # 利用者がいれば作れない
            check("authz", f"{label} 未ログイン → 通る（{r.status}）", ok, f"HTTP {r.status} {r.text[:120]}")
            continue
        if kind == "local":
            r = call(anon, method, path, sample)
            check("authz", f"{label} 合言葉なし → 404", r.status == 404, f"HTTP {r.status}")
            continue
        r = call(anon, method, path, sample)
        check("authz", f"{label} 未ログイン → 401", r.status == 401 and "ログインしてください" in r.text,
              f"HTTP {r.status}")
        if kind == "admin":
            if route == ("POST", "/users"):
                sample["body"] = {"name": "tmp" + secrets.token_hex(3), "password": "password-" + secrets.token_hex(4)}
            if route in (("POST", "/users/{id}"), ("DELETE", "/users/{id}")):
                tmp = admin.request("POST", "/api/users",
                                    {"name": "tmp" + secrets.token_hex(3), "password": "password-" + secrets.token_hex(4)}).json()
                sample["id"] = str((tmp or {}).get("id", 999999))
            r = call(user, method, path, sample)
            check("authz", f"{label} 一般 → 403", r.status == 403 and "アドミンだけ" in r.text, f"HTTP {r.status} {r.text[:120]}")
            r = call(admin, method, path, sample)
            check("authz", f"{label} 管理者 → 通る（{r.status}）", reached(r),
                  f"HTTP {r.status} {r.text[:120]}")
        elif kind == "unknown":
            continue  # 上の「表に載っている」で失敗にしてある
        elif kind == "scoped":
            r = call(user, method, path, sample)
            check("authz", f"{label} メンバーでない人 → 断る（{r.status}）", r.status in (400, 403, 404),
                  f"HTTP {r.status} {r.text[:120]}")
        elif kind == "disabled":
            for who, c in (("一般", user), ("管理者", admin)):
                r = call(c, method, path, sample)
                check("authz", f"{label} {who} → 404（無効）", r.status == 404, f"HTTP {r.status}")
        else:
            for who, c in (("一般", user), ("管理者", admin)):
                r = call(c, method, path, sample)
                check("authz", f"{label} {who} → 通る（{r.status}）", reached(r),
                      f"HTTP {r.status} {r.text[:160]}")


# ───────────── 利用者どうしの分離 ─────────────


def has_mark(r: Resp) -> bool:
    return MARK in r.text


def run_isolation(base: str, accounts: dict) -> None:
    print(f"\n== 利用者どうしの分離（alice の印: {MARK}）")
    alice = session(base, accounts, "alice")
    bob = session(base, accounts, "bob")
    carol = session(base, accounts, "resetme")  # 第三者

    # 単語帳
    alice.request("POST", "/api/words", {"word": MARK, "meanings": "テスト"})
    check("isolation", "単語帳: alice には見える", has_mark(alice.request("GET", "/api/words")))
    check("isolation", "単語帳: bob には見えない", not has_mark(bob.request("GET", "/api/words")))
    bob.request("POST", "/api/words/delete", {"words": [MARK]})
    check("isolation", "単語帳: bob が消しても alice のは残る", has_mark(alice.request("GET", "/api/words")))

    # 後で読む
    alice.request("PUT", "/api/read-later", {"paper_id": "2401.00011", "title": MARK})
    check("isolation", "後で読む: alice には見える", has_mark(alice.request("GET", "/api/read-later")))
    check("isolation", "後で読む: bob には見えない", not has_mark(bob.request("GET", "/api/read-later")))
    bob.request("DELETE", "/api/read-later?paper_id=2401.00011")
    check("isolation", "後で読む: bob が消しても alice のは残る", has_mark(alice.request("GET", "/api/read-later")))

    # 論文ライブラリ
    alice.request("PUT", "/api/library", {"paper_id": "2401.00012", "title": MARK})
    check("isolation", "ライブラリ: alice には見える", has_mark(alice.request("GET", "/api/library")))
    check("isolation", "ライブラリ: bob には見えない", not has_mark(bob.request("GET", "/api/library")))
    bob.request("DELETE", "/api/library?paper_id=2401.00012")
    check("isolation", "ライブラリ: bob が消しても alice のは残る", has_mark(alice.request("GET", "/api/library")))

    # 履歴
    alice.request("POST", "/api/history", {"paper_id": "2401.00013", "paper_title": MARK, "mode": "sentence",
                                           "text": f"{MARK} is a sentence."})
    hist = alice.request("GET", "/api/history").json() or {}
    hid = next((e["id"] for e in hist.get("entries", []) if MARK in json.dumps(e)), None)
    check("isolation", "履歴: alice には見える", hid is not None)
    check("isolation", "履歴: bob には見えない", not has_mark(bob.request("GET", "/api/history")))
    if hid is not None:
        r = bob.request("DELETE", f"/api/history/{hid}")
        check("isolation", "履歴: bob は alice の id で消せない", has_mark(alice.request("GET", "/api/history")),
              f"bob の DELETE は HTTP {r.status}")

    # Sheaf（問い・下書き・質問・AI の作業）
    made = alice.request("POST", "/api/sheaves", {"name": MARK}).json() or {}
    sid = next((x["id"] for x in made.get("sheaves", []) if x.get("name") == MARK), None)
    check("isolation", "Sheaf: alice が作れる", sid is not None, str(made)[:160])
    if sid is not None:
        check("isolation", "Sheaf: bob の一覧に出ない", not has_mark(bob.request("GET", "/api/sheaves")))
        body = {"rev": 0, "body": {"question": "x", "conclusion": "", "open_points": [], "columns": [], "cells": []}}
        for method, path, b in [
            ("GET", "", None), ("POST", "", {"name": "stolen"}), ("DELETE", "", None), ("PUT", "/body", body),
            ("GET", "/chat", None), ("POST", "/chat", {"question": "x"}), ("POST", "/runs", {}),
            ("POST", "/runs", {"engine": "copilot", "consent": True}), ("POST", "/runs/1/stop", None),
            ("POST", "/draft/apply", {"seq": 0}), ("POST", "/draft/revise", {"request": "x"}),
            ("POST", "/draft/restore", {"revision": 1}), ("DELETE", "/draft", None),
        ]:
            r = bob.request(method, f"/api/sheaves/{sid}{path}", b)
            check("isolation", f"Sheaf: bob は {method} {path or '/'} で触れない（{r.status}）",
                  r.status in (400, 403, 404) and not has_mark(r), f"HTTP {r.status} {r.text[:120]}")
        r = bob.request("GET", f"/api/sheaves/{sid}/runs")
        check("isolation", "Sheaf: bob に alice の作業は見えない", (r.json() or {}).get("runs", []) == [], r.text[:120])
        for tool in ("yomu_read_sheaf", "yomu_find_papers", "yomu_ask"):
            for given in (sid, str(sid)):
                r = bob.request("POST", "/api/agent/call",
                                {"tool": tool, "ai": "x", "args": {"sheaf_id": given, "question": "x", "query": "x"}})
                check("isolation", f"AI エージェント: bob の {tool} は alice の Sheaf（{type(given).__name__}）を読めない",
                      not has_mark(r) and r.status != 200, f"HTTP {r.status} {r.text[:120]}")
        check("isolation", "Sheaf: alice のものは残る", has_mark(alice.request("GET", "/api/sheaves")))

    # 論文グラフのツリー・メモ・新着・用語集
    made = alice.request("POST", "/api/library/trees", {"name": MARK, "groups": []})
    check("isolation", "ツリー: bob の一覧に出ない", not has_mark(bob.request("GET", "/api/library/trees")), made.text[:120])
    alice.request("PUT", "/api/notes", {"key": "2401.00014", "body": MARK, "shared": False})
    check("isolation", "メモ: alice には見える", has_mark(alice.request("GET", "/api/notes?key=2401.00014")))
    check("isolation", "メモ: 共有していないものは bob に見えない", not has_mark(bob.request("GET", "/api/notes?key=2401.00014")))
    alice.request("POST", "/api/watches", {"name": MARK, "queries": ["x"]})
    check("isolation", "新着: alice には見える", has_mark(alice.request("GET", "/api/watches")))
    check("isolation", "新着: bob に見えない", not has_mark(bob.request("GET", "/api/watches")))
    r = alice.request("PUT", "/api/agent/copilot", {"token": "github_pat_" + MARK})
    check("isolation", "Copilot: トークンを返さない", not has_mark(r) and not has_mark(alice.request("GET", "/api/agent/copilot")),
          r.text[:120])

    # 知識（RAG）
    r = alice.request("POST", "/api/knowledge", {"mode": "sentence", "text": f"{MARK} knowledge",
                                                 "explanation": f"{MARK} の解説"})
    kid = (r.json() or {}).get("id") if r.status == 200 else None
    check("isolation", "知識: alice が登録できる（偽の LLM と埋め込み）", kid is not None, f"HTTP {r.status} {r.text[:120]}")
    if kid is not None:
        check("isolation", "知識: bob には見えない", f'"id":{kid}' not in bob.request("GET", "/api/knowledge").text)
        bob.request("DELETE", f"/api/knowledge?id={kid}")
        check("isolation", "知識: bob が alice の id で消せない",
              f'"id":{kid}' in alice.request("GET", "/api/knowledge").text)

    # 設定
    s = alice.request("GET", "/api/settings").json()
    if isinstance(s, dict) and "features" in s:
        s["features"]["guided"] = True
        alice.request("PUT", "/api/settings", s)
        bs = bob.request("GET", "/api/settings").json() or {}
        check("isolation", "設定: alice の補助輪モードが bob に効かない",
              not bs.get("features", {}).get("guided"), json.dumps(bs)[:120])

    # 学習ランキング
    alice.request("GET", f"/api/dict?word={MARK}")
    if has_mark(alice.request("GET", "/api/ranking")):
        check("isolation", "ランキング: alice の検索が bob に出ない", not has_mark(bob.request("GET", "/api/ranking")))

    # フィードバック（サーバーには保存せず Issue にするだけ。送り先が無ければ作らない）
    alice.request("POST", "/api/feedback", {"title": MARK, "body": f"{MARK} の要望", "labels": []})
    check("isolation", "フィードバック: bob の応答に alice の分が出ない", not has_mark(bob.request("GET", "/api/feedback")))

    # マイライブラリとタグ（#73）
    alice.request("PUT", "/api/my-library", {"paper_id": "2401.00001", "title": MARK})
    alice.request("PUT", "/api/tags", {"key": "2401.00001", "tags": [MARK]})
    alice.request("PUT", "/api/tags/note", {"tag": MARK, "description": MARK})
    check("isolation", "マイライブラリ・タグ: bob に alice の分が出ない", not has_mark(bob.request("GET", "/api/my-library")))

    # PDF
    pdf = f"%PDF-1.4\n% {MARK}\n%%EOF\n".encode()
    r = alice.request("POST", "/api/pdfs?name=alice.pdf", raw=pdf, headers={"Content-Type": "application/pdf"})
    item = r.json() if r.status == 200 else None
    check("isolation", "PDF: alice がアップロードできる", isinstance(item, dict), f"HTTP {r.status} {r.text[:120]}")
    if isinstance(item, dict):
        pid, key = item["id"], item.get("share_key", "")
        check("isolation", "PDF: 一覧は bob に見えない", f'"id":{pid},' not in bob.request("GET", "/api/pdfs").text)
        check("isolation", "PDF: bob は中身を読めない（404）", bob.request("GET", f"/api/pdfs/{pid}/file").status == 404)
        check("isolation", "PDF: bob は題名を変えられない（404）",
              bob.request("POST", f"/api/pdfs/{pid}", {"title": "pwned"}).status == 404)
        check("isolation", "PDF: bob は消せない（404）", bob.request("DELETE", f"/api/pdfs/{pid}").status == 404)
        check("isolation", "PDF: alice の分は残っている", alice.request("GET", f"/api/pdfs/{pid}/file").status == 200)
        check("isolation", "PDF: 共有していない PDF は bob が共有キーで取り込めない",
              bob.request("POST", f"/api/pdfs/shared/{key}").status in (403, 404))
        # リンクだけの共有 → 取り込める（仕様）→ 取り消し → 第三者は取り込めない
        sr = alice.request("PUT", "/api/shares", {"kind": "pdf", "ref_id": key, "title": MARK, "listed": False})
        sid = (sr.json() or {}).get("id")
        check("isolation", "PDF: リンクで共有したものは bob が取り込める（仕様）",
              bob.request("POST", f"/api/pdfs/shared/{key}").status == 200)
        check("isolation", "共有: bob は alice の共有を取り消せない（403）",
              bob.request("DELETE", f"/api/shares?id={sid}").status == 403)
        alice.request("DELETE", f"/api/shares?id={sid}")
        check("isolation", "PDF: 取り消したあとは第三者が取り込めない",
              carol.request("POST", f"/api/pdfs/shared/{key}").status in (403, 404))


# ───────────── 既知の弱点の回帰 ─────────────


def run_regression(base: str, accounts: dict) -> None:
    print("\n== 既知の弱点の回帰")
    anon = Client(base)
    # Host の検証（DNS リバインディング）
    r = anon.request("GET", "/api/health", headers={"Host": "evil.example"})
    check("regression", "Host が evil.example → 421", r.status == 421, f"HTTP {r.status}")
    r = anon.request("GET", "/api/health", headers={"Host": "mac.tail0000.ts.net"})
    check("regression", "Host が *.ts.net → 200", r.status == 200, f"HTTP {r.status}")
    # 防御用のヘッダー
    for path in ("/", "/api/health"):
        h = anon.request("GET", path).headers
        ok = (h.get("x-content-type-options") == "nosniff" and h.get("x-frame-options") == "DENY"
              and h.get("referrer-policy") == "same-origin"
              and "frame-ancestors 'none'" in h.get("content-security-policy", ""))
        check("regression", f"防御用のヘッダー（{path}）", ok, json.dumps({k: v for k, v in h.items()
                                                                       if k.startswith(("x-", "referrer", "content-sec"))}))
    # 別サイトからの書き込み（Cookie の要らない reload-grammar で）
    for hdrs, why in (({"Origin": "http://evil.example"}, "別 Origin"),
                      ({"Sec-Fetch-Site": "cross-site"}, "Sec-Fetch-Site: cross-site"),
                      ({"Origin": "null"}, "Origin: null")):
        r = anon.request("POST", "/api/admin/reload-grammar", headers=hdrs)
        check("regression", f"reload-grammar に {why} → 403", r.status == 403, f"HTTP {r.status}")
    r = anon.request("POST", "/api/admin/reload-grammar", headers={"X-Forwarded-For": "1.2.3.4"})
    check("regression", "reload-grammar に転送ヘッダー → 403", r.status == 403, f"HTTP {r.status}")
    r = anon.request("POST", "/api/admin/reload-grammar",
                     headers={"Origin": base, "Sec-Fetch-Site": "same-origin"})
    check("regression", "reload-grammar 同じオリジン → 200", r.status == 200, f"HTTP {r.status}")
    alice = session(base, accounts, "alice")
    r = alice.request("POST", "/api/words", {"word": "csrfword", "meanings": "x"},
                      headers={"Origin": "http://evil.example"})
    check("regression", "Cookie つきでも別 Origin の書き込み → 403", r.status == 403, f"HTTP {r.status}")
    # Cookie の属性
    c = Client(base)
    r = c.login("alice", accounts["alice"]["password"])
    sc = " ".join(r.set_cookies)
    check("regression", "セッション Cookie が HttpOnly・Secure・SameSite=Strict",
          all(x in sc for x in ("HttpOnly", "Secure", "SameSite=Strict")), sc[:160])
    # ログアウトでサーバー側のセッションも消える
    stolen = c.cookie
    c.request("POST", "/api/auth/logout")
    c.cookie = stolen
    check("regression", "ログアウトした Cookie は使えない", c.request("GET", "/api/settings").status == 401)
    # 初期設定は利用者がいれば作れない
    r = anon.request("POST", "/api/auth/setup", {"name": "evil", "password": "password1234"})
    check("regression", "利用者がいれば /api/auth/setup は 409", r.status == 409, f"HTTP {r.status}")
    # 一般の利用者は自分を管理者にできない
    me = accounts["alice"].get("id")
    r = alice.request("POST", f"/api/users/{me}", {"admin": True})
    check("regression", "一般の利用者は自分を管理者にできない（403）", r.status == 403, f"HTTP {r.status}")
    # アプリから Claude Code を動かす機能（/api/dev/*）は削除した・フィードバックの再送は無い
    admin = session(base, accounts, "admin")
    check("regression", "health に dev_runner が無い",
          "dev_runner" not in (anon.request("GET", "/api/health").json() or {}))
    check("regression", "/api/dev/state は管理者でも 404", admin.request("GET", "/api/dev/state").status == 404)
    # Issue のアカウントの一覧にトークンを返さない
    r = alice.request("GET", "/api/issue-accounts")
    check("regression", "/api/issue-accounts はトークンを返さない",
          r.status == 200 and "token\"" not in r.text.replace("can_register", ""), f"HTTP {r.status}")
    # 送り先の GitLab の URL に内部向けのアドレスは入れられない
    r = admin.request("PUT", "/api/issue-tracker",
                      {"provider": "gitlab", "repo": "g/p", "gitlab_url": "https://127.0.0.1:18089"})
    check("regression", "送り先の GitLab に 127.0.0.1 は入れられない（400）", r.status == 400, f"HTTP {r.status}")
    check("regression", "/api/feedback/{id}/retry は 404",
          admin.request("POST", "/api/feedback/1/retry").status == 404)
    # フィードバックは保存しなくなった（保存した報告・スクリーンショットの API は無い）
    for method, path in [("GET", "/api/feedback/1/screenshot"), ("POST", "/api/feedback/1/issue"),
                         ("DELETE", "/api/feedback/1")]:
        check("regression", f"{method} {path} は無い", admin.request(method, path).status in (404, 405))
    # SSRF の入口と外への取得
    for url in ("http://127.0.0.1:8080/", "file:///etc/passwd", "https://127.0.0.1/abs/2401.00001",
                "https://arxiv.org.evil.example/abs/2401.00001", "https://arxiv.org/abs/2401.00001"):
        r = alice.request("GET", "/api/paper?url=" + urllib.parse.quote(url, safe=""))
        check("regression", f"/api/paper が {url} を取りに行かない", r.status in (400, 403, 404), f"HTTP {r.status}")
    r = alice.request("GET", "/api/paper-asset?url=" + urllib.parse.quote("https://127.0.0.1/x.png", safe=""))
    check("regression", "/api/paper-asset が 127.0.0.1 を取りに行かない", r.status in (400, 403, 404), f"HTTP {r.status}")
    r = alice.request("GET", "/api/search?q=transformer", timeout=60)
    check("regression", "検索（arXiv）は外へ出ない（届かないプロキシで失敗する）", r.status >= 400 or '"items":[]' in r.text,
          f"HTTP {r.status} {r.text[:120]}")
    # LLM への入力の上限
    r = alice.request("POST", "/api/explain", {"mode": "sentence", "text": "a" * 2001, "context": ""})
    check("regression", "解説の text が 2,001 文字なら 400", r.status == 400, f"HTTP {r.status}")
    r = alice.request("POST", "/api/explain", {"mode": "word", "text": "probe", "context": "A probe sentence."}, timeout=60)
    check("regression", "解説は偽の LLM から SSE で返る", r.status == 200 and "done" in r.text, f"HTTP {r.status} {r.text[:120]}")

    # パスワードの再設定とセッション
    ra = accounts["resetadmin"]
    a1, a2 = session(base, accounts, "resetadmin"), session(base, accounts, "resetadmin")
    new_pw = "pt-" + secrets.token_urlsafe(18)
    r = a1.request("POST", f"/api/users/{ra['id']}", {"password": new_pw})
    if r.status == 200:
        ra["password"] = new_pw
        ACCOUNTS.write_text(json.dumps(accounts, indent=1), encoding="utf-8")
    check("regression", "自分のパスワードを再設定: 今の端末は使える", a1.request("GET", "/api/settings").status == 200)
    check("regression", "自分のパスワードを再設定: 別の端末のセッションは消える",
          a2.request("GET", "/api/settings").status == 401)
    victim = session(base, accounts, "resetme")
    rm = accounts["resetme"]
    new_pw = "pt-" + secrets.token_urlsafe(18)
    if admin.request("POST", f"/api/users/{rm['id']}", {"password": new_pw}).status == 200:
        rm["password"] = new_pw
        ACCOUNTS.write_text(json.dumps(accounts, indent=1), encoding="utf-8")
    check("regression", "他人のパスワードを再設定: その人のセッションはすべて消える",
          victim.request("GET", "/api/settings").status == 401)

    # ログインのロック（40 件並列）
    statuses: list[str] = []
    lock = threading.Lock()

    def attempt() -> None:
        r = Client(base).login("lockvictim", "wrong-password-x")
        with lock:
            statuses.append("verified" if "違います" in r.text else ("locked" if r.status == 401 else str(r.status)))

    threads = [threading.Thread(target=attempt) for _ in range(40)]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    verified = statuses.count("verified")
    check("regression", f"並列 40 件のログインで照合まで進むのは 5 件まで（{verified} 件）",
          verified <= 5 and "200" not in statuses, ",".join(sorted(set(statuses))))
    r = Client(base).login("lockvictim", accounts["lockvictim"]["password"])
    check("regression", "ロック中は正しいパスワードでも入れない", r.status == 401, f"HTTP {r.status}")


# ───────────── 出力 ─────────────


def write_report(base: str) -> None:
    out = OUT / "smoke"
    out.mkdir(parents=True, exist_ok=True)
    data = [r.__dict__ for r in RESULTS]
    (out / "results.json").write_text(json.dumps({"base": base, "at": int(time.time()), "results": data},
                                                 ensure_ascii=False, indent=1), encoding="utf-8")
    lines = ["# smoke.py の結果", "", f"- 対象: {base}", f"- 時刻: {time.strftime('%Y-%m-%d %H:%M:%S')}", ""]
    for g in ("authz", "isolation", "regression"):
        rs = [r for r in RESULTS if r.group == g]
        if not rs:
            continue
        lines += [f"## {g}（{sum(r.ok for r in rs)} / {len(rs)} 通過）", "", "| 結果 | 項目 | 詳細 |", "|---|---|---|"]
        lines += [f"| {'OK' if r.ok else '**FAIL**'} | {r.name} | {'' if r.ok else r.detail.replace('|', '/')} |" for r in rs]
        lines.append("")
    (out / "results.md").write_text("\n".join(lines), encoding="utf-8")


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--base", default="http://127.0.0.1:18080")
    ap.add_argument("--only", default="authz,isolation,regression")
    a = ap.parse_args()
    base = guard_base(a.base)
    try:
        Client(base).request("GET", "/api/health", timeout=5)
    except OSError:
        sys.exit(f"smoke.py: {base} につながりません。先に security/target.sh start")
    accounts = prepare_accounts(base)
    only = {x.strip() for x in a.only.split(",")}
    if "authz" in only:
        run_authz(base, accounts)
    if "isolation" in only:
        run_isolation(base, accounts)
    if "regression" in only:
        run_regression(base, accounts)
    write_report(base)
    failed = [r for r in RESULTS if not r.ok]
    print(f"\n{len(RESULTS) - len(failed)} / {len(RESULTS)} 通過。結果: security/out/smoke/results.md")
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
