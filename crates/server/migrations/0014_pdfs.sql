-- 利用者がアップロードした PDF。アップロードした人だけが見られる。sha256 は同じファイルを二重に保存しないため
CREATE TABLE IF NOT EXISTS pdf_docs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id INTEGER NOT NULL,
    title TEXT NOT NULL,
    filename TEXT NOT NULL,
    size INTEGER NOT NULL,
    sha256 TEXT NOT NULL,
    data BLOB NOT NULL,
    created_at INTEGER NOT NULL,
    last_opened_at INTEGER,
    UNIQUE (user_id, sha256)
);
CREATE INDEX IF NOT EXISTS pdf_docs_user ON pdf_docs (user_id, created_at DESC);
