-- AI の作業の記録（#127）。作業台に出し、あとから見直せる。頼んだ本人だけのもの
CREATE TABLE agent_runs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id INTEGER NOT NULL,
    sheaf_id INTEGER NOT NULL,
    ai TEXT NOT NULL,
    -- 時刻はミリ秒
    started_ms INTEGER NOT NULL,
    updated_ms INTEGER NOT NULL,
    ended INTEGER NOT NULL DEFAULT 0,
    -- したことの並び（JSON の配列。shared の RunEntry）
    entries TEXT NOT NULL DEFAULT '[]'
);
CREATE INDEX idx_agent_runs ON agent_runs (user_id, sheaf_id, id);
