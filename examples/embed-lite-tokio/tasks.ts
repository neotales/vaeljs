import { ctxLabel, defineTask, hasFlag, isEnv } from "vael:tasks";
import { envInfo, installTool } from "vael:tools";
import { schedule } from "vael:cron";
import { openSqlite } from "vael:db";
import { gen, ok } from "vael:results";

interface TaskCtx {
  env: string;
  runId: string;
  flags: Record<string, boolean>;
}

// On `vaeljs-lite-core`, `vael:cron` is not a compiled built-in, so the host
// provides it directly via `HostModule::new("vael:cron")` without an override flag.
const nightly = schedule("nightly-prune", "0 3 * * *");
console.log(`[tasks.ts] registered schedule ${nightly.task} (${nightly.expr})`);

defineTask({
  name: "bootstrap-tools",
  if: (ctx: TaskCtx): boolean => isEnv(ctx, "staging") || isEnv(ctx, "prod"),
  run: async (ctx: TaskCtx) => {
    const info = envInfo();
    const rg = await installTool("ripgrep");
    const sq = await installTool("sqlite3");

    const bundleResult = gen(function* ($) {
      const first = yield* $(ok(`${rg.name}@${rg.version}`));
      const second = yield* $(ok(`${sq.name}@${sq.version}`));
      return ok([first, second]);
    });
    if (!bundleResult.ok) {
      throw bundleResult.error;
    }

    const db = await openSqlite(":memory:");
    await db.execute(
      "CREATE TABLE tool_audit (id INTEGER PRIMARY KEY, run_id TEXT NOT NULL, tool TEXT NOT NULL, version TEXT NOT NULL)",
    );
    await db.execute(
      "INSERT INTO tool_audit (run_id, tool, version) VALUES (?, ?, ?)",
      [ctx.runId, rg.name, rg.version],
    );
    await db.execute(
      "INSERT INTO tool_audit (run_id, tool, version) VALUES (?, ?, ?)",
      [ctx.runId, sq.name, sq.version],
    );

    const rows = await db.query(
      "SELECT tool, version FROM tool_audit WHERE run_id = ? ORDER BY id ASC",
      [ctx.runId],
    );
    await db.close();

    console.log(
      `[bootstrap-tools] ${ctxLabel(ctx)} on ${info.os}/${info.arch}: persisted ${rows.length} tools`,
    );

    return {
      label: ctxLabel(ctx),
      platform: `${info.os}/${info.arch}`,
      rowCount: rows.length,
      tools: bundleResult.value,
      dbTools: rows.map((row) => `${String(row.tool)}@${String(row.version)}`),
    };
  },
});

defineTask({
  name: "prod-only-rotate-keys",
  if: (ctx: TaskCtx): boolean => isEnv(ctx, "prod"),
  run: async (_ctx: TaskCtx) => {
    throw new Error("prod-only-rotate-keys must not run outside prod");
  },
});

defineTask({
  name: "refresh-audit-cache",
  if: (ctx: TaskCtx): boolean => !hasFlag(ctx, "cacheWarm"),
  force: (ctx: TaskCtx): boolean => hasFlag(ctx, "forceAudit"),
  run: async (ctx: TaskCtx) => {
    const cacheTool = await installTool("cache-sync");
    const job = schedule("refresh-audit-cache", "0 */6 * * *");

    const db = await openSqlite(":memory:");
    await db.execute(
      "CREATE TABLE audit_snapshots (id INTEGER PRIMARY KEY, run_id TEXT NOT NULL, tool TEXT NOT NULL)",
    );
    await db.execute(
      "INSERT INTO audit_snapshots (run_id, tool) VALUES (?, ?)",
      [ctx.runId, cacheTool.name],
    );
    const rows = await db.query("SELECT COUNT(*) AS total FROM audit_snapshots");
    await db.close();

    console.log(
      `[refresh-audit-cache] forced=${String(hasFlag(ctx, "forceAudit"))} scheduled=${job.expr}`,
    );

    return {
      forced: true,
      scheduledExpr: job.expr,
      snapshotCount: rows[0]?.total ?? 0,
    };
  },
});
