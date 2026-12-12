-- フィードバックはサーバーに保存せず、送信した利用者のアカウントで直接 Issue にするようにした。
-- 保存していた報告（スクリーンショットを含む）とテーブルを消す（元に戻せない）。
DROP INDEX IF EXISTS feedback_issue;
DROP TABLE IF EXISTS feedback;
