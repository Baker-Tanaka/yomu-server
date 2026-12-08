-- フィードバックに添えるスクリーンショット（画面が自動で撮る。JPEG / PNG / WebP）。
-- 管理者が GitHub の Issue にしたら、以前の行と同じ issue_number・issue_url の列に番号と URL を入れる
-- （スクリーンショットは Issue に載せず、Issue 自動実装のときにサーバーが Claude Code に手元のファイルで渡す）
ALTER TABLE feedback ADD COLUMN screenshot BLOB;
ALTER TABLE feedback ADD COLUMN screenshot_mime TEXT;
CREATE INDEX IF NOT EXISTS feedback_issue ON feedback (issue_number);
