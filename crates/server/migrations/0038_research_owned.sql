-- 調査の記録: 「持っている」を見送りと分け、利用者が外した論文に AI の挙げた理由も残す。
-- CHECK は書き換えられないので、表を作り直して移す
CREATE TABLE research_items_new (
    research_id INTEGER NOT NULL,
    user_id INTEGER NOT NULL,
    seq INTEGER NOT NULL,
    item_key TEXT NOT NULL,
    title TEXT NOT NULL,
    decision TEXT NOT NULL CHECK (decision IN ('adopted', 'skipped_by_ai', 'skipped_by_user', 'owned')),
    -- 決めた理由（採用と AI の見送りは AI、利用者の見送りは利用者が書いたもの）
    reason TEXT NOT NULL DEFAULT '',
    -- 利用者が外した論文を、AI が勧めた理由
    ai_reason TEXT NOT NULL DEFAULT '',
    added_library INTEGER NOT NULL DEFAULT 0,
    added_origin INTEGER NOT NULL DEFAULT 0,
    added_tags TEXT NOT NULL DEFAULT '[]',
    added_note TEXT NOT NULL DEFAULT '',
    PRIMARY KEY (research_id, seq)
);
-- 調査の前から持っていた論文は、見送りではなく「持っている」に直す
INSERT INTO research_items_new
    (research_id, user_id, seq, item_key, title, decision, reason, added_library, added_origin, added_tags, added_note)
SELECT i.research_id, i.user_id, i.seq, i.item_key, i.title,
    CASE WHEN i.decision = 'skipped_by_user' AND EXISTS (
        SELECT 1 FROM my_library m JOIN researches r ON r.id = i.research_id
        WHERE m.user_id = i.user_id AND m.paper_id = i.item_key AND m.added_at < r.created_at
    ) THEN 'owned' ELSE i.decision END,
    i.reason, i.added_library, i.added_origin, i.added_tags, i.added_note
FROM research_items i;
DROP TABLE research_items;
ALTER TABLE research_items_new RENAME TO research_items;
