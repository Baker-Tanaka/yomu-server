-- AI の下書きから作った論文グラフのツリー。戻すときに、手が入っていないかを確かめるため、作ったときの形も残す
ALTER TABLE researches ADD COLUMN tree_id INTEGER NOT NULL DEFAULT 0;
ALTER TABLE researches ADD COLUMN tree_json TEXT NOT NULL DEFAULT '';
