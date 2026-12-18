-- 共有グループのリンク集（#107）: Teams・共有フォルダなどのリンク。グループのメンバーが見て、登録する
CREATE TABLE IF NOT EXISTS group_links (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    group_id INTEGER NOT NULL,
    title TEXT NOT NULL,
    url TEXT NOT NULL,
    note TEXT NOT NULL DEFAULT '',
    created_by INTEGER NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS group_links_group ON group_links (group_id);

-- 系統図（論文グラフの「🌳 系統図」）: XML で書いた系譜。持ち主のもので、メンバーに共有できる（読むだけ。範囲はグループ）
CREATE TABLE IF NOT EXISTS lineage_charts (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    owner_id INTEGER NOT NULL,
    title TEXT NOT NULL,
    xml TEXT NOT NULL,
    papers INTEGER NOT NULL DEFAULT 0,
    -- 0 は自分だけ。1 はメンバーに共有（lineage_chart_groups に行があればそのグループだけ、無ければ全員）
    shared INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS lineage_charts_owner ON lineage_charts (owner_id);
CREATE TABLE IF NOT EXISTS lineage_chart_groups (
    chart_id INTEGER NOT NULL,
    group_id INTEGER NOT NULL,
    PRIMARY KEY (chart_id, group_id)
);
