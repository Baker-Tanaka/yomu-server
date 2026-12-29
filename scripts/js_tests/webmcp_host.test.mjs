// WebMCP の呼び方の違いを吸収する部品（crates/web/assets/webmcp_host.js）のテスト。
import assert from "node:assert/strict";
import test from "node:test";
import { findHost } from "../../crates/web/assets/webmcp_host.js";

const tool = {
  name: "yomu_ask",
  description: "Ask",
  inputSchema: { type: "object", properties: {} },
  annotations: { readOnlyHint: true },
  execute: async () => ({ content: [{ type: "text", text: '{"answer":1}' }] }),
};
const manager = () => {
  const calls = [];
  return { calls, registerTool: async (t, o) => void calls.push([t, o]) };
};

test("無いブラウザーでは null", () => {
  assert.equal(findHost({ document: {}, navigator: {} }), null);
  assert.equal(findHost({}), null);
  assert.equal(findHost({ document: { modelContext: {} } }), null);
});

test("試験中の版には、そのままの形で渡す", async () => {
  for (const win of [{ document: { modelContext: manager() } }, { navigator: { modelContext: manager() } }]) {
    const signal = new AbortController().signal;
    await findHost(win).register(tool, signal);
    const m = (win.document || win.navigator).modelContext;
    assert.equal(m.calls[0][0], tool);
    assert.equal(m.calls[0][1].signal, signal);
  }
});

test("新しい仕様（toolManager）があれば、そちらを新しい形で使う", async () => {
  const win = { toolManager: manager(), document: { modelContext: manager() } };
  await findHost(win).register(tool, undefined);
  assert.equal(win.document.modelContext.calls.length, 0);
  const t = win.toolManager.calls[0][0];
  assert.deepEqual(Object.keys(t).sort(), ["execute", "name", "naturalLanguageProperties"]);
  const n = t.naturalLanguageProperties;
  assert.equal(n.description, "Ask");
  assert.equal(n.inputSchema, tool.inputSchema);
  assert.equal(n.outputSchema.type, "object");
  // 論文の文章はほかの人が書いたものなので、信用できない中身だと伝える
  assert.deepEqual(n.annotations, { effectHint: "none", outputTrustHint: "untrusted" });
  assert.deepEqual(await t.execute({}), { answer: 1 });
});

test("新しい仕様では、文だけの答えも失敗もオブジェクトで返す", async () => {
  const win = { toolManager: manager() };
  const run = async (r) => {
    await findHost(win).register({ ...tool, annotations: { readOnlyHint: false }, execute: async () => r });
    const t = win.toolManager.calls.at(-1)[0];
    assert.equal(t.naturalLanguageProperties.annotations.effectHint, "modifies");
    return t.execute({});
  };
  assert.deepEqual(await run({ content: [{ type: "text", text: "ただの文" }] }), { text: "ただの文" });
  assert.deepEqual(await run({ content: [{ type: "text", text: '{"error":"x"}' }], isError: true }), { error: "x" });
});
