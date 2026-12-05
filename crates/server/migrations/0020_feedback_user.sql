-- フィードバック（不具合・要望）はサーバーの DB に保存するだけにする（GitHub には送らない）。
-- 書いた利用者を残す。以前の行（status が 'created' / 'pending'）は書いた人が分からないので NULL のまま残し、管理者の一覧に出す。
-- 新しい行の status は 'saved'。issue_number・issue_url・error の列は以前の行のために残す（もう書かない）
ALTER TABLE feedback ADD COLUMN user_id INTEGER;
CREATE INDEX IF NOT EXISTS feedback_user ON feedback (user_id, id);
