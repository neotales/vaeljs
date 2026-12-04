# `vael:db` & `vael:db/migrate` Example

Minimal zero-ORM TypeScript example using SQLite migrations (`vael.jsonc` + `vjs db migrate`) and the fluent `vael:db` query builder (`TasksDb`, `insertInto`, `from`, `where`, `orderDesc`, `update`, `deleteFrom`, `db.sql`, and `tx.savepoint`).

## Files

- `vael.jsonc` — non-secret SQLite `"db"` configuration (`./data/tasks.db`, `./migrations`, module `"tasks"`).
- `migrations/0001_create_tasks.up.sql` & `0001_create_tasks.down.sql` — paired SQL migration.
- `app.ts` — typed `interface TasksDb`, `openSqlite<TasksDb>`, `up(...)`, fluent queries, tagged SQL, and savepoint demo.
- `app.test.ts` — self-contained `:memory:` integration test.

## Commands

Run from `examples/db-migrations/` (or pass `--config examples/db-migrations/vael.jsonc` from the repo root):

```bash
# Check migration status (read-only; does not create ./data/tasks.db)
vjs db migrate status

# Create data directory and apply pending migrations
mkdir -p data
vjs db migrate up

# Run the TypeScript application
vjs app.ts

# Run the self-contained :memory: test suite
vjs test app.test.ts
```
