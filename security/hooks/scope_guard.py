#!/usr/bin/env python3
"""ペネトレーションテストのエージェント用の PreToolUse フック（範囲の外に出さない）。

.claude/agents/sec-*.md と .claude/skills/pentest/SKILL.md の frontmatter の hooks から呼ぶ。標準入力の JSON（tool_name・tool_input・cwd）を見て、
範囲の外の操作なら理由を標準エラーに書いて終了コード 2 で止める（Claude Code はその呼び出しを取りやめ、理由をエージェントに返す）。

止めるもの
- 通信: 127.0.0.1 / localhost / [::1]（と、Docker の ZAP から標的を見る host.docker.internal:18080）以外への URL・ホスト、
  本番のポート（8080・11434）、WebFetch・WebSearch・MCP の道具。例外は脆弱性 DB の api.osv.dev（static.sh の OSV 照会）
- 本番に触れるもの: 配置先（~/Library/Application Support/paper-reader）、.env（.env.example は可）、
  security/out の外の SQLite（*.db）、data/dev-repo、~/.ssh などの鍵
- 危ないコマンド: git push / commit / reset などの書き換え、launchctl、sudo、su、ssh、scp、kill / pkill / killall、
  deploy/ のスクリプト、scripts/setup_env.sh・scripts/ui_server.py・scripts/gh.py、入れ子の claude
- 書き込み: Write / Edit と、Bash のリダイレクト・cp・mv・rm・mkdir・touch・tee・sed -i などの行き先が、
  security/out/ の下か、このリポジトリの git worktree（isolation: worktree の作業場所）の中でなければ止める

これは「うっかり」と「だまされて」を防ぐ柵で、サンドボックスではない（python -c の中身などは見えない）。docs/security-testing.md を参照。
"""

from __future__ import annotations

import json
import os
import re
import shlex
import sys
from pathlib import Path

HOME = Path.home()
APP_HOME = HOME / "Library" / "Application Support" / "paper-reader"
PROD_PORTS = {"8080", "11434"}
LOOPBACK = {"127.0.0.1", "localhost", "::1", "[::1]"}
# 標的（18080）を Docker の中の ZAP から見るときの名前
DOCKER_HOST = "host.docker.internal"
EXTERNAL_OK = {"api.osv.dev"}
SECRET_DIRS = [HOME / ".ssh", HOME / ".aws", HOME / ".gnupg", HOME / ".config" / "gh", HOME / ".netrc",
               HOME / "Library" / "Keychains", HOME / ".claude.json", HOME / ".claude" / ".credentials.json"]

NET_TOOLS = {"curl", "wget", "nc", "ncat", "netcat", "telnet", "http", "https", "xh", "socat", "ftp", "nmap"}
BLOCKED_CMDS = {"launchctl", "sudo", "su", "ssh", "scp", "sftp", "kill", "pkill", "killall", "claude",
                "osascript", "open", "security", "defaults", "crontab", "shutdown", "reboot"}
GIT_WRITE = {"push", "commit", "reset", "clean", "merge", "rebase", "remote", "config", "tag", "stash",
             "checkout", "restore", "switch", "am", "apply", "cherry-pick", "revert", "filter-branch",
             "update-ref", "gc", "prune"}
BLOCKED_SCRIPTS = ("deploy/", "scripts/setup_env.sh", "scripts/ui_server.py", "scripts/gh.py", "scripts/issues.py")
WRITE_CMDS = {"cp", "mv", "rm", "rmdir", "mkdir", "touch", "tee", "install", "ln", "chmod", "chown", "truncate",
              "unlink", "rsync"}
SEP = re.compile(r"\|\||&&|[;|\n]|\$\(|`")


def block(msg: str) -> None:
    print(f"scope_guard: 範囲の外なので止めました — {msg}", file=sys.stderr)
    sys.exit(2)


class Ctx:
    def __init__(self, project: Path, cwd: Path, scratch: str | None) -> None:
        self.project = project.resolve()
        self.cwd = cwd.resolve()
        self.scratch = Path(scratch).resolve() if scratch else None

    def resolve(self, p: str) -> Path:
        p = os.path.expanduser(p.strip().strip("'\""))
        path = Path(p)
        if not path.is_absolute():
            path = self.cwd / path
        try:
            return path.resolve()
        except OSError:
            return Path(os.path.abspath(path))

    def worktree_root(self, path: Path) -> Path | None:
        """path がこのリポジトリの（main 以外の）git worktree の中なら、その根。"""
        wt = self.project / ".claude" / "worktrees"
        if is_under(path, wt):
            rel = path.relative_to(wt)
            return wt / rel.parts[0] if rel.parts else None
        for parent in [path, *path.parents]:
            git = parent / ".git"
            if git.is_file():
                try:
                    text = git.read_text(encoding="utf-8")
                except OSError:
                    return None
                common = str(self.project / ".git" / "worktrees")
                return parent if common in text else None
            if git.is_dir():
                return None
        return None

    def writable(self, path: Path) -> bool:
        if is_under(path, self.project / "security" / "out"):
            return True
        wt = self.worktree_root(path)
        if wt is not None and wt != self.project:
            return True
        if self.scratch and is_under(path, self.scratch):
            return True
        return False


def is_under(path: Path, root: Path) -> bool:
    try:
        path.relative_to(root.resolve() if root.exists() else root)
        return True
    except ValueError:
        return False


# ───────────── パス ─────────────

ENV_FILE = re.compile(r"(?:^|[\s/'\"=:(])\.env(?:\.(?!example\b)[\w-]+)?(?=$|[\s'\";)|&>])")
DB_FILE = re.compile(r"[\w.~/$@%+-]*\.(?:db|sqlite3?)(?:-wal|-shm|-journal)?(?![\w.])")


def forbidden_path(path: Path, ctx: Ctx) -> str | None:
    s = str(path)
    if is_under(path, APP_HOME) or "application support/paper-reader" in s.lower():
        return "本番の配置先（~/Library/Application Support/paper-reader）"
    name = path.name
    if name == ".env" or (name.startswith(".env.") and name != ".env.example"):
        return ".env（本番の秘密）"
    if re.search(r"\.(db|sqlite3?)(-wal|-shm|-journal)?$", name) and not ctx.writable(path):
        return f"security/out の外の SQLite（{name}）"
    if "data/dev-repo" in s:
        return "Issue 実装機能の作業用 clone（data/dev-repo）"
    for d in SECRET_DIRS:
        if is_under(path, d):
            return f"鍵・資格情報（{d}）"
    return None


def check_text_paths(text: str, ctx: Ctx) -> None:
    """コマンドの文字列に出てくる本番のパスを止める。"""
    flat = text.replace("\\ ", " ").replace("\\", "")
    low = flat.lower()
    if "application support/paper-reader" in low or "application support" in low and "paper-reader" in low:
        block("本番の配置先（~/Library/Application Support/paper-reader）に触れるコマンド")
    if ENV_FILE.search(flat):
        block(".env（本番の秘密）に触れるコマンド（.env.example は可）")
    for m in DB_FILE.finditer(flat):
        token = m.group(0)
        if "$" in token:
            block(f"変数を含む DB のパス（{token}）は確かめられません。security/out/... と書いてください")
        if not ctx.writable(ctx.resolve(token)):
            block(f"security/out の外の SQLite（{token}）")
    if "data/dev-repo" in flat:
        block("Issue 実装機能の作業用 clone（data/dev-repo）")
    for d in SECRET_DIRS:
        rel = "~/" + str(d.relative_to(HOME))
        if rel in flat or str(d) in flat:
            block(f"鍵・資格情報（{rel}）")


# ───────────── 通信 ─────────────

URL = re.compile(r"\b([a-zA-Z][a-zA-Z0-9+.-]*)://(\[[^\]]+\]|[^/\s:'\"?#]+)(?::(\d+))?")
HOSTPORT = re.compile(r"(?<![\w.-])(localhost|127\.0\.0\.1|\[::1\]|0\.0\.0\.0|host\.docker\.internal)[:](\d+)\b")


def host_ok(host: str, port: str | None) -> str | None:
    h = host.lower().strip("[]")
    if port in PROD_PORTS:
        return f"本番のポート {port}"
    if h in {x.strip("[]") for x in LOOPBACK}:
        return None
    if h == DOCKER_HOST:
        return None if port == "18080" else f"{DOCKER_HOST} は 18080 だけ"
    if h in EXTERNAL_OK:
        return None
    return f"外部のホスト {host}"


# 要求のヘッダーの値（Origin: http://evil.example など）は行き先ではなく、試すデータなので見ない
HEADER_VALUE = re.compile(r"(?i)\b(origin|referer|host|x-forwarded-host|x-forwarded-for)\s*:\s*[^'\"\s]+")


def check_network(text: str) -> None:
    text = HEADER_VALUE.sub(" ", text)
    for m in URL.finditer(text):
        scheme, host, port = m.group(1).lower(), m.group(2), m.group(3)
        if scheme in ("file",):
            continue
        why = host_ok(host, port)
        if why:
            block(f"{why}への通信（{m.group(0)}）")
    for m in HOSTPORT.finditer(text):
        if m.group(2) in PROD_PORTS:
            block(f"本番のポート {m.group(2)}（{m.group(0)}）")
        if m.group(1) == "0.0.0.0":
            block("0.0.0.0 で待ち受け・接続しない")


def looks_like_host(tok: str) -> bool:
    return bool(re.fullmatch(r"[A-Za-z0-9-]+(\.[A-Za-z0-9-]+)+(:\d+)?(/.*)?", tok)) and not re.fullmatch(
        r"[\w-]+\.(json|md|txt|py|sh|yaml|yml|toml|rs|html|log|out|xml|pdf|csv)", tok)


# ───────────── Bash ─────────────


def words(segment: str) -> list[str]:
    try:
        return shlex.split(segment, comments=False)
    except ValueError:
        return segment.split()


def strip_env_prefix(ws: list[str]) -> list[str]:
    i = 0
    while i < len(ws) and re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*=.*", ws[i]):
        i += 1
    if i < len(ws) and ws[i] in ("env", "command", "nohup", "time", "exec", "xargs", "nice"):
        return strip_env_prefix(ws[i + 1:])
    return ws[i:]


def check_writes(cmd: str, ws: list[str], ctx: Ctx) -> None:
    targets: list[str] = []
    for m in re.finditer(r"(?<![<&0-9])\d?>>?\s*([^\s;|&<>]+)", cmd):
        t = m.group(1)
        if t.startswith("&") or t in ("/dev/null", "/dev/stdout", "/dev/stderr"):
            continue
        targets.append(t)
    if ws:
        prog = os.path.basename(ws[0])
        args = [a for a in ws[1:] if not a.startswith("-")]
        if prog in ("cp", "mv", "install", "ln", "rsync") and args:
            targets.append(args[-1])
        elif prog in WRITE_CMDS:
            targets += args
        elif prog in ("sed", "perl") and any(a.startswith("-i") for a in ws[1:]):
            targets += args[1:]
        elif prog in ("curl", "wget"):
            for i, a in enumerate(ws[1:], start=1):
                if a in ("-o", "-O", "--output", "--output-document") and i + 1 < len(ws):
                    targets.append(ws[i + 1])
                elif a.startswith("--output="):
                    targets.append(a.split("=", 1)[1])
        elif prog == "dd":
            targets += [a[3:] for a in ws[1:] if a.startswith("of=")]
        elif prog == "git" and len(ws) > 2 and ws[1] == "worktree" and ws[2] == "add":
            rest = [a for a in ws[3:] if not a.startswith("-")]
            if rest:
                targets.append(rest[0])
    for t in targets:
        t = t.strip("'\"")
        if "$" in t or "*" in t:
            block(f"書き込み先（{t}）を確かめられません。security/out/ の下の決まったパスを書いてください")
        p = ctx.resolve(t)
        why = forbidden_path(p, ctx)
        if why:
            block(why)
        if not ctx.writable(p):
            block(f"security/out/ と worktree の外への書き込み（{t}）")


def check_bash(cmd: str, ctx: Ctx) -> None:
    check_text_paths(cmd, ctx)
    check_network(cmd)
    for seg in SEP.split(cmd):
        ws = strip_env_prefix(words(seg.strip()))
        if not ws:
            continue
        prog = os.path.basename(ws[0])
        if prog in BLOCKED_CMDS:
            block(f"{prog} は使えません")
        if prog == "git":
            sub = next((w for w in ws[1:] if not w.startswith("-")), "")
            if sub in GIT_WRITE:
                block(f"git {sub} は使えません（リポジトリを書き換えない・外へ送らない）")
            if sub == "branch" and any(w in ("-D", "-d", "-m", "-M", "--delete") for w in ws):
                block("git branch の削除・改名は使えません")
        for w in ws:
            if any(s in w for s in BLOCKED_SCRIPTS):
                block(f"{w} は本番・GitHub に触れるので使えません")
        if prog in NET_TOOLS:
            for i, w in enumerate(ws[1:], start=1):
                if w.startswith("-") or "://" in w or ws[i - 1] in ("-H", "--header", "-d", "--data", "-e", "--referer"):
                    continue
                if looks_like_host(w):
                    host = re.split(r"[:/]", w)[0]
                    port = (re.search(r":(\d+)", w) or [None, None])[1]
                    why = host_ok(host, port)
                    if why:
                        block(f"{why}への通信（{prog} {w}）")
        if prog == "docker":
            check_docker(ws)
        check_writes(seg, ws, ctx)


def check_docker(ws: list[str]) -> None:
    sub = next((w for w in ws[1:] if not w.startswith("-")), "")
    if sub not in ("run", "pull", "image", "images", "ps", "logs", "rm", "stop", "version", "info"):
        block(f"docker {sub} は使えません（ZAP の run / pull だけ）")
    if sub == "run":
        joined = " ".join(ws)
        if "zaproxy" not in joined:
            block("docker run は ZAP（zaproxy のイメージ）だけ")
        for i, w in enumerate(ws):
            if w in ("-v", "--volume", "--mount") and i + 1 < len(ws):
                src = ws[i + 1].split(":")[0]
                if "security/out" not in src and "security/zap" not in src:
                    block(f"docker のマウントは security/out・security/zap だけ（{ws[i + 1]}）")
            if w.startswith("--privileged") or w in ("--network=host", "--net=host"):
                block(f"docker run {w} は使えません")


# ───────────── 本体 ─────────────


def main() -> None:
    try:
        data = json.load(sys.stdin)
    except json.JSONDecodeError:
        block("フックの入力を読めません")
        return
    tool = data.get("tool_name", "")
    ti = data.get("tool_input") or {}
    project = Path(os.environ.get("CLAUDE_PROJECT_DIR") or data.get("cwd") or ".")
    ctx = Ctx(project, Path(data.get("cwd") or project), data.get("scratchpad_dir"))

    if tool in ("WebFetch", "WebSearch") or tool.startswith("mcp__"):
        block(f"{tool} は使えません（外部への通信）")
    if tool == "Bash":
        check_bash(str(ti.get("command", "")), ctx)
        return
    if tool in ("Read", "Write", "Edit", "MultiEdit", "NotebookEdit", "Glob", "Grep"):
        for key in ("file_path", "notebook_path", "path"):
            if ti.get(key):
                p = ctx.resolve(str(ti[key]))
                why = forbidden_path(p, ctx)
                if why:
                    block(why)
        for key in ("pattern", "glob"):
            v = str(ti.get(key) or "")
            if tool in ("Glob", "Grep") and ENV_FILE.search(" " + v.replace("*", "")):
                block(".env を探す・読むことはできません")
        if tool in ("Write", "Edit", "MultiEdit", "NotebookEdit"):
            target = ti.get("file_path") or ti.get("notebook_path") or ""
            p = ctx.resolve(str(target))
            if not ctx.writable(p):
                block(f"security/out/ と worktree の外への書き込み（{target}）")
    sys.exit(0)


if __name__ == "__main__":
    try:
        main()
    except SystemExit:
        raise
    except Exception as e:  # noqa: BLE001  フック自身の失敗は「通す」ではなく「止める」にする（終了コード 1 は止めないため）
        block(f"フックの内部エラー（{type(e).__name__}: {e}）")
