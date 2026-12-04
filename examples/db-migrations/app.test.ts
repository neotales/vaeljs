import assert from "vael:assert";
import { openSqlite } from "vael:db";
import { down, plan, status, verify } from "vael:db/migrate";
import test from "vael:test";
import {
  MIGRATIONS_DIR,
  runTasksWorkflow,
  type TasksDb,
} from "./app.ts";

test("zero-ORM fluent queries, savepoint rollback, and migrations lifecycle", async () => {
  await using db = await openSqlite<TasksDb>(":memory:");

  const initialStatus = await status(db, MIGRATIONS_DIR, {
    module: "tasks",
    managedObjects: ["tasks"],
  });
  assert.strictEquals(initialStatus.initialized, false);
  assert.strictEquals(initialStatus.pending.length, 1);

  const upPlan = await plan(db, MIGRATIONS_DIR, {
    module: "tasks",
    managedObjects: ["tasks"],
  });
  assert.strictEquals(upPlan.steps.length, 1);
  assert.strictEquals(upPlan.steps[0]?.version, 1);

  const result = await runTasksWorkflow(db, MIGRATIONS_DIR);
  assert.equals(result.appliedVersions, [1]);
  assert.equals(result.openTitles, [
    "Ship release notes",
    "Review migration plan",
    "Archive old logs",
  ]);
  // 3 inserted + 1 committed in tx - 1 marked done & deleted (savepoint row rolled back) = 3
  assert.strictEquals(result.remainingCount, 3);

  const remaining = await db
    .from("tasks")
    .select("title", "priority")
    .orderDesc("priority")
    .all();
  assert.strictEquals(remaining.length, 3);
  assert.strictEquals(remaining[0]?.title, "Ship release notes");

  const verified = await verify(MIGRATIONS_DIR, db, {
    module: "tasks",
    managedObjects: ["tasks"],
  });
  assert.strictEquals(verified.valid, true);
  assert.strictEquals(verified.appliedCount, 1);
  assert.strictEquals(verified.pendingCount, 0);

  const downRes = await down(db, MIGRATIONS_DIR, {
    module: "tasks",
    step: 1,
  });
  assert.strictEquals(downRes.applied.length, 1);
  assert.strictEquals(downRes.appliedCount, 0);
});
