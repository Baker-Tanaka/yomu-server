// WebMCP（ブラウザーの AI エージェント向けのツール。#111）。
// ブラウザーが document.modelContext（古い版は navigator.modelContext）を持つときだけ、webmcp.rs が import() して install() を呼ぶ。
// - ツールはこのタブのログイン（Cookie）で同じオリジンの API を呼ぶ。トークンは使わない・渡さない
// - 書き込む（取り込む・系統図を作る）ツールは、実行の前に利用者に確かめる（confirm）。断られたら何もしない
// - 名前は shared の ai_import::WEBMCP_TOOLS と同じ（テストで確かめる）

const MAX_ITEMS = 50;

function context() {
  return document.modelContext || navigator.modelContext || null;
}

function text(value) {
  return { content: [{ type: "text", text: typeof value === "string" ? value : JSON.stringify(value) }] };
}

async function api(method, path, body) {
  const res = await fetch(path, {
    method,
    credentials: "same-origin",
    headers: body === undefined ? {} : { "Content-Type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const raw = await res.text();
  let data = null;
  try {
    data = raw ? JSON.parse(raw) : null;
  } catch (_) {
    data = raw;
  }
  if (!res.ok) {
    const msg = data && data.error ? data.error : `HTTP ${res.status}`;
    throw new Error(msg);
  }
  return data;
}

function matches(fields, query) {
  const terms = String(query || "").toLowerCase().split(/\s+/).filter(Boolean);
  const hay = fields.map((f) => String(f || "").toLowerCase());
  return terms.every((t) => hay.some((h) => h.includes(t)));
}

/// 区分が社外秘・極秘のものの鍵。AI エージェントは社外のサービスのことがあるので、題名も渡さない。
/// 区分を読めなければ例外になり、ツールは何も返さない。
function withheld(lib) {
  return new Set((lib.secrecy || []).filter(([, level]) => level === "confidential" || level === "secret").map(([key]) => key));
}

function tools(spec, template) {
  return [
    {
      name: "yomu_search_my_library",
      description: "Search the user's Yomu library (My Library) by words in title, authors, tags or id. Returns up to 50 papers.",
      inputSchema: {
        type: "object",
        properties: { query: { type: "string", description: "Space separated words. Empty returns the newest papers." } },
      },
      annotations: { readOnlyHint: true },
      execute: async ({ query } = {}) => {
        const lib = await api("GET", "/api/my-library");
        const tags = new Map((lib.item_tags || []).map(([k, t]) => [k, t]));
        const hidden = withheld(lib);
        const items = (lib.items || [])
          .filter((i) => !hidden.has(i.paper_id))
          .filter((i) => matches([i.title, (i.authors || []).join(" "), (tags.get(i.paper_id) || []).join(" "), i.paper_id], query))
          .slice(0, MAX_ITEMS)
          .map((i) => ({ id: i.paper_id, title: i.title, authors: i.authors, tags: tags.get(i.paper_id) || [] }));
        return text(items);
      },
    },
    {
      name: "yomu_list_trees",
      description: "List the paper-graph trees (projects) the user can see in Yomu. tree id 0 is the user's default tree.",
      inputSchema: { type: "object", properties: {} },
      annotations: { readOnlyHint: true },
      execute: async () => {
        const r = await api("GET", "/api/library/trees");
        return text((r.trees || []).map((t) => ({ id: t.id, name: t.name, owner: t.owner, mine: t.mine, papers: t.count })));
      },
    },
    {
      name: "yomu_get_tree",
      description: "Get the papers (arXiv id, title, parent) saved in one paper-graph tree of Yomu.",
      inputSchema: {
        type: "object",
        properties: { tree_id: { type: "integer", description: "Tree id from yomu_list_trees (0 = default tree)." } },
        required: ["tree_id"],
      },
      annotations: { readOnlyHint: true },
      execute: async ({ tree_id }) => {
        const id = Number.isInteger(tree_id) ? tree_id : 0;
        const r = await api("GET", `/api/library?tree=${encodeURIComponent(id)}`);
        const hidden = withheld(await api("GET", "/api/my-library"));
        return text(
          (r.nodes || [])
            .filter((n) => !hidden.has(n.paper_id))
            .map((n) => ({ id: n.paper_id, title: n.title, parent: hidden.has(n.parent_id) ? null : n.parent_id || null })),
        );
      },
    },
    {
      name: "yomu_lineage_spec",
      description: "How to write a Yomu lineage chart (系統図) in XML, with a template.",
      inputSchema: { type: "object", properties: {} },
      annotations: { readOnlyHint: true },
      execute: async () => text(`${spec}\n\nTemplate:\n${template}`),
    },
    {
      name: "yomu_import_papers",
      description:
        "Import researched papers into the user's Yomu library with tags and notes. The user confirms before anything is saved. " +
        "papers[].id is an arXiv id; tags are short labels; note is Japanese Markdown explaining why the paper was chosen.",
      inputSchema: {
        type: "object",
        properties: {
          ai: { type: "string", description: "Name of the AI agent (e.g. Claude)." },
          purpose: { type: "string", description: "What the research was about." },
          papers: {
            type: "array",
            items: {
              type: "object",
              properties: {
                id: { type: "string" },
                title: { type: "string" },
                authors: { type: "array", items: { type: "string" } },
                tags: { type: "array", items: { type: "string" } },
                note: { type: "string" },
              },
              required: ["id", "title"],
            },
          },
          lineage: { type: "string", description: "Optional lineage chart XML (see yomu_lineage_spec)." },
        },
        required: ["ai", "purpose", "papers"],
      },
      annotations: { readOnlyHint: false },
      execute: async ({ ai, purpose, papers, lineage } = {}) => {
        const list = Array.isArray(papers) ? papers : [];
        const ok = window.confirm(
          `AI（${ai || "不明"}）が「${purpose || ""}」の論文 ${list.length} 件${lineage ? "と系統図" : ""}を、あなたのマイライブラリに取り込もうとしています。取り込みますか？`,
        );
        if (!ok) return text({ imported: 0, cancelled: true, message: "利用者が取り込みを断りました" });
        const r = await api("POST", "/api/import", {
          ai: String(ai || ""),
          purpose: String(purpose || ""),
          papers: list.map((p) => ({
            id: String(p.id || ""),
            title: String(p.title || ""),
            authors: Array.isArray(p.authors) ? p.authors.map(String) : [],
            tags: Array.isArray(p.tags) ? p.tags.map(String) : [],
            note: String(p.note || ""),
            pdf: "",
          })),
          lineage: lineage ? String(lineage) : "",
        });
        window.dispatchEvent(new CustomEvent("yomu-webmcp-changed"));
        return text(r);
      },
    },
    {
      name: "yomu_create_lineage",
      description: "Create a lineage chart (系統図) in Yomu's paper graph from XML (see yomu_lineage_spec). The user confirms first.",
      inputSchema: {
        type: "object",
        properties: { xml: { type: "string", description: "The lineage chart XML." } },
        required: ["xml"],
      },
      annotations: { readOnlyHint: false },
      execute: async ({ xml } = {}) => {
        const ok = window.confirm("AI が論文グラフに系統図を作ろうとしています。作りますか？");
        if (!ok) return text({ cancelled: true, message: "利用者が断りました" });
        const r = await api("POST", "/api/lineage", { xml: String(xml || "") });
        window.dispatchEvent(new CustomEvent("yomu-webmcp-changed"));
        return text(r);
      },
    },
  ];
}

let controller = null;

/// ツールを登録する。登録した数を返す（WebMCP が無ければ 0）。もう一度呼ぶと前の登録を外して登録し直す。
export async function install(spec, template) {
  const mc = context();
  if (!mc || typeof mc.registerTool !== "function") return 0;
  uninstall();
  controller = new AbortController();
  let count = 0;
  for (const tool of tools(spec, template)) {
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

/// 登録を外す（ログアウトしたとき）。
export function uninstall() {
  const mc = context();
  if (controller) {
    controller.abort();
    controller = null;
  }
  if (mc && typeof mc.unregisterTool === "function") {
    for (const t of tools("", "")) {
      try {
        mc.unregisterTool(t.name);
      } catch (_) {
        // 登録していなければ何もしない
      }
    }
  }
}
