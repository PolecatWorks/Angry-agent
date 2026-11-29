# Spec 04: Durable Messages Persistence & FE↔BE Contract Alignment

- **Status**: `complete`
- **Derived From**: [bidirectional-shared-canvas-mfe-prd.md](../prds/bidirectional-shared-canvas-mfe-prd.md)
- **Dependencies**: [01-fe-shared-canvas-integration-spec.md](./01-fe-shared-canvas-integration-spec.md), [02-be-shared-canvas-tools-and-endpoints-spec.md](./02-be-shared-canvas-tools-and-endpoints-spec.md)

---

## 1. Objective

Repair the critical FE↔BE contract mismatches and ephemeral message loss in `Angry-agent`:
1. **Durable Message Persistence**: Add reversible PostgreSQL migration `0002_messages.{up,down}.sql` so user and assistant turns survive pod restarts and multi-replica deployments.
2. **Eliminate Dropped Assistant Replies & Duplicate User Messages**: Accumulate assistant text deltas inside `AgentEngine::execute_turn`, record exactly one user turn + one assistant turn in `AgentSession.messages`, and persist both to PostgreSQL in `chat_handler` and `agent_run_handler`.
3. **Align Visualization & Message Schemas**:
   - Return both `"mfe"` and `"provider"` on visualization payloads and resolve `viz.mfe ?? viz.provider` in `agent-ui-container`.
   - Accept both `'human' | 'user'` and `'ai' | 'assistant'` message roles in `ChatWindow.processMessages`.
4. **Fix Partial Thread Updates, Empty Patch Sync & `canvas_context`**:
   - Treat empty `patches: []` in `PATCH /threads/{id}/visualizations/{viz_id}` as a fallthrough to `payload.content`.
   - Make `UpdateThreadRequest` fields (`color`, `title`, `learning_mode_enabled`) optional with `COALESCE` SQL updates.
   - Accept optional `canvas_context` on `ChatRequest`.
5. **Security & Repo Hygiene**:
   - Replace `innerHTML` interpolation in `MfeRenderer` with DOM `textContent`.
   - Scope `devAuthInterceptor` Bearer header attachment to API URLs only.
   - Remove prohibited `docker-compose/postgres.yaml`, stale Python config from `charts/agent-be/configs/config.yaml`, fix HaMS Prometheus scrape port (`8079`), and fix `test_be.robot` thread route.

---

## 2. Schema (`0002_messages.up.sql`)

```sql
CREATE TABLE IF NOT EXISTS messages (
    id UUID PRIMARY KEY,
    thread_id TEXT NOT NULL REFERENCES threads(thread_id) ON DELETE CASCADE,
    role TEXT NOT NULL,
    content TEXT NOT NULL,
    created_at BIGINT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_messages_thread_id_created_at ON messages(thread_id, created_at ASC);
```

---

## 3. Test Strategy
- **Backend (`make agent-be-test`)**:
  - Verify `AgentEngine::execute_turn` records 1 user + 1 assistant message with non-empty assistant content.
  - Verify `POST /chat` followed by `GET /threads/{id}/history` returns both user and assistant messages without duplicating the user turn.
  - Verify `PATCH /threads/{id}/visualizations/{viz_id}` with `patches: []` applies `content`.
  - Verify `PUT /threads/{id}` succeeds with partial `{ title }` or `{ color }` payloads.
- **Frontend (`make agent-ui-test`)**:
  - Verify `ChatWindow.processMessages` renders both `human`/`user` and `ai`/`assistant` roles.
  - Verify `MfeRenderer` renders load failures safely via `textContent` without raw `innerHTML` injection.
