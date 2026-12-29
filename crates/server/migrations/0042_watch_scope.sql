-- 新着のお知らせの届け先（#128）: 自分だけ・選んだグループ・全体
ALTER TABLE watches ADD COLUMN shared INTEGER NOT NULL DEFAULT 0;

-- 届けるグループ（shared = 1 で 1 件も無ければ全体）
CREATE TABLE watch_groups (
    watch_id INTEGER NOT NULL,
    group_id INTEGER NOT NULL,
    PRIMARY KEY (watch_id, group_id)
);

-- 届いた人ごとの、どこまで見たか・止めているか（作った人の未読は watch_items.seen）
CREATE TABLE watch_reads (
    watch_id INTEGER NOT NULL,
    user_id INTEGER NOT NULL,
    seen_at INTEGER NOT NULL DEFAULT 0,
    muted INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (watch_id, user_id)
);
