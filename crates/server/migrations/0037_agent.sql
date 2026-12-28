-- ブラウザーの AI エージェント（WebMCP）に渡す範囲と一時停止（利用者ごと。JSON）
CREATE TABLE IF NOT EXISTS agent_prefs (
    user_id INTEGER PRIMARY KEY,
    json TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);

-- 調査の記録: エージェントへの 1 回の依頼で、何を候補にし、何を採り、何を見送ったか
CREATE TABLE IF NOT EXISTS researches (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id INTEGER NOT NULL,
    ai TEXT NOT NULL,
    purpose TEXT NOT NULL,
    summary TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL,
    -- 取り込みを元に戻した時刻（0 なら戻していない）
    undone_at INTEGER NOT NULL DEFAULT 0,
    -- 作った系統図（無ければ 0）
    lineage_id INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS researches_user ON researches (user_id);

CREATE TABLE IF NOT EXISTS research_items (
    research_id INTEGER NOT NULL,
    user_id INTEGER NOT NULL,
    seq INTEGER NOT NULL,
    item_key TEXT NOT NULL,
    title TEXT NOT NULL,
    decision TEXT NOT NULL CHECK (decision IN ('adopted', 'skipped_by_ai', 'skipped_by_user')),
    reason TEXT NOT NULL DEFAULT '',
    -- この取り込みで新しく増えたもの（元に戻すときは、これだけを消す）
    added_library INTEGER NOT NULL DEFAULT 0,
    added_origin INTEGER NOT NULL DEFAULT 0,
    added_tags TEXT NOT NULL DEFAULT '[]',
    added_note TEXT NOT NULL DEFAULT '',
    PRIMARY KEY (research_id, seq)
);
