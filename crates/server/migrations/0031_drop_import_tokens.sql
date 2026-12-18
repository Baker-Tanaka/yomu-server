-- Claude Code の連携トークン（#97）は、ブラウザーの AI エージェント向けの WebMCP（#111。このタブのログインで動く）に置き換えた。
-- 残っていたトークンでも取り込めないよう、表ごと消す（中身はハッシュだけ）
DROP INDEX IF EXISTS import_tokens_user;
DROP TABLE IF EXISTS import_tokens;
