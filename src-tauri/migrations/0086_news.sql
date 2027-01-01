CREATE TABLE news_stories (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    saved INTEGER NOT NULL DEFAULT 0,
    summary TEXT,
    summary_key TEXT,
    created_at TEXT NOT NULL
);

CREATE TABLE news_articles (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    story_id INTEGER NOT NULL REFERENCES news_stories(id) ON DELETE CASCADE,
    outlet TEXT NOT NULL,
    topic TEXT NOT NULL,
    title TEXT NOT NULL,
    summary TEXT NOT NULL DEFAULT '',
    url TEXT NOT NULL UNIQUE,
    image_url TEXT,
    published_ms INTEGER NOT NULL,
    embedding BLOB,
    embedding_model TEXT
);

CREATE INDEX idx_news_articles_story_id ON news_articles(story_id);
CREATE INDEX idx_news_articles_published_ms ON news_articles(published_ms);
