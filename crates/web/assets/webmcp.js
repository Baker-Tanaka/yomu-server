// WebMCP（ブラウザーの AI エージェント向けのツール。#111）。
// ブラウザーが document.modelContext（古い版は navigator.modelContext）を持つときだけ、webmcp.rs が import() して install() を呼ぶ。
// - ツールはこのタブのログイン（Cookie）で /api/agent/* を呼ぶ。渡してよい範囲・一時停止・情報の区分はサーバーが確かめる
// - 書き込むツールは、画面の中の確認（agent_live.js）で利用者が選んでから動く。ページは止めない
// - 名前は shared の agent::AGENT_TOOLS と同じ（テストで確かめる）
import { cancelled } from "/agent_core.js";
import * as live from "/agent_live.js";

let hooks = {};
let nextId = 1;
let pending = new AbortController();

function context() {
  return document.modelContext || navigator.modelContext || null;
}

function reply(value) {
  return { content: [{ type: "text", text: typeof value === "string" ? value : JSON.stringify(value) }] };
}

/** 動いているものを止める。`why`（paused・closed）は、確認を待っている AI への返事になる。 */
function stopAll(why) {
  const e = new DOMException(cancelled(why).message, "AbortError");
  e.why = why;
  pending.abort(e);
  pending = new AbortController();
}

async function api(method, path, body) {
  const res = await fetch(path, {
    method,
    credentials: "same-origin",
    signal: pending.signal,
    headers: body === undefined ? {} : { "Content-Type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const raw = await res.text();
  let data = raw;
  try {
    data = raw ? JSON.parse(raw) : null;
  } catch (_) {
    // JSON でなければ文字のまま
  }
  if (!res.ok) {
    const e = new Error(data && data.error ? data.error : `HTTP ${res.status}`);
    e.refused = res.status === 403;
    throw e;
  }
  return data;
}

const str = (v) => (typeof v === "string" ? v : v === undefined || v === null ? "" : String(v));
const list = (v) => (Array.isArray(v) ? v : []);

/** 動きを画面に出しながら run() を実行する。run は { value, passed, ... } を返す。 */
async function track(tool, label, args, run) {
  const id = nextId++;
  const ai = str(args && args.ai);
  live.emit({ type: "start", id, tool, label, ai, detail: str(args && (args.query || args.question || args.purpose)), at: Date.now() });
  try {
    const out = await run(id, ai);
    live.emit({
      type: "end", id, ok: true, at: Date.now(), cancelled: out.cancelled, passed: out.passed, undo: out.undo,
      result: typeof out.value === "string" ? out.value : JSON.stringify(out.value, null, 2),
    });
    return reply(out.value);
  } catch (e) {
    const message = e && e.message ? e.message : String(e);
    live.emit({ type: "end", id, ok: false, error: message, refused: Boolean(e && e.refused), at: Date.now() });
    // 例外にすると、ブラウザーが理由を「Tool execution failed.」に置き換えてエージェントに届かない
    return { ...reply({ error: message }), isError: true };
  }
}

/** サーバーが答えを作るツール。 */
const ask = (tool, label, extra) => (args = {}) =>
  track(tool, label, args, async (_, ai) => {
    const more = extra ? extra(args) : args;
    const r = await api("POST", "/api/agent/call", { tool, args: more, ai });
    return { value: r.result, passed: r.passed };
  });

/** 書き込みの前に、止めていないかを確かめる（確認を出してから断らないように）。 */
async function checkOpen() {
  const s = await api("GET", "/api/agent/settings");
  if (!s.policy.enabled) throw new Error("このサーバーでは、AI エージェントとの連携を使えません");
  if (s.prefs.paused) throw new Error("利用者が AI エージェントを一時停止しています");
}

function changed() {
  window.dispatchEvent(new CustomEvent("yomu-webmcp-changed"));
}

const baseId = (id) => str(id).trim().replace(/^https?:\/\/(www\.)?arxiv\.org\/(abs|pdf|html)\//i, "").replace(/\.pdf$/i, "").replace(/v\d+$/, "");

async function importPapers(id, ai, args) {
  await checkOpen();
  const papers = list(args.papers);
  const xml = str(args.lineage).trim();
  if (!papers.length && !xml) throw new Error("papers が空です");
  if (papers.length > 100) throw new Error("papers は 1 回に 100 件までです");
  const owned = new Set(list((await api("GET", "/api/my-library")).items).map((i) => i.paper_id));
  live.emit({ type: "approval", id, count: papers.length });
  const choice = await live.approve(
    {
      kind: "import", ai, purpose: str(args.purpose), lineage: lineageTitle(xml), skipped: list(args.skipped).length,
      items: papers.map((p) => ({
        id: str(p.id), title: str(p.title) || str(p.id), reason: str(p.reason) || str(p.note), owned: owned.has(baseId(p.id)),
      })),
    },
    pending.signal,
  );
  if (!choice.ok) {
    return { cancelled: true, passed: "取りやめたことと、その理由だけを伝えました", value: { imported: 0, ...cancelled(choice.why) } };
  }
  const picked = papers.filter((_, i) => choice.picked.has(i));
  // 選ばれなかった論文と、利用者が書いた「外す理由」
  const left = papers.map((p, i) => ({ p, why: choice.reasons.get(i) || "" })).filter((_, i) => !choice.picked.has(i));
  live.emit({ type: "approved", id, count: picked.length });
  const research = await api("POST", "/api/agent/research", {
    ai, purpose: str(args.purpose), summary: str(args.summary),
    skipped: [
      ...left.map(({ p, why }) => ({ id: str(p.id), title: str(p.title), reason: why, ai_reason: str(p.reason), by_user: true })),
      ...list(args.skipped).map((p) => ({ id: str(p.id), title: str(p.title), reason: str(p.reason), by_user: false })),
    ],
  });
  // 前から持っている論文は、断られたのではない。社外秘のものはサーバーが除くので、ただ「選ばれなかった」になる
  const mine = new Set(list(research.owned));
  const isMine = ({ p }) => mine.has(baseId(p.id));
  const brief = ({ p, why }) => ({ id: str(p.id), title: str(p.title), ...(why ? { reason: why } : {}) });
  const total = picked.length + (xml && choice.lineage ? 1 : 0);
  const items = [];
  let imported = 0;
  let lineage = null;
  let stopReason = "";
  try {
    for (const p of picked) {
      let r;
      try {
        r = await api("POST", `/api/agent/research/${research.id}/paper`, {
          paper: { id: str(p.id), title: str(p.title), authors: list(p.authors).map(str), tags: list(p.tags).map(str), note: str(p.note), pdf: "" },
          reason: str(p.reason) || str(p.note),
        });
      } catch (e) {
        if (e.name === "AbortError") throw e;
        r = { ok: false, title: str(p.title), message: e.message };
      }
      items.push(r);
      if (r.ok) imported += 1;
      live.emit({ type: "step", id, done: items.length, total, title: r.title || str(p.id), ok: r.ok, message: r.ok ? "" : r.message });
    }
    if (xml && choice.lineage) {
      try {
        const made = await api("POST", "/api/agent/lineage", { xml, ai, research_id: research.id });
        lineage = { ok: true, title: made.title };
      } catch (e) {
        if (e.name === "AbortError") throw e;
        lineage = { ok: false, message: e.message };
      }
      live.emit({ type: "step", id, done: total, total, title: "系統図", ok: lineage.ok, message: lineage.message });
    }
  } catch (e) {
    if (e.name !== "AbortError") throw e;
    // 途中で止めた: そこまでの分は取り込んである
    stopReason = e.why || "closed";
  }
  changed();
  const stopped = Boolean(stopReason);
  return {
    undo: imported || (lineage && lineage.ok) ? research.id : 0,
    passed: `${imported} 件を取り込んだ結果${stopped ? "（途中で止めました）" : ""}`,
    value: {
      imported, items, lineage, stopped, ...(stopped ? { stop_reason: stopReason } : {}),
      already_owned: left.filter(isMine).map(brief), not_selected_by_user: left.filter((x) => !isMine(x)).map(brief),
    },
  };
}

/** 系統図の XML の題名（読めなければ「系統図」。無ければ空）。中身はサーバーが確かめる。 */
function lineageTitle(xml) {
  if (!xml) return "";
  const root = new DOMParser().parseFromString(xml, "application/xml").documentElement;
  return (root && root.getAttribute && root.getAttribute("title")) || "系統図";
}

async function createLineage(id, ai, args) {
  await checkOpen();
  const xml = str(args.xml).trim();
  if (!xml) throw new Error("xml が空です");
  live.emit({ type: "approval", id, count: 1 });
  const choice = await live.approve({ kind: "lineage", ai, purpose: "", lineage: lineageTitle(xml), items: [], skipped: 0 }, pending.signal);
  if (!choice.ok) return { cancelled: true, passed: "取りやめたことと、その理由だけを伝えました", value: cancelled(choice.why) };
  live.emit({ type: "approved", id, count: 1 });
  const made = await api("POST", "/api/agent/lineage", { xml, ai });
  live.emit({ type: "step", id, done: 1, total: 1, title: made.title, ok: true });
  changed();
  return { passed: `系統図「${made.title}」を作った結果`, value: made };
}

async function draftComment(_, ai, args) {
  const r = await api("POST", "/api/agent/call", { tool: "yomu_draft_comment", args: { body: str(args.body) }, ai });
  if (!hooks.draft || !hooks.draft(str(args.body).trim())) throw new Error("利用者が論文を開いていないので、下書きを入れられません");
  return { value: r.result, passed: r.passed };
}

const AI = { type: "string", description: "Your name (e.g. Claude). Shown to the user." };
const obj = (properties, required = []) => ({ type: "object", properties: { ...properties, ai: AI }, required });
const S = (description) => ({ type: "string", description });
const PAPER = {
  id: S("arXiv id or URL"), title: S("Title as published"), authors: { type: "array", items: { type: "string" } },
  tags: { type: "array", items: { type: "string" }, description: "Up to 10 short labels." },
  note: S("Japanese Markdown: key points."), reason: S("One Japanese sentence: why this paper was chosen. Shown when the user approves."),
};

function tools() {
  const read = { readOnlyHint: true };
  const write = { readOnlyHint: false };
  return [
    {
      name: "yomu_search_my_library", annotations: read, inputSchema: obj({ query: S("Space separated words. Empty returns the newest papers.") }),
      description: "Search the user's Yomu library by words in title, authors, tags or id. Returns up to 50 papers.",
      execute: ask("yomu_search_my_library", "論文を探す"),
    },
    {
      name: "yomu_check_papers", annotations: read,
      inputSchema: obj({ papers: { type: "array", items: { type: "object", properties: { id: PAPER.id, title: PAPER.title } } } }, ["papers"]),
      description: "Check up to 100 candidate papers: 'owned', 'skipped_before' (with the reason, and skipped_by: 'user' or 'ai') or 'new'. Call this before recommending papers.",
      execute: ask("yomu_check_papers", "持っているか確かめる"),
    },
    {
      name: "yomu_list_trees", annotations: read, inputSchema: obj({}),
      description: "List the paper-graph trees (projects) the user can see. Tree id 0 is the user's default tree.",
      execute: ask("yomu_list_trees", "ツリーの一覧"),
    },
    {
      name: "yomu_get_tree", annotations: read, inputSchema: obj({ tree_id: { type: "integer", description: "Tree id (0 = default tree)." } }, ["tree_id"]),
      description: "Get the papers (id, title, parent) saved in one paper-graph tree.",
      execute: ask("yomu_get_tree", "ツリーを読む"),
    },
    {
      name: "yomu_current_reading", annotations: read, inputSchema: obj({}),
      description: "The paper the user is reading now, and the text they selected (if the user allows excerpts). Use it for requests like 'find follow-ups to this method'.",
      execute: ask("yomu_current_reading", "読んでいる論文", () => (hooks.reading ? JSON.parse(hooks.reading()) : {})),
    },
    {
      name: "yomu_ask_library", annotations: read, inputSchema: obj({ question: S("One question, in Japanese or English."), tag: S("Only papers with this tag.") }, ["question"]),
      description: "Ask a question over the user's own papers and reports. A local model answers with sources. Takes about 10-30 seconds.",
      execute: ask("yomu_ask_library", "ライブラリに質問"),
    },
    {
      name: "yomu_get_card", annotations: read, inputSchema: obj({ id: S("Paper id from another tool.") }, ["id"]),
      description: "Read the key-point card (goal, method, result, limit) of one paper, if the user has made one. Use it for comparison tables.",
      execute: ask("yomu_get_card", "要点を読む"),
    },
    {
      name: "yomu_get_glossary", annotations: read, inputSchema: obj({ query: S("Filter words. Empty returns all.") }),
      description: "The fixed Japanese translations of technical terms in the user's organization. Use them when writing Japanese.",
      execute: ask("yomu_get_glossary", "用語集を読む"),
    },
    {
      name: "yomu_lineage_spec", annotations: read, inputSchema: obj({}),
      description: "How to write a lineage chart (系統図) in XML, with a template.",
      execute: ask("yomu_lineage_spec", "系統図の書き方"),
    },
    {
      name: "yomu_import_papers", annotations: write,
      inputSchema: obj(
        {
          purpose: S("What the research was about."), summary: S("Japanese Markdown: findings of the whole research. Kept in the research record."),
          papers: { type: "array", items: { type: "object", properties: PAPER, required: ["id", "title"] } },
          skipped: { type: "array", description: "Candidates you decided not to recommend, with reasons.", items: { type: "object", properties: { id: PAPER.id, title: PAPER.title, reason: S("Why it was not chosen (Japanese).") } } },
          lineage: S("Optional lineage chart XML (see yomu_lineage_spec)."),
        },
        ["ai", "purpose", "papers"],
      ),
      description: "Propose researched papers for the user's library. The user picks which ones to keep, so the call can take minutes. The result tells which were already owned and which the user did not select. If the call is cancelled, see reason: only 'declined' means the user said no. Creates a research record.",
      execute: (args = {}) => track("yomu_import_papers", "論文を取り込む", args, (id, ai) => importPapers(id, ai, args)),
    },
    {
      name: "yomu_create_lineage", annotations: write, inputSchema: obj({ xml: S("The lineage chart XML.") }, ["xml"]),
      description: "Create a lineage chart (系統図) from XML (see yomu_lineage_spec). The user confirms first.",
      execute: (args = {}) => track("yomu_create_lineage", "系統図を作る", args, (id, ai) => createLineage(id, ai, args)),
    },
    {
      name: "yomu_draft_comment", annotations: write, inputSchema: obj({ body: S("The comment in Japanese (up to 2000 characters).") }, ["body"]),
      description: "Put a draft into the reading-group comment box of the paper the user is reading. It is not posted; the user edits and sends it.",
      execute: (args = {}) => track("yomu_draft_comment", "コメントの下書き", args, (id, ai) => draftComment(id, ai, args)),
    },
  ];
}

let controller = null;

/// ツールを登録する。登録した数を返す（WebMCP が無い・管理者が切っていれば 0）。もう一度呼ぶと前の登録を外して登録し直す。
/// `h`: { reading(): 読んでいる論文の JSON, draft(文): 下書きを入れたら true, openResearch() }
export async function install(h) {
  hooks = h || {};
  uninstall();
  const settings = await api("GET", "/api/agent/settings");
  live.mount({
    settings,
    save: (prefs) => api("PUT", "/api/agent/settings", prefs),
    undo: async (id) => {
      const r = await api("POST", `/api/agent/research/${id}/undo`);
      changed();
      return r;
    },
    stop: () => stopAll("paused"),
    openResearch: () => hooks.openResearch && hooks.openResearch(),
  });
  const mc = context();
  if (!settings.policy.enabled || !mc || typeof mc.registerTool !== "function") return 0;
  controller = new AbortController();
  let count = 0;
  for (const tool of tools()) {
    try {
      // 新しい版は Promise を返し、signal で外せる。古い版は同期で、unregisterTool で外す
      await mc.registerTool(tool, { signal: controller.signal });
      count += 1;
    } catch (e) {
      console.warn("WebMCP: registerTool failed", tool.name, e);
    }
  }
  return count;
}

/// 動きの見本を見せる（何も送らない・保存しない）。
export function demo() {
  live.demo();
}

/// 登録を外す（ログアウトしたとき）。動いているものも止める。
export function uninstall() {
  stopAll("closed");
  live.unmount();
  const mc = context();
  if (controller) {
    controller.abort();
    controller = null;
  }
  if (mc && typeof mc.unregisterTool === "function") {
    for (const t of tools()) {
      try {
        mc.unregisterTool(t.name);
      } catch (_) {
        // 登録していなければ何もしない
      }
    }
  }
}
