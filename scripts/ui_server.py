#!/usr/bin/env python3
"""UI レビュー用に、本番とは別のサーバーを 127.0.0.1 の 18080 番台で動かす（標準ライブラリだけ）。

- 本番の DB（launchd の作業場所 ~/Library/Application Support/paper-reader/data/app.db。無ければ data/app.db）を
  SQLite の backup でコピーし、コピーの側に利用者のセッションを足す（パスワードは使わない）
- GitHub・Web 検索・dev 機能の秘密は空にして渡す（Issue を作ったり外部へ送ったりしない）
- 作るものはすべて target/ui-review/ に置く（git 管理外）。本番の crates/web/dist・target/release には書かない
- --ref を付けると、その版（例: main）を git worktree（target/ui-review/wt-<ref>）でビルドして動かす。変更前後の比較用

使い方:
  scripts/ui_server.py start [--build] [--ref main] [--port 18080] [--dev-wasm] [--user 名前]
      --build     今の作業ツリー（--ref なら その版）でサーバー（debug）と画面（trunk build）をビルドしてから起動
      --ref       比較用の版。既定のポートは 18081。--build を付けなくても初回はビルドする
      --dev-wasm  画面を release ではなく dev でビルドする（ビルドは速いが描画は重い）
      --user      セッションを作る利用者の名前（既定は最初の管理者）
      --db        コピー元の DB（既定は上の本番の DB）
      --refresh-db 本番の DB を写し直す（既定は target/ui-review/snapshot.db を使い回し、前後で同じデータにする）
  scripts/ui_server.py reset [--port 18080]
      ビルドはそのまま、DB をスナップショットから戻して起動し直す（ui_snap.py が撮影の前に自動で呼ぶ）
  scripts/ui_server.py stop [--port N | --all]
  scripts/ui_server.py status
  scripts/ui_server.py clean            比較用の worktree とビルドを消す
起動すると 1 行の JSON（url, port, ref, version）を出す。ui_snap.py は --port で同じサーバーを使う。
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import secrets
import shutil
import signal
import sqlite3
import subprocess
import sys
import time
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
WORK = ROOT / "target" / "ui-review"
SESSION_TTL = 7 * 24 * 3600
PROD_PORT = 8080
APP_HOME = Path.home() / "Library" / "Application Support" / "paper-reader"  # deploy/install.sh の置き場


def data_path(name: str) -> Path:
    """本番の data/ にあればそれ、無ければリポジトリの data/。"""
    prod = APP_HOME / "data" / name
    return prod if prod.exists() else ROOT / "data" / name


def die(msg: str) -> None:
    print(f"ui_server: {msg}", file=sys.stderr)
    sys.exit(1)


def inst(port: int) -> Path:
    """ポートごとの置き場（DB のコピー・セッション・ログ・pid）。"""
    d = WORK / f"srv-{port}"
    d.mkdir(parents=True, exist_ok=True)
    return d


def run(cmd: list[str], cwd: Path, log: Path, env: dict | None = None) -> None:
    """長いビルドの出力は log に回し、失敗したときだけ末尾を出す（呼び出し元のトークンを節約）。"""
    with open(log, "ab") as f:
        f.write(f"\n$ (cd {cwd}) {' '.join(cmd)}\n".encode())
        f.flush()
        r = subprocess.run(cmd, cwd=cwd, stdout=f, stderr=subprocess.STDOUT, env=env)
    if r.returncode != 0:
        tail = log.read_text(errors="replace").splitlines()[-40:]
        print("\n".join(tail), file=sys.stderr)
        die(f"失敗: {' '.join(cmd)}（全文は {log}）")


def alive(pid: int) -> bool:
    try:
        os.kill(pid, 0)
        return True
    except OSError:
        return False


def stop(port: int) -> None:
    pid_file = WORK / f"srv-{port}" / "server.pid"
    if not pid_file.exists():
        return
    pid = int(pid_file.read_text().strip() or 0)
    if pid and alive(pid):
        os.killpg(pid, signal.SIGTERM)
        for _ in range(50):
            if not alive(pid):
                break
            time.sleep(0.1)
        else:
            os.killpg(pid, signal.SIGKILL)
    pid_file.unlink(missing_ok=True)


def ports() -> list[int]:
    return sorted(int(p.name[4:]) for p in WORK.glob("srv-*") if p.name[4:].isdigit())


def copy_db(d: Path, user: str | None, snap: Path) -> str:
    db = d / "app.db"
    for p in (db, d / "app.db-wal", d / "app.db-shm"):
        p.unlink(missing_ok=True)
    shutil.copyfile(snap, db)
    with sqlite3.connect(db) as t:
        q = "SELECT id, name FROM users WHERE "
        row = (
            t.execute(q + "name = ? COLLATE NOCASE", (user,)).fetchone()
            if user
            else t.execute(q + "is_admin = 1 ORDER BY id LIMIT 1").fetchone()
        )
        if not row:
            die(f"利用者が見つかりません: {user or '管理者'}")
        token = secrets.token_hex(32)
        now = int(time.time())
        t.execute("DELETE FROM sessions")  # コピーに本番のセッションを残さない
        t.execute(
            "INSERT INTO sessions (token_hash, user_id, created_at, expires_at) VALUES (?, ?, ?, ?)",
            (hashlib.sha256(token.encode()).hexdigest(), row[0], now, now + SESSION_TTL),
        )
    session = d / "session"
    session.write_text(token)
    session.chmod(0o600)
    return row[1]


def health(url: str) -> dict | None:
    try:
        with urllib.request.urlopen(f"{url}/api/health", timeout=2) as r:
            return json.loads(r.read())
    except Exception:
        return None


def source_tree(ref: str | None, log: Path) -> tuple[Path, Path]:
    """(ソースの場所, cargo の target)。--ref なら worktree をその版に合わせる（変わったファイルだけ更新されるので再ビルドは差分だけ）。"""
    if not ref:
        return ROOT, ROOT / "target"
    name = re.sub(r"[^A-Za-z0-9._-]", "_", ref)
    wt = WORK / f"wt-{name}"
    commit = subprocess.run(
        ["git", "rev-parse", "--verify", f"{ref}^{{commit}}"], cwd=ROOT, capture_output=True, text=True
    )
    if commit.returncode != 0:
        die(f"版が見つかりません: {ref}")
    sha = commit.stdout.strip()
    if not (wt / ".git").exists():
        run(["git", "worktree", "add", "--detach", str(wt), sha], ROOT, log)
    else:
        run(["git", "checkout", "--detach", "--force", sha], wt, log)
    return wt, WORK / "target-ref"


def snapshot(src: Path, refresh: bool) -> Path:
    """本番の DB を一度だけ写しておく。前後の比較で、両方のサーバーが同じデータから始まるように。"""
    snap = WORK / "snapshot.db"
    if refresh or not snap.exists():
        if not src.exists():
            die(f"{src} がありません")
        tmp = WORK / "snapshot.db.tmp"
        tmp.unlink(missing_ok=True)
        with sqlite3.connect(f"file:{src}?mode=ro", uri=True) as s, sqlite3.connect(tmp) as t:
            s.backup(t)
        tmp.replace(snap)
    return snap


def start(a: argparse.Namespace) -> None:
    port = a.port or (18081 if a.ref else 18080)
    if port == PROD_PORT:
        die("8080 は本番のポートです")
    d = inst(port)
    stop(port)
    log = d / "build.log"
    src, target = source_tree(a.ref, log)
    server = target / "debug" / "paper-reader-server"
    dist = d / "dist"
    if a.build or (a.ref and not server.exists()) or (a.ref and not (dist / "index.html").exists()):
        log.write_text("")
        env = dict(os.environ, CARGO_TARGET_DIR=str(target))
        run(["cargo", "build", "-p", "paper-reader-server"], src, log, env)
        trunk = ["trunk", "build", "--dist", str(dist)]
        if not a.dev_wasm:
            trunk.insert(2, "--release")
        run(trunk, src / "crates" / "web", log, env)
    if not server.exists() or not (dist / "index.html").exists():
        die("ビルドがありません。--build を付けてください")
    snap = snapshot(Path(a.db) if a.db else data_path("app.db"), a.refresh_db or bool(a.db))
    launch(d, port, {"ref": a.ref or "working-tree", "src": str(src), "server": str(server),
                     "dist": str(dist), "user_arg": a.user}, snap)


def reset(port: int) -> None:
    """ビルドはそのままで、DB をスナップショットから戻して起動し直す（撮影の前に毎回。前の操作の跡を残さない）。"""
    d = WORK / f"srv-{port}"
    if not (d / "server.json").exists():
        die(f"ポート {port} のサーバーがありません（start で起動する）")
    info = json.loads((d / "server.json").read_text())
    stop(port)
    launch(d, port, info, WORK / "snapshot.db")


def launch(d: Path, port: int, info: dict, snap: Path) -> None:
    src = Path(info["src"])
    name = copy_db(d, info.get("user_arg"), snap)
    url = f"http://127.0.0.1:{port}"
    env = dict(os.environ)
    env.update(
        BIND_ADDR=f"127.0.0.1:{port}",
        DATABASE_URL=f"sqlite://{d / 'app.db'}",
        STATIC_DIR=info["dist"],
        GRAMMAR_TAGS_PATH=str(src / "data" / "grammar_tags.yaml"),
        PDFJS_DIR=str(data_path("pdfjs")),
        WEBLLM_DIR=str(data_path("webllm")),
        # 秘密は空に（.env より環境変数が優先される）。Issue・Web 検索・dev 機能を動かさない
        GITHUB_REPO="",
        GITHUB_TOKEN="",
        OLLAMA_API_KEY="",
        DEV_RUNNER_TOKEN="",
        # UI_DEV_RUNNER=true で Issue 自動実装の画面も出す（作業用の clone は無い場所を指し、実行・Issue 作成はできない）
        DEV_RUNNER_ENABLED=env.get("UI_DEV_RUNNER", "false"),
        DEV_REPO_DIR=str(d / "no-dev-repo"),
        # 不具合・要望（既定はオフ）は画面を確かめられるよう有効にする
        FEEDBACK_ENABLED="true",
        RUST_LOG=env.get("RUST_LOG", "info"),
    )
    # 作業ディレクトリは本体のリポジトリ（.env の LLM の設定と data/ の辞書を読むため）
    with open(d / "server.log", "wb") as out:
        p = subprocess.Popen(
            [info["server"]], cwd=ROOT, env=env, stdout=out, stderr=subprocess.STDOUT,
            stdin=subprocess.DEVNULL, start_new_session=True,
        )
    (d / "server.pid").write_text(str(p.pid))
    for _ in range(150):
        if p.poll() is not None:
            print("\n".join((d / "server.log").read_text(errors="replace").splitlines()[-30:]), file=sys.stderr)
            die("サーバーが起動直後に終了しました")
        h = health(url)
        if h:
            info = {**info, "url": url, "port": port, "user": name, "version": h.get("git_hash", ""),
                    "log": str(d / "server.log")}
            (d / "server.json").write_text(json.dumps(info, ensure_ascii=False))
            print(json.dumps({k: info[k] for k in ("url", "port", "ref", "user", "version")}, ensure_ascii=False))
            return
        time.sleep(0.2)
    die(f"30 秒待っても {url}/api/health が返りません（{d / 'server.log'}）")


def status() -> None:
    out = []
    for port in ports():
        d = WORK / f"srv-{port}"
        pid = int((d / "server.pid").read_text().strip() or 0) if (d / "server.pid").exists() else 0
        info = json.loads((d / "server.json").read_text()) if (d / "server.json").exists() else {}
        running = bool(pid and alive(pid) and health(f"http://127.0.0.1:{port}"))
        out.append({"port": port, "running": running, "ref": info.get("ref"), "url": info.get("url")})
    print(json.dumps(out, ensure_ascii=False))


def clean() -> None:
    for port in ports():
        stop(port)
    for wt in WORK.glob("wt-*"):
        subprocess.run(["git", "worktree", "remove", "--force", str(wt)], cwd=ROOT, capture_output=True)
    subprocess.run(["git", "worktree", "prune"], cwd=ROOT, capture_output=True)
    shutil.rmtree(WORK / "target-ref", ignore_errors=True)
    print('{"cleaned": true}')


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("start")
    s.add_argument("--build", action="store_true")
    s.add_argument("--ref")
    s.add_argument("--port", type=int)
    s.add_argument("--dev-wasm", action="store_true")
    s.add_argument("--user")
    s.add_argument("--db")
    s.add_argument("--refresh-db", action="store_true")
    r = sub.add_parser("reset")
    r.add_argument("--port", type=int, default=18080)
    t = sub.add_parser("stop")
    t.add_argument("--port", type=int)
    t.add_argument("--all", action="store_true")
    sub.add_parser("status")
    sub.add_parser("clean")
    a = ap.parse_args()
    if a.cmd == "start":
        start(a)
    elif a.cmd == "stop":
        for port in ports() if a.all or not a.port else [a.port]:
            stop(port)
        print('{"stopped": true}')
    elif a.cmd == "reset":
        reset(a.port)
    elif a.cmd == "status":
        status()
    else:
        clean()


if __name__ == "__main__":
    main()
