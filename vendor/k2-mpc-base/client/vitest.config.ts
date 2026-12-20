// `npm test`: the unit, convergence and host-contract suites, all in Node (the library has no
// DOM; a host's editor tests run in its own repo).
//
// `test/xver.test.ts` (the cross-version rows: this client against reference hosts built on
// older kits) runs only from `tools/xver/xver.sh node`, which builds those hosts and sets
// `XVER=1`; the plain suite leaves it out. So does `test/stop.test.ts` (tabs through a server's
// abrupt stop: this client and older ones on this tree's kit), run by `tools/xver/xver.sh stop`.
import { configDefaults, defineConfig } from "vitest/config";

export default defineConfig({
  test: {
    exclude: process.env.XVER ? configDefaults.exclude : [...configDefaults.exclude, "test/xver.test.ts", "test/stop.test.ts"],
  },
});
