-- Sheaf（#119）: 論文整理のまとまり。論文グラフのツリーと系統図を紐づける（自分だけのもの）
CREATE TABLE IF NOT EXISTS sheaves (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id INTEGER NOT NULL,
    name TEXT NOT NULL,
    note TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS sheaves_user ON sheaves (user_id);
CREATE TABLE IF NOT EXISTS sheaf_items (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    sheaf_id INTEGER NOT NULL,
    user_id INTEGER NOT NULL,
    -- 'tree'（ref_id = 0 はその利用者の「マイツリー」）か 'lineage'
    kind TEXT NOT NULL CHECK (kind IN ('tree', 'lineage')),
    ref_id INTEGER NOT NULL,
    UNIQUE (sheaf_id, kind, ref_id)
);
CREATE INDEX IF NOT EXISTS sheaf_items_ref ON sheaf_items (kind, ref_id);
