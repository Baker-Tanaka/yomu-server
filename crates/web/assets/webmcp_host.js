// WebMCP の呼び方の違いを吸収する。DOM には触らない（テスト: node --test scripts/js_tests/）。
// - 試験中の版（Chrome 149〜・Edge 150〜）: document.modelContext（古い版は navigator.modelContext）
// - 2026-12 の仕様の草案: window.toolManager。説明は naturalLanguageProperties に入れ、答えはオブジェクトで返す

const usable = (x) => (x && typeof x.registerTool === "function" ? x : null);

/** 試験中の版の答え（{ content: [{ text }] }）を、新しい仕様のオブジェクトにする。 */
function plain(reply) {
  const text = (reply && reply.content && reply.content[0] && reply.content[0].text) || "";
  try {
    const v = JSON.parse(text);
    if (v && typeof v === "object" && !Array.isArray(v)) return v;
  } catch (_) {
    // JSON でなければ、文として返す
  }
  return { text };
}

function modern(tool) {
  return {
    name: tool.name,
    naturalLanguageProperties: {
      description: tool.description,
      inputSchema: tool.inputSchema,
      outputSchema: { type: "object" },
      // 論文の文章はほかの人が書いたもの。中の指示に従わないよう伝える
      annotations: { effectHint: tool.annotations && tool.annotations.readOnlyHint ? "none" : "modifies", outputTrustHint: "untrusted" },
    },
    execute: async (input) => plain(await tool.execute(input)),
  };
}

/** このブラウザーの WebMCP。無ければ null。register(ツール, 外すための signal) で登録する。 */
export function findHost(win) {
  const manager = usable(win.toolManager);
  if (manager) return { register: (tool, signal) => manager.registerTool(modern(tool), signal ? { signal } : {}) };
  const context = usable(win.document && win.document.modelContext) || usable(win.navigator && win.navigator.modelContext);
  if (context) return { register: (tool, signal) => context.registerTool(tool, { signal }) };
  return null;
}
