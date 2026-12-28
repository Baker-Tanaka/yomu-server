#!/usr/bin/env python3
"""UI レビュー用: ヘッドレスの Edge（または Chrome）を CDP で動かし、手順どおりに操作して撮影し、要点だけの報告を書く。
標準ライブラリだけで動く（WebSocket も自前）。サーバーは scripts/ui_server.py で先に起動しておく。

使い方:
  scripts/ui_snap.py <シナリオ.json | home | paper=<論文URL>> [--port 18080] [--label after]
                     [--views desktop,mobile] [--themes light,dark] [--out DIR]

出力（既定 target/ui-review/shots/<label>/）:
  report.md          … 読むのはこれだけでよい。崩れ・エラーが無い項目は書かない
  <view>-<theme>/<shot>.jpg … 見るための縮小版（幅 960 まで）。<shot>.png は ui_diff.py 用の原寸（モデルは読まない）
標準出力には report.md の場所と、問題の件数だけを出す。

シナリオ（JSON）:
  {"name": "explain", "path": "/?paper=https://arxiv.org/abs/1706.03762",
   "views": ["desktop", "mobile"], "themes": ["light"],
   "steps": [
     {"wait_for": "document.querySelector('#paper h1')", "timeout": 30000},
     {"shot": "paper"},
     {"dblclick_text": "attention"},             // #paper の中の語をダブルクリック（モバイルではタップ 2 回）
     {"select_text": "The dominant sequence"},   // JS で範囲選択（文の選択。モバイルでも使える）
     {"wait": 800},
     {"shot": "explain", "clip": "#explain-pane"},
     {"click": [120, 40], "in": "#egui_canvas"}, // 座標は CSS px（in の要素の左上から）。モバイルではタップ
     {"click": "#splitter"},                      // セレクター
     {"click": [300, 400], "in": "#pdf_canvas", "right": true}, // 右クリック（PC だけ）
     {"key": "e"}, {"type": "transformer"}, {"scroll": 600, "in": "#paper"},
     {"drag": [100, 200], "to": [300, 200], "in": "#pdf_canvas"}, // 押したまま動かす（モバイルでは指）
     {"wheel": -100, "at": [300, 300], "in": "#pdf_canvas", "ctrl": true}, // ホイール（ctrl で拡大縮小）
     {"long_press": [120, 200], "in": "#pdf_canvas", "to": [260, 200]},   // 指で長押し（to まで広げる）
     {"eval": "document.title"},                  // 結果を報告に書く（300 字まで）
     // egui のウィジェットを役割と名前で操作する（AccessKit。a11y_ の手順があれば URL に a11y=1 を足す。
     // 問い合わせの形は vendor/egui-web-skills の SKILL.md。座標がずれても壊れない）
     {"a11y_click": {"role": "Button", "name": "論文グラフ"}},
     {"a11y_type": {"text": "調べもの"}, "text": "脚ロボット"},
     {"a11y_key": "Enter"},
     {"a11y_wait": {"name": "系統図"}, "timeout": 10000},
     {"a11y_outline": true}                        // 画面のウィジェットの一覧を報告に書く
   ]}
"""

from __future__ import annotations

import argparse
import base64
import json
import os
import shutil
import socket
import struct
import subprocess
import sys
import time
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
WORK = ROOT / "target" / "ui-review"
CDP_PORT = 0  # launch_browser が決める（空いているポートをブラウザに選ばせる。ほかのブラウザにつながないように）
VIEWS = {
    "desktop": {"width": 1440, "height": 900, "mobile": False},
    "low": {"width": 1100, "height": 560, "mobile": False},  # 低い PC の画面（#120）
    "laptop": {"width": 1280, "height": 720, "mobile": False},
    # dsf=2 だと egui の canvas が崩れて描かれるので 1 にする
    "mobile": {"width": 390, "height": 844, "mobile": True},
    # iPhone 15 の Safari（縦）。ツールバーとアドレスバーを除いた表示域
    "iphone15": {"width": 393, "height": 659, "mobile": True},
    # スマホを横にしたとき（スライド・本文の「読む」表示）
    "phone-land": {"width": 844, "height": 390, "mobile": True},
}
BROWSERS = [
    "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
]
VIEW_MAX_W = 960
# 毎回出る既知の console 出力（報告に載せない）
IGNORE_CONSOLE = ("using deprecated parameters for the initialization function",)


def die(msg: str) -> None:
    print(f"ui_snap: {msg}", file=sys.stderr)
    sys.exit(1)


# ───────────── 最小の WebSocket（CDP 用。テキストフレームだけ） ─────────────


class WS:
    def __init__(self, url: str, timeout: float = 60):
        assert url.startswith("ws://")
        hostport, path = url[5:].split("/", 1)
        host, port = hostport.split(":")
        self.sock = socket.create_connection((host, int(port)), timeout=timeout)
        key = base64.b64encode(os.urandom(16)).decode()
        self.sock.sendall(
            (
                f"GET /{path} HTTP/1.1\r\nHost: {hostport}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
                f"Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
            ).encode()
        )
        head = b""
        while b"\r\n\r\n" not in head:
            chunk = self.sock.recv(4096)
            if not chunk:
                raise ConnectionError("WebSocket の handshake に失敗")
            head += chunk
        if b" 101 " not in head.split(b"\r\n", 1)[0]:
            raise ConnectionError(head.split(b"\r\n", 1)[0].decode(errors="replace"))
        self.buf = head.split(b"\r\n\r\n", 1)[1]

    def _read(self, n: int) -> bytes:
        while len(self.buf) < n:
            chunk = self.sock.recv(1 << 20)
            if not chunk:
                raise ConnectionError("WebSocket が閉じられた")
            self.buf += chunk
        out, self.buf = self.buf[:n], self.buf[n:]
        return out

    def _frame(self, opcode: int, data: bytes) -> None:
        mask = os.urandom(4)
        n = len(data)
        head = bytes([0x80 | opcode])
        if n < 126:
            head += bytes([0x80 | n])
        elif n < 1 << 16:
            head += bytes([0x80 | 126]) + struct.pack(">H", n)
        else:
            head += bytes([0x80 | 127]) + struct.pack(">Q", n)
        body = bytes(b ^ mask[i & 3] for i, b in enumerate(data))
        self.sock.sendall(head + mask + body)

    def send(self, text: str) -> None:
        self._frame(1, text.encode())

    def recv(self) -> str:
        parts: list[bytes] = []
        while True:
            b0, b1 = self._read(2)
            n = b1 & 0x7F
            if n == 126:
                n = struct.unpack(">H", self._read(2))[0]
            elif n == 127:
                n = struct.unpack(">Q", self._read(8))[0]
            mask = self._read(4) if b1 & 0x80 else None
            data = self._read(n)
            if mask:
                data = bytes(b ^ mask[i & 3] for i, b in enumerate(data))
            op = b0 & 0x0F
            if op == 9:
                self._frame(10, data)
                continue
            if op == 8:
                raise ConnectionError("WebSocket が閉じられた")
            if op in (0, 1, 2):
                parts.append(data)
                if b0 & 0x80:
                    return b"".join(parts).decode()

    def close(self) -> None:
        try:
            self.sock.close()
        except OSError:
            pass


class CDP:
    def __init__(self, ws_url: str):
        self.ws = WS(ws_url)
        self.next_id = 0
        self.events: list[dict] = []

    def call(self, method: str, params: dict | None = None, timeout: float = 60) -> dict:
        self.next_id += 1
        mid = self.next_id
        self.ws.send(json.dumps({"id": mid, "method": method, "params": params or {}}))
        end = time.time() + timeout
        while time.time() < end:
            msg = json.loads(self.ws.recv())
            if msg.get("id") == mid:
                if "error" in msg:
                    raise RuntimeError(f"{method}: {msg['error'].get('message')}")
                return msg.get("result", {})
            if "method" in msg:
                self.events.append(msg)
        raise TimeoutError(method)

    def eval(self, expr: str, timeout: float = 30):
        r = self.call(
            "Runtime.evaluate",
            {"expression": expr, "returnByValue": True, "awaitPromise": True},
            timeout,
        )
        if "exceptionDetails" in r:
            d = r["exceptionDetails"]
            raise RuntimeError((d.get("exception") or {}).get("description") or d.get("text"))
        return r.get("result", {}).get("value")

    def pump(self, seconds: float) -> None:
        """待つあいだに届いたイベントも拾う。"""
        self.ws.sock.settimeout(0.1)
        end = time.time() + seconds
        try:
            while time.time() < end:
                try:
                    self.events.append(json.loads(self.ws.recv()))
                except (socket.timeout, TimeoutError):
                    pass
        finally:
            self.ws.sock.settimeout(60)


# ───────────── ページの中で走らせる JS ─────────────

# 文字列の位置（#paper の中の最初の出現）。{x, y, w, h} か null
FIND_TEXT_JS = r"""
(t => {
  const root = document.querySelector('#paper') || document.body;
  const w = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  for (let n; (n = w.nextNode());) {
    const i = n.data.indexOf(t);
    if (i < 0) continue;
    n.parentElement.scrollIntoView({block: 'center'});
    const r = document.createRange(); r.setStart(n, i); r.setEnd(n, i + t.length);
    const b = r.getBoundingClientRect();
    return {x: b.left, y: b.top, w: b.width, h: b.height};
  }
  return null;
})(%s)
"""

SELECT_TEXT_JS = r"""
(t => {
  const root = document.querySelector('#paper') || document.body;
  const w = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  for (let n; (n = w.nextNode());) {
    const i = n.data.indexOf(t);
    if (i < 0) continue;
    n.parentElement.scrollIntoView({block: 'center'});
    const r = document.createRange(); r.setStart(n, i); r.setEnd(n, i + t.length);
    const s = getSelection(); s.removeAllRanges(); s.addRange(r);
    const b = r.getBoundingClientRect();
    const o = {bubbles: true, clientX: b.right, clientY: b.bottom};
    n.parentElement.dispatchEvent(new PointerEvent('pointerup', o));
    n.parentElement.dispatchEvent(new MouseEvent('mouseup', o));
    return true;
  }
  return false;
})(%s)
"""

RECT_JS = r"""
(s => { const e = document.querySelector(s); if (!e) return null;
  const b = e.getBoundingClientRect(); return {x: b.left, y: b.top, w: b.width, h: b.height}; })(%s)
"""

# DOM の点検（egui の canvas の中は見えないので、canvas はスクリーンショットで見る）。結果は短く切る
AUDIT_JS = r"""
(() => {
  const vw = innerWidth, mobile = %s, out = {};
  const desc = e => {
    let s = e.tagName.toLowerCase();
    if (e.id) s += '#' + e.id;
    else if (e.classList.length) s += '.' + [...e.classList].slice(0, 2).join('.');
    const t = (e.innerText || e.getAttribute('aria-label') || '').trim().replace(/\s+/g, ' ');
    return t ? s + ' "' + t.slice(0, 30) + '"' : s;
  };
  const vis = e => { const r = e.getBoundingClientRect(), cs = getComputedStyle(e);
    return r.width > 0 && r.height > 0 && cs.visibility !== 'hidden' && cs.display !== 'none' && +cs.opacity > 0; };
  const add = (k, v) => { (out[k] = out[k] || []).length < 5 ? out[k].push(v) : (out[k + '_more'] = (out[k + '_more'] || 0) + 1); };
  const all = [...document.querySelectorAll('body *')].filter(e => !e.closest('svg, math') && vis(e));
  if (document.documentElement.scrollWidth > vw + 1) out.page_hscroll = document.documentElement.scrollWidth + 'px > ' + vw + 'px';
  const parse = c => { const m = c.match(/[\d.]+/g); return m ? m.map(Number) : null; };
  const lum = ([r, g, b]) => { const f = v => (v /= 255) <= .03928 ? v / 12.92 : ((v + .055) / 1.055) ** 2.4; return .2126 * f(r) + .7152 * f(g) + .0722 * f(b); };
  const bgOf = e => { for (; e; e = e.parentElement) { const c = parse(getComputedStyle(e).backgroundColor); if (c && (c.length < 4 || c[3] > .5)) return c; } return [255, 255, 255]; };
  for (const e of all) {
    // 読み上げソフトにだけ伝える部品（.sr-only・egui の写し）は画面に出ないので見ない
    if (e.closest('.sr-only, .egui-mirror')) continue;
    const r = e.getBoundingClientRect(), cs = getComputedStyle(e);
    if (r.right > vw + 1 && !e.closest('#paper .ltx_tabular, #paper table, #paper pre') && cs.position !== 'fixed') add('offscreen_x', desc(e) + ' right=' + Math.round(r.right));
    const own = [...e.childNodes].some(n => n.nodeType === 3 && n.data.trim());
    if (own) {
      const fs = parseFloat(cs.fontSize);
      if (fs < 11) add('tiny_text', desc(e) + ' ' + fs + 'px');
      if (e.closest('#paper') == null || e.matches('#paper .paper-placeholder *')) {
        const fg = parse(cs.color), bg = bgOf(e);
        if (fg && bg) { const a = lum(fg), b = lum(bg), cr = (Math.max(a, b) + .05) / (Math.min(a, b) + .05);
          const large = fs >= 24 || (fs >= 18.66 && +cs.fontWeight >= 700);
          if (cr < (large ? 3 : 4.5)) add('low_contrast', desc(e) + ' ' + cr.toFixed(2)); }
      }
      if (cs.overflow.includes('hidden') && e.scrollWidth > e.clientWidth + 1 && cs.textOverflow !== 'ellipsis') add('clipped_text', desc(e));
    }
    if (e.matches('button, a[href], input, select, textarea, [role=button], [tabindex]:not([tabindex="-1"])')) {
      const name = (e.getAttribute('aria-label') || e.innerText || e.title || e.value || e.placeholder || '').trim();
      if (!name && !e.querySelector('img[alt]:not([alt=""])') && e.id !== 'egui_canvas') add('no_name', desc(e));
      if (mobile && !e.closest('#paper') && (r.width < 32 || r.height < 32)) add('small_tap', desc(e) + ' ' + Math.round(r.width) + 'x' + Math.round(r.height));
    }
    if (e.tagName === 'IMG' && !e.closest('#paper') && !e.hasAttribute('alt')) add('img_no_alt', desc(e));
  }
  const imgs = [...document.querySelectorAll('#paper img')];
  const broken = imgs.filter(i => i.complete && i.naturalWidth === 0).length;
  if (broken) out.paper_broken_img = broken + '/' + imgs.length;
  const c = document.getElementById('egui_canvas');
  if (c) { const r = c.getBoundingClientRect(); if (r.width < 50 || r.height < 50) out.canvas_size = Math.round(r.width) + 'x' + Math.round(r.height); }
  return out;
})()
"""

LABELS = {
    "page_hscroll": "ページが横にはみ出す",
    "offscreen_x": "右にはみ出す要素",
    "tiny_text": "11px 未満の文字",
    "low_contrast": "コントラスト不足（WCAG AA）",
    "clipped_text": "切れている文字（省略記号なし）",
    "no_name": "名前の無い操作要素",
    "small_tap": "小さいタップ領域（32px 未満）",
    "img_no_alt": "alt の無い画像",
    "paper_broken_img": "論文の図が読めない",
    "canvas_size": "解説の canvas が小さすぎる",
}


# ───────────── ブラウザ ─────────────


def launch_browser() -> subprocess.Popen:
    global CDP_PORT
    exe = next((b for b in BROWSERS if Path(b).exists()), None)
    if not exe:
        die("Edge も Chrome も見つかりません")
    prof = WORK / "browser-profile"
    shutil.rmtree(prof, ignore_errors=True)  # 毎回まっさらなプロフィール（localStorage の最近の語・配色などを持ち越さない）
    p = subprocess.Popen(
        [exe, "--headless=new", "--remote-debugging-port=0", f"--user-data-dir={prof}",
         "--no-first-run", "--no-default-browser-check", "--hide-scrollbars", "--mute-audio",
         "--enable-unsafe-webgpu", "--use-angle=metal",
         # 足したい起動オプション（例: UI_SNAP_ARGS=--enable-features=WebMCP,WebMCPTesting）
         *os.environ.get("UI_SNAP_ARGS", "").split(), "about:blank"],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True,
    )
    port_file = prof / "DevToolsActivePort"  # ブラウザが選んだポートを書く
    for _ in range(150):
        if port_file.exists() and port_file.read_text().strip():
            CDP_PORT = int(port_file.read_text().split()[0])
            try:
                urllib.request.urlopen(f"http://127.0.0.1:{CDP_PORT}/json/version", timeout=1)
                return p
            except Exception:
                pass
        time.sleep(0.1)
    p.kill()
    die("ブラウザの CDP に接続できません")


def quit_browser(p: subprocess.Popen) -> None:
    """ヘルパーのプロセスまで残さず終わらせる（プロセスグループごと）。"""
    try:
        os.killpg(p.pid, 15)
        p.wait(5)
    except (ProcessLookupError, subprocess.TimeoutExpired):
        try:
            os.killpg(p.pid, 9)
        except ProcessLookupError:
            pass


def new_page() -> tuple[str, str]:
    req = urllib.request.Request(f"http://127.0.0.1:{CDP_PORT}/json/new?about:blank", method="PUT")
    t = json.loads(urllib.request.urlopen(req, timeout=5).read())
    return t["id"], t["webSocketDebuggerUrl"]


def close_page(tid: str) -> None:
    try:
        urllib.request.urlopen(f"http://127.0.0.1:{CDP_PORT}/json/close/{tid}", timeout=5)
    except Exception:
        pass


# ───────────── 1 回分（ビュー × 配色）。エミュレーションは接続を閉じると戻るので、全部 1 つの接続で行う ─────────────


def one_run(base: str, token: str, sc: dict, view: str, theme: str, out: Path) -> dict:
    v = VIEWS[view]
    mobile = v["mobile"]
    out.mkdir(parents=True, exist_ok=True)
    tid, ws = new_page()
    c = CDP(ws)
    res: dict = {"view": view, "theme": theme, "size": f"{v['width']}x{v['height']}", "shots": [],
                 "evals": [], "step_errors": [], "audit": {}}
    try:
        for d in ("Page", "Runtime", "Log", "Network"):
            c.call(f"{d}.enable")
        c.call("Emulation.setDeviceMetricsOverride",
               {"width": v["width"], "height": v["height"], "deviceScaleFactor": 1, "mobile": mobile})
        c.call("Emulation.setEmulatedMedia", {"features": [{"name": "prefers-color-scheme", "value": theme}]})
        if mobile:
            c.call("Emulation.setTouchEmulationEnabled", {"enabled": True, "maxTouchPoints": 5})
            c.call("Emulation.setUserAgentOverride", {"userAgent": (
                "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 "
                "(KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1")})
        # 配色は保存済みの設定より prefers-color-scheme を使わせる
        c.call("Page.addScriptToEvaluateOnNewDocument",
               {"source": f"try{{localStorage.setItem('paper-reader.theme','{theme}')}}catch(e){{}}"})
        try:  # 「コピーしました」などを撮れるよう、クリップボードを使わせる
            c.call("Browser.grantPermissions", {"origin": base, "permissions": [
                "clipboardReadWrite", "clipboardSanitizedWrite"]})
        except RuntimeError:
            pass
        if token:
            c.call("Network.setCookie", {"name": "pr_session", "value": token, "url": base,
                                         "httpOnly": True, "sameSite": "Strict"})
        t0 = time.time()
        c.call("Page.navigate", {"url": base + with_a11y(sc)})
        # eframe が起動して canvas を CSS の大きさに合わせたら準備完了（最初は既定の幅 300）
        ready = wait_js(c, "(()=>{const e=document.getElementById('egui_canvas');if(!e)return false;"
                        "const w=Math.round(e.getBoundingClientRect().width*devicePixelRatio);"
                        "return w>0&&Math.abs(e.width-w)<=1&&e.width!==300})()", 30)
        res["canvas_ready_ms"] = round((time.time() - t0) * 1000) if ready else None
        c.pump(sc.get("settle_ms", 1500) / 1000)  # egui の最初の数フレームと、最初の API の応答を待つ
        for i, step in enumerate(sc.get("steps", [{"shot": "initial"}])):
            try:
                do_step(c, step, mobile, out, res, view, theme)
            except Exception as e:  # 1 つの手順の失敗で残りの撮影まで止めない
                res["step_errors"].append(f"#{i} {json.dumps(step, ensure_ascii=False)[:80]}: {str(e)[:160]}")
        nav = c.eval("(()=>{const n=performance.getEntriesByType('navigation')[0];"
                     "return n?{dcl:Math.round(n.domContentLoadedEventEnd),load:Math.round(n.loadEventEnd)}:null})()")
        res["nav"] = nav
    finally:
        collect_events(c, res)
        c.ws.close()
        close_page(tid)
    return res


def wait_js(c: CDP, expr: str, timeout: float) -> bool:
    end = time.time() + timeout
    while time.time() < end:
        try:
            if c.eval(expr):
                return True
        except RuntimeError:
            pass
        c.pump(0.2)
    return False


def point(c: CDP, step: dict, key: str) -> tuple[float, float]:
    target = step[key]
    if isinstance(target, list):
        ox, oy = 0.0, 0.0
        if step.get("in"):
            r = c.eval(RECT_JS % json.dumps(step["in"]))
            if not r:
                raise RuntimeError(f"要素が無い: {step['in']}")
            ox, oy = r["x"], r["y"]
        return ox + target[0], oy + target[1]
    c.eval(f"document.querySelector({json.dumps(target)})?.scrollIntoView({{block:'center'}})")
    r = c.eval(RECT_JS % json.dumps(target))
    if not r:
        raise RuntimeError(f"要素が無い: {target}")
    return r["x"] + r["w"] / 2, r["y"] + r["h"] / 2


def click(c: CDP, x: float, y: float, mobile: bool, count: int = 1, button: str = "left") -> None:
    for n in range(1, count + 1):
        if mobile:
            tp = [{"x": x, "y": y}]
            c.call("Input.dispatchTouchEvent", {"type": "touchStart", "touchPoints": tp})
            c.call("Input.dispatchTouchEvent", {"type": "touchEnd", "touchPoints": []})
        else:
            for t in ("mousePressed", "mouseReleased"):
                c.call("Input.dispatchMouseEvent",
                       {"type": t, "x": x, "y": y, "button": button, "clickCount": n})
        c.pump(0.05)


def do_step(c: CDP, step: dict, mobile: bool, out: Path, res: dict, view: str, theme: str) -> None:
    if "wait" in step:
        c.pump(step["wait"] / 1000)
    elif "wait_for" in step:
        # DOM の要素は returnByValue で値にならないので、真偽値にしてから返す
        if not wait_js(c, f"!!({step['wait_for']})", step.get("timeout", 20000) / 1000):
            raise RuntimeError("待っても真にならない")
    elif "click" in step:
        x, y = point(c, step, "click")
        if not mobile:
            c.call("Input.dispatchMouseEvent", {"type": "mouseMoved", "x": x, "y": y})
        # "right": true で右クリック（PC だけ）
        click(c, x, y, mobile, 2 if step.get("dbl") else 1, "right" if step.get("right") else "left")
        c.pump(step.get("after", 300) / 1000)
    elif "hover" in step:
        x, y = point(c, step, "hover")
        c.call("Input.dispatchMouseEvent", {"type": "mouseMoved", "x": x, "y": y})
        c.pump(step.get("after", 500) / 1000)
    elif "dblclick_text" in step:
        r = c.eval(FIND_TEXT_JS % json.dumps(step["dblclick_text"]))
        if not r:
            raise RuntimeError("#paper に文字列が無い")
        c.pump(0.2)
        r = c.eval(FIND_TEXT_JS % json.dumps(step["dblclick_text"]))
        click(c, r["x"] + min(r["w"] / 2, 8), r["y"] + r["h"] / 2, mobile, 2)
        c.pump(step.get("after", 500) / 1000)
    elif "select_text" in step:
        if not c.eval(SELECT_TEXT_JS % json.dumps(step["select_text"])):
            raise RuntimeError("#paper に文字列が無い")
        c.pump(step.get("after", 500) / 1000)
    elif "key" in step:
        k = step["key"]
        for t in ("keyDown", "keyUp"):
            p = {"type": t, "key": k, "modifiers": 8 if step.get("shift") else 0}
            if k == "Tab":  # DOM のフォーカスの移動（ブラウザの既定の動き）には keyCode が要る
                p.update({"code": "Tab", "windowsVirtualKeyCode": 9})
            if len(k) == 1:
                p["text" if t == "keyDown" else "unmodifiedText"] = k
            c.call("Input.dispatchKeyEvent", p)
        c.pump(step.get("after", 300) / 1000)
    elif "type" in step:
        c.call("Input.insertText", {"text": step["type"]})
        c.pump(step.get("after", 300) / 1000)
    elif "scroll" in step:
        x, y = point(c, {"click": step["in"]}, "click") if step.get("in") else (200.0, 400.0)
        dy = step["scroll"]
        if mobile:
            c.call("Input.dispatchTouchEvent", {"type": "touchStart", "touchPoints": [{"x": x, "y": y}]})
            for i in range(1, 11):
                c.call("Input.dispatchTouchEvent",
                       {"type": "touchMove", "touchPoints": [{"x": x, "y": y - dy * i / 10}]})
            c.call("Input.dispatchTouchEvent", {"type": "touchEnd", "touchPoints": []})
        else:
            c.call("Input.dispatchMouseEvent", {"type": "mouseWheel", "x": x, "y": y, "deltaX": 0, "deltaY": dy})
        c.pump(step.get("after", 400) / 1000)
    elif "drag" in step:
        # {"drag": [x0, y0], "to": [x1, y1], "in": sel} マウスで押したまま動かす（モバイルでは指）
        x0, y0 = point(c, {"click": step["drag"], "in": step.get("in")}, "click")
        x1, y1 = point(c, {"click": step["to"], "in": step.get("in")}, "click")
        steps = 12
        if mobile:
            c.call("Input.dispatchTouchEvent", {"type": "touchStart", "touchPoints": [{"x": x0, "y": y0}]})
            for i in range(1, steps + 1):
                c.call("Input.dispatchTouchEvent", {"type": "touchMove", "touchPoints": [
                    {"x": x0 + (x1 - x0) * i / steps, "y": y0 + (y1 - y0) * i / steps}]})
                c.pump(0.02)
            c.call("Input.dispatchTouchEvent", {"type": "touchEnd", "touchPoints": []})
        else:
            c.call("Input.dispatchMouseEvent", {"type": "mouseMoved", "x": x0, "y": y0})
            c.call("Input.dispatchMouseEvent",
                   {"type": "mousePressed", "x": x0, "y": y0, "button": "left", "clickCount": 1})
            for i in range(1, steps + 1):
                c.call("Input.dispatchMouseEvent", {"type": "mouseMoved", "button": "left", "buttons": 1,
                       "x": x0 + (x1 - x0) * i / steps, "y": y0 + (y1 - y0) * i / steps})
                c.pump(0.02)
            c.call("Input.dispatchMouseEvent",
                   {"type": "mouseReleased", "x": x1, "y": y1, "button": "left", "clickCount": 1})
        c.pump(step.get("after", 400) / 1000)
    elif "wheel" in step:
        # {"wheel": -100, "at": [x, y], "in": sel, "ctrl": true} ホイール（ctrl なら拡大縮小）
        x, y = point(c, {"click": step.get("at", step.get("in")), "in": step.get("in") if "at" in step else None}, "click")
        c.call("Input.dispatchMouseEvent", {"type": "mouseMoved", "x": x, "y": y})
        c.call("Input.dispatchMouseEvent", {"type": "mouseWheel", "x": x, "y": y, "deltaX": 0,
               "deltaY": step["wheel"], "modifiers": 2 if step.get("ctrl") else 0})
        c.pump(step.get("after", 400) / 1000)
    elif "long_press" in step:
        # {"long_press": [x, y], "in": sel, "to": [x, y]?} 指で長押し（to があればそのまま動かす）
        x, y = point(c, {"click": step["long_press"], "in": step.get("in")}, "click")
        c.call("Input.dispatchTouchEvent", {"type": "touchStart", "touchPoints": [{"x": x, "y": y}]})
        c.pump(step.get("hold", 900) / 1000)
        if "to" in step:
            x1, y1 = point(c, {"click": step["to"], "in": step.get("in")}, "click")
            for i in range(1, 11):
                c.call("Input.dispatchTouchEvent", {"type": "touchMove", "touchPoints": [
                    {"x": x + (x1 - x) * i / 10, "y": y + (y1 - y) * i / 10}]})
                c.pump(0.03)
        c.call("Input.dispatchTouchEvent", {"type": "touchEnd", "touchPoints": []})
        c.pump(step.get("after", 500) / 1000)
    elif "fingers" in step:
        # {"fingers": [[[x, y], …], [[x, y], …]], "n": 12, "hold": 0.3} 指（1 本でも 2 本でも）を始めの位置から終わりの位置まで動かす
        # hold は離す前に止める秒（止めれば慣性が付かない）
        begin, end = step["fingers"]
        points = lambda k: [{"id": i, "x": a[0] + (b[0] - a[0]) * k, "y": a[1] + (b[1] - a[1]) * k}
                            for i, (a, b) in enumerate(zip(begin, end))]
        n = step.get("n", 12)
        c.call("Input.dispatchTouchEvent", {"type": "touchStart", "touchPoints": points(0)})
        c.pump(0.05)
        for i in range(1, n + 1):
            c.call("Input.dispatchTouchEvent", {"type": "touchMove", "touchPoints": points(i / n)})
            c.pump(0.025)
        c.pump(step.get("hold", 0))
        c.call("Input.dispatchTouchEvent", {"type": "touchEnd", "touchPoints": []})
        c.pump(step.get("after", 900) / 1000)
    elif any(k.startswith("a11y_") for k in step):
        a11y_step(c, step, res)
    elif "eval" in step:
        val = c.eval(step["eval"])
        res["evals"].append(f"{step['eval'][:60]} → {json.dumps(val, ensure_ascii=False)[:300]}")
    elif "shot" in step:
        shot(c, step, mobile, out, res, view, theme)
    else:
        raise RuntimeError("知らない手順")


# ───────────── egui の AccessKit（vendor/egui-web-skills の egui_a11y_bridge が window.__egui_a11y に出す） ─────────────

A11Y = "window.__egui_a11y"


def with_a11y(sc: dict) -> str:
    """a11y_ の手順があれば、画面に AccessKit の窓口を作らせる（?a11y=1）。"""
    path = sc.get("path", "/")
    if any(k.startswith("a11y_") for s in sc.get("steps", []) for k in s) and "a11y=1" not in path:
        path += ("&" if "?" in path else "?") + "a11y=1"
    return path


def a11y_act(c: CDP, cmd: dict) -> None:
    wait_js(c, f"!!({A11Y}&&{A11Y}.snapshot().nodes.length)", 20)
    r = c.eval(f"{A11Y}.act({json.dumps(cmd, ensure_ascii=False)})")
    if not r or not r.get("ok"):
        raise RuntimeError((r or {}).get("error", "AccessKit の窓口が無い（?a11y=1 で開いたか）"))
    # 命令が画面に届いたフレームまで待つ
    if not wait_js(c, f"{A11Y}.frame()>={r['until']}", 10):
        raise RuntimeError("画面が描き直されない")
    c.pump(0.1)


def a11y_step(c: CDP, step: dict, res: dict) -> None:
    if "a11y_click" in step:
        a11y_act(c, {"action": "click", "target": step["a11y_click"]})
    elif "a11y_type" in step:
        a11y_act(c, {"action": "type", "target": step["a11y_type"], "text": step["text"],
                     "replace": step.get("replace", True)})
    elif "a11y_key" in step:
        a11y_act(c, {"action": "key", "key": step["a11y_key"], "modifiers": step.get("modifiers", [])})
    elif "a11y_wait" in step:
        q = json.dumps(step["a11y_wait"], ensure_ascii=False)
        if not wait_js(c, f"(({A11Y}&&{A11Y}.find({q}))||[]).length>0", step.get("timeout", 10000) / 1000):
            raise RuntimeError(f"待っても出てこない: {q}")
    elif "a11y_outline" in step:
        wait_js(c, f"!!({A11Y}&&{A11Y}.snapshot().nodes.length)", 20)
        res["evals"].append("a11y_outline →\n" + (c.eval(f"{A11Y}.outline()") or "")[:4000])
    else:
        raise RuntimeError("知らない a11y_ の手順")


def shot(c: CDP, step: dict, mobile: bool, out: Path, res: dict, view: str, theme: str) -> None:
    name = step["shot"]
    c.pump(step.get("before", 200) / 1000)
    clip = None
    if step.get("clip"):
        r = c.eval(RECT_JS % json.dumps(step["clip"]))
        if r and r["w"] > 0:
            clip = {"x": r["x"], "y": r["y"], "width": r["w"], "height": r["h"], "scale": 1}
    png = c.call("Page.captureScreenshot", {"format": "png", **({"clip": clip} if clip else {})})["data"]
    (out / f"{name}.png").write_bytes(base64.b64decode(png))
    w = clip["width"] if clip else VIEWS[view]["width"]
    h = clip["height"] if clip else VIEWS[view]["height"]
    s = min(1.0, VIEW_MAX_W / w)
    vclip = dict(clip or {"x": 0, "y": 0, "width": w, "height": h}, scale=s)
    jpg = c.call("Page.captureScreenshot", {"format": "jpeg", "quality": 70, "clip": vclip})["data"]
    (out / f"{name}.jpg").write_bytes(base64.b64decode(jpg))
    audit = c.eval(AUDIT_JS % ("true" if mobile else "false")) or {}
    for k, vals in audit.items():
        cur = res["audit"].setdefault(k, [] if isinstance(vals, list) else vals)
        if isinstance(vals, list):
            cur.extend(x for x in vals if x not in cur)
    res["shots"].append({"name": name, "jpg": str((out / f"{name}.jpg").relative_to(ROOT)),
                         "size": f"{round(w * s)}x{round(h * s)}"})


def collect_events(c: CDP, res: dict) -> None:
    errs: dict[str, int] = {}
    warns: dict[str, int] = {}
    http: dict[str, int] = {}

    def bump(d: dict, k: str) -> None:
        if any(x in k for x in IGNORE_CONSOLE):
            return
        d[k[:200]] = d.get(k[:200], 0) + 1

    reqs: dict[str, str] = {}
    for e in c.events:
        m, p = e.get("method"), e.get("params", {})
        if m == "Runtime.consoleAPICalled" and p.get("type") in ("error", "warning", "assert"):
            text = " ".join(str(a.get("value", a.get("description", ""))) for a in p.get("args", []))
            bump(errs if p["type"] != "warning" else warns, text.replace("\n", " "))
        elif m == "Runtime.exceptionThrown":
            d = p.get("exceptionDetails", {})
            bump(errs, "例外: " + ((d.get("exception") or {}).get("description") or d.get("text", "")).split("\n")[0])
        elif m == "Log.entryAdded" and p.get("entry", {}).get("level") == "error":
            en = p["entry"]
            if en.get("source") != "network":  # ネットワークは下でまとめる
                bump(errs, en.get("text", ""))
        elif m == "Network.requestWillBeSent":
            reqs[p["requestId"]] = p["request"]["url"]
        elif m == "Network.responseReceived" and p["response"]["status"] >= 400:
            u = p["response"]["url"].split("?")[0]
            bump(http, f"{p['response']['status']} {u}")
        elif m == "Network.loadingFailed" and not p.get("canceled"):
            bump(http, f"失敗 {p.get('errorText')} {reqs.get(p['requestId'], '?').split('?')[0]}")
    res["console_errors"] = errs
    res["console_warnings"] = warns
    res["http_errors"] = http


# ───────────── 報告 ─────────────


def fmt_counts(d: dict) -> str:
    return "; ".join(f"{k}{f' ×{n}' if n > 1 else ''}" for k, n in list(d.items())[:6]) + (
        f" …ほか {len(d) - 6} 件" if len(d) > 6 else "")


def report(label: str, server: dict, scs: list[tuple[dict, list[dict]]], path: Path) -> int:
    lines = [f"# UI スナップ: {label}（{server.get('ref', '?')} {server.get('version', '')}）", ""]
    problems = 0
    for sc, runs in scs:
        lines.append(f"## {sc.get('name', 'scenario')}  `{sc.get('path', '/')}`")
        for r in runs:
            nav = r.get("nav") or {}
            lines.append(f"### {r['view']}-{r['theme']} {r['size']}  canvas {r.get('canvas_ready_ms')}ms"
                         f"  load {nav.get('load', '?')}ms")
            for s in r["shots"]:
                lines.append(f"- 撮影 `{s['name']}` {s['size']}: {s['jpg']}")
            for e in r["evals"]:
                lines.append(f"- eval: {e}")
            for key, title in (("step_errors", "手順の失敗"),):
                for e in r[key]:
                    problems += 1
                    lines.append(f"- **{title}**: {e}")
            for key, title in (("console_errors", "console エラー"), ("http_errors", "HTTP エラー"),
                               ("console_warnings", "console 警告")):
                if r[key]:
                    problems += len(r[key]) if key != "console_warnings" else 0
                    lines.append(f"- **{title}**: {fmt_counts(r[key])}")
            for k, v in r["audit"].items():
                if k.endswith("_more"):
                    continue
                problems += 1
                more = r["audit"].get(k + "_more")
                val = "; ".join(v) if isinstance(v, list) else str(v)
                lines.append(f"- **{LABELS.get(k, k)}**: {val}{f' …ほか {more} 件' if more else ''}")
        lines.append("")
    path.write_text("\n".join(lines))
    return problems


def load_scenarios(arg: str) -> list[dict]:
    if arg == "home":
        return [{"name": "home", "path": "/", "steps": [{"shot": "home"}]}]
    if arg.startswith("paper="):
        url = arg[6:]
        return [{"name": "paper", "path": "/?paper=" + urllib.request.quote(url, safe=":/"), "steps": [
            {"wait_for": "document.querySelector('#paper p, #paper .ltx_para')", "timeout": 45000},
            {"wait": 1000}, {"shot": "paper"}]}]
    data = json.loads(Path(arg).read_text())
    return data if isinstance(data, list) else [data]


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("scenario")
    ap.add_argument("--port", type=int, default=18080)
    ap.add_argument("--label", default="after")
    ap.add_argument("--views")
    ap.add_argument("--themes")
    ap.add_argument("--out")
    ap.add_argument("--no-reset", action="store_true", help="撮影の前に DB をスナップショットへ戻さない")
    a = ap.parse_args()
    if a.port == 8080:
        die("8080 は本番のサーバーです。scripts/ui_server.py start で別のサーバーを起動してください")
    d = WORK / f"srv-{a.port}"
    if not (d / "server.json").exists():
        die(f"ポート {a.port} のサーバーがありません（scripts/ui_server.py start）")
    if not a.no_reset:  # 前の撮影で引いた語・読んだ位置などが残ると、前後の比較で差に見えてしまう
        r = subprocess.run([sys.executable, str(ROOT / "scripts" / "ui_server.py"), "reset", "--port", str(a.port)],
                           capture_output=True, text=True)
        if r.returncode != 0:
            die(r.stderr.strip()[-300:])
    server = json.loads((d / "server.json").read_text())
    token = (d / "session").read_text().strip() if (d / "session").exists() else ""
    base = f"http://127.0.0.1:{a.port}"
    out = Path(a.out) if a.out else WORK / "shots" / a.label
    shutil.rmtree(out, ignore_errors=True)
    out.mkdir(parents=True)
    scenarios = load_scenarios(a.scenario)
    browser = launch_browser()
    results = []
    try:
        for sc in scenarios:
            runs = []
            views = a.views.split(",") if a.views else sc.get("views", ["desktop", "mobile"])
            themes = a.themes.split(",") if a.themes else sc.get("themes", ["light"])
            for view in views:
                if view not in VIEWS:
                    die(f"知らないビュー: {view}（{', '.join(VIEWS)}）")
                for theme in themes:
                    runs.append(one_run(base, token, sc, view, theme,
                                        out / sc.get("name", "scenario") / f"{view}-{theme}"))
            results.append((sc, runs))
    finally:
        quit_browser(browser)
    (out / "report.json").write_text(json.dumps([{"scenario": s, "runs": r} for s, r in results],
                                                ensure_ascii=False, indent=1))
    n = report(a.label, server, results, out / "report.md")
    shots = sum(len(r["shots"]) for _, runs in results for r in runs)
    print(json.dumps({"report": str((out / "report.md").relative_to(ROOT)), "shots": shots, "problems": n},
                     ensure_ascii=False))


if __name__ == "__main__":
    main()
