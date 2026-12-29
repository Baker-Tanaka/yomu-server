-- Sheaf ごとの質問の会話（#126）。聞いた本人だけのもの
CREATE TABLE sheaf_chats (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id INTEGER NOT NULL,
    sheaf_id INTEGER NOT NULL,
    question TEXT NOT NULL,
    answer TEXT NOT NULL,
    -- 根拠（JSON の配列）
    sources TEXT NOT NULL DEFAULT '[]',
    created_at INTEGER NOT NULL
);
CREATE INDEX idx_sheaf_chats ON sheaf_chats (user_id, sheaf_id, id);
