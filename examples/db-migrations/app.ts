import { type Database, openSqlite } from "vael:db";
import { up } from "vael:db/migrate";
import { mkdirSync } from "vael:fs";
import { dirname, join } from "vael:path";
import { argv } from "node:process";
import { fileURLToPath } from "node:url";

export interface TaskRow {
  id: number;
  title: string;
  priority: number;
  done: number;
}

export interface TasksDb {
  tasks: TaskRow;
}

export interface WorkflowResult {
  appliedVersions: number[];
  openTitles: string[];
  remainingCount: number;
}

export const HERE = dirname(fileURLToPath(import.meta.url));
export const MIGRATIONS_DIR = join(HERE, "migrations");

export async function runTasksWorkflow(
  db: Database<TasksDb>,
  migrationsDir: string = MIGRATIONS_DIR,
): Promise<WorkflowResult> {
  const applyRes = await up(db, migrationsDir, {
    module: "tasks",
    managedObjects: ["tasks"],
  });

  const inserted = await db
    .insertInto("tasks")
    .values([
      { title: "Review migration plan", priority: 2 },
      { title: "Ship release notes", priority: 5 },
      { title: "Archive old logs", priority: 1 },
    ])
    .returning("id", "title")
    .all();

  const openBeforeUpdate = await db
    .from("tasks")
    .select("id", "title", "priority", "done")
    .where("done", 0)
    .orderDesc("priority")
    .all();

  await db.transaction(async (tx) => {
    await tx
      .insertInto("tasks")
      .values({ title: "Committed in tx", priority: 3 })
      .execute();

    try {
      await tx.savepoint("sp_discard", async (sp) => {
        await sp
          .insertInto("tasks")
          .values({ title: "Rolled back by savepoint", priority: 9 })
          .execute();
        throw new Error("abort savepoint");
      });
    } catch {
      // Savepoint rolled back cleanly; outer transaction continues.
    }
  });

  const firstId = inserted[0]?.id;
  if (firstId !== undefined) {
    await db
      .update("tasks")
      .set("done", 1)
      .where("id", firstId)
      .execute();
  }

  await db.deleteFrom("tasks").where("done", 1).execute();

  const countRow = await db.sql<{ total: number }>`
    SELECT COUNT(*) AS total FROM tasks
  `.one();

  return {
    appliedVersions: applyRes.applied.map((m) => m.version),
    openTitles: openBeforeUpdate.map((t) => t.title),
    remainingCount: countRow.total,
  };
}

const isDirectRun = argv.some(
  (arg) =>
    arg === "app.ts" ||
    arg.endsWith("/app.ts") ||
    arg.endsWith("\\app.ts"),
);

if (isDirectRun) {
  const dbPath = join(HERE, "data", "tasks.db");
  mkdirSync(dirname(dbPath), { recursive: true });
  await using db = await openSqlite<TasksDb>(dbPath);
  const summary = await runTasksWorkflow(db, MIGRATIONS_DIR);
  console.log(
    `Applied versions: [${summary.appliedVersions.join(", ")}], ` +
      `top open task: "${summary.openTitles[0]}", ` +
      `remaining tasks: ${summary.remainingCount}`,
  );
}
