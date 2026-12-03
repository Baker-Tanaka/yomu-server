-- PDF の中身は全員で 1 つにまとめる（同じファイルを何人が持っていても 1 回だけ保存する）。
-- pdf_docs は利用者ごとの題名・開いた時刻などだけを持ち、中身は sha256 で pdf_blobs を指す
CREATE TABLE IF NOT EXISTS pdf_blobs (
    sha256 TEXT PRIMARY KEY,
    size INTEGER NOT NULL,
    data BLOB NOT NULL,
    created_at INTEGER NOT NULL
);
INSERT OR IGNORE INTO pdf_blobs (sha256, size, data, created_at)
    SELECT sha256, size, data, created_at FROM pdf_docs ORDER BY id;
ALTER TABLE pdf_docs DROP COLUMN data;

-- サーバーが論文のサイトから取ってきた PDF（1）。ほかの利用者が同じ論文を開いたときに、サイトに取りに行かずに使う。
-- アップロードした PDF（0）は、ファイル名が同じでもほかの利用者には使わない
ALTER TABLE pdf_docs ADD COLUMN fetched INTEGER NOT NULL DEFAULT 0;
CREATE INDEX IF NOT EXISTS pdf_docs_fetched ON pdf_docs (filename) WHERE fetched = 1;

-- 誰も持たなくなった中身を消す（PDF の削除・利用者の削除のどちらでも）
CREATE TRIGGER IF NOT EXISTS pdf_docs_release_blob AFTER DELETE ON pdf_docs
BEGIN
    DELETE FROM pdf_blobs
    WHERE sha256 = OLD.sha256
      AND NOT EXISTS (SELECT 1 FROM pdf_docs WHERE sha256 = OLD.sha256);
END;
