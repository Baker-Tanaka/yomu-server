-- サーバー全体の設定（キーと JSON）。バックアップの設定（#103）など、管理者が画面で決めるもの
CREATE TABLE IF NOT EXISTS app_settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);

-- グループ（#101）: 共有の範囲。作るのと消すのは Web アプリのアドミン。メンバーの管理はグループの管理者もできる
CREATE TABLE IF NOT EXISTS groups (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL UNIQUE COLLATE NOCASE,
    created_by INTEGER NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS group_members (
    group_id INTEGER NOT NULL,
    user_id INTEGER NOT NULL,
    -- 'admin'（グループの管理者）か 'member'
    role TEXT NOT NULL CHECK (role IN ('admin', 'member')),
    added_at INTEGER NOT NULL,
    PRIMARY KEY (group_id, user_id)
);
CREATE INDEX IF NOT EXISTS group_members_user ON group_members (user_id);

-- 共有公開の範囲（#101）: 行があればそのグループのメンバーだけに見せる。無ければ全員（今までどおり）
CREATE TABLE IF NOT EXISTS share_groups (
    share_id INTEGER NOT NULL,
    group_id INTEGER NOT NULL,
    PRIMARY KEY (share_id, group_id)
);

-- 論文グラフのツリー（#100）: プロジェクトのように名前を付けて分けて整理する。tree_id = 0 は利用者ごとの「マイツリー」（今までの論文）
CREATE TABLE IF NOT EXISTS library_trees (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    owner_id INTEGER NOT NULL,
    name TEXT NOT NULL,
    -- 0 は自分だけ。1 はメンバーに共有（library_tree_groups に行があればそのグループだけ、無ければ全員）
    shared INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS library_trees_owner ON library_trees (owner_id);
CREATE TABLE IF NOT EXISTS library_tree_groups (
    tree_id INTEGER NOT NULL,
    group_id INTEGER NOT NULL,
    PRIMARY KEY (tree_id, group_id)
);
ALTER TABLE library_nodes ADD COLUMN tree_id INTEGER NOT NULL DEFAULT 0;
CREATE INDEX IF NOT EXISTS library_nodes_tree ON library_nodes (user_id, tree_id);
