-- 論文のメモ（#84）: 論文（版なしの ID・pdf:<共有キー>・web:<…>）ごとに 1 人 1 つ。shared なら全員が読める
CREATE TABLE IF NOT EXISTS paper_notes (
    user_id INTEGER NOT NULL,
    item_key TEXT NOT NULL,
    body TEXT NOT NULL,
    shared INTEGER NOT NULL DEFAULT 0,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (user_id, item_key)
);
CREATE INDEX IF NOT EXISTS paper_notes_shared ON paper_notes (item_key, shared, updated_at DESC);

-- 利用者ごと・日ごとのアクセス数（#83。日は日本時間の日番号）。管理者のダッシュボードで使う
CREATE TABLE IF NOT EXISTS user_access (
    user_id INTEGER NOT NULL,
    day INTEGER NOT NULL,
    requests INTEGER NOT NULL DEFAULT 0,
    opens INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (user_id, day)
);
