-- 0002_messages.up.sql
-- Durable chat message history for Angry-agent threads

CREATE TABLE IF NOT EXISTS messages (
    id UUID PRIMARY KEY,
    thread_id TEXT NOT NULL REFERENCES threads(thread_id) ON DELETE CASCADE,
    role TEXT NOT NULL,
    content TEXT NOT NULL,
    created_at BIGINT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_messages_thread_id_created_at
    ON messages(thread_id, created_at ASC);
