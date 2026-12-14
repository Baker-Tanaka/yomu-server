-- Issue をこのサーバーの DB に保存する（#80）。管理者が ⚙ で選んだときだけ使う（既定は保存しない）。
-- 保存した Issue は一覧で見られ、QR コードで別の Yomu サーバーへ運んで GitHub・GitLab に送れる。
CREATE TABLE IF NOT EXISTS issue_store (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    store_db INTEGER NOT NULL DEFAULT 0,
    updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS stored_issues (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id INTEGER NOT NULL,
    title TEXT NOT NULL,
    -- Issue の本文（書いたときの状況を含む Markdown）
    body TEXT NOT NULL,
    -- ラベルの JSON 配列
    labels TEXT NOT NULL DEFAULT '[]',
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS stored_issues_created ON stored_issues (created_at DESC);
