/**
 * The app's copy of the program IDL must be the one `anchor build` produced,
 * or the app encodes accounts and instructions for a different program than
 * the one deployed. After a build: cp target/idl/predicant.json web/src/idl/
 * (and target/types/predicant.ts). Skipped when the program hasn't been built
 * in this checkout, except in CI (PREDICANT_REQUIRE_PROGRAMS=1), where it fails.
 */
import { existsSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";
import appIdl from "../idl/predicant.json";

const built = resolve(__dirname, "../../../target/idl/predicant.json");

describe("program IDL", () => {
  it.skipIf(!existsSync(built) && !process.env.PREDICANT_REQUIRE_PROGRAMS)("the app's copy matches target/idl from anchor build", () => {
    const fresh = JSON.parse(readFileSync(built, "utf8"));
    expect(appIdl).toEqual(fresh);
  });

  it("names the deployed program", () => {
    expect(appIdl.address).toBe("9eStGuv98oXBk3oLQv3SAJ5JacNh5ET5NVLAWtWUBhjy");
  });
});
