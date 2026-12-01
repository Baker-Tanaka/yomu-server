-- 論文ライブラリ: 論文どうしの親子ツリー（利用者ごと。parent_id が NULL ならいちばん上）
CREATE TABLE IF NOT EXISTS library_nodes (
    user_id INTEGER NOT NULL,
    paper_id TEXT NOT NULL,
    parent_id TEXT,
    title TEXT NOT NULL,
    authors TEXT NOT NULL,
    summary TEXT NOT NULL DEFAULT '',
    added_at INTEGER NOT NULL,
    PRIMARY KEY (user_id, paper_id)
);

-- ツリーの論文から自動で探した関連論文（自動サーチ論文）。item は SearchItem、investigation は自動調査の結果の JSON
CREATE TABLE IF NOT EXISTS library_suggestions (
    user_id INTEGER NOT NULL,
    parent_id TEXT NOT NULL,
    paper_id TEXT NOT NULL,
    rank INTEGER NOT NULL,
    item TEXT NOT NULL,
    query TEXT NOT NULL,
    investigation TEXT,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (user_id, parent_id, paper_id)
);

-- 自動調査の結果のキャッシュ（全員で共有。キーはモデル・論文・概要・テーマのハッシュ）
CREATE TABLE IF NOT EXISTS paper_investigations (
    key TEXT PRIMARY KEY,
    result TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
