-- マイライブラリのネット記事（#79）: paper_id は web:<URL のハッシュ>、url に記事の URL（論文は空）。
-- サーバーは記事を取得しない（画面がブラウザーの枠で開くだけ）ので、本文は保存しない。
ALTER TABLE my_library ADD COLUMN url TEXT NOT NULL DEFAULT '';
