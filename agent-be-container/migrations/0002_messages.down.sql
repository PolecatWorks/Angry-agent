-- 0002_messages.down.sql
DROP INDEX IF EXISTS idx_messages_thread_id_created_at;
DROP TABLE IF EXISTS messages;
