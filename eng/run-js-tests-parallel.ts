// Thin CLI entrypoint for the parallel JS test runner.
//
// The reusable helpers and `main()` live in
// `eng/run-js-tests-parallel-lib.ts` (a pure library module with zero
// top-level side effects, imported by the unit tests). This file
// UNCONDITIONALLY runs `main()` — there is deliberately no
// argv[1]/import.meta.url guard here, so no Windows path/URL spelling
// difference can ever silently skip running the tests (a skipped run
// would exit 0 having run nothing).

import process from "node:process";
import { main } from "./run-js-tests-parallel-lib.ts";

try {
  process.exitCode = await main(process.argv.slice(2));
} catch (err) {
  console.error(`ERROR: ${err instanceof Error ? err.message : String(err)}`);
  process.exitCode = 1;
}
