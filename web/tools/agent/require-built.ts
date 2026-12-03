/**
 * The LiteSVM suites skip when the programs haven't been built in this checkout,
 * so `npm test` works before `anchor build`. CI sets PREDICANT_REQUIRE_PROGRAMS=1:
 * there a missing build fails the run instead of quietly skipping the suites.
 */
export function requireBuilt(ready: boolean, what: string): boolean {
  if (!ready && process.env.PREDICANT_REQUIRE_PROGRAMS) {
    throw new Error(`${what} is missing: run anchor build (and dump swig.so, see litesvm-harness.ts), or unset PREDICANT_REQUIRE_PROGRAMS`);
  }
  return ready;
}
