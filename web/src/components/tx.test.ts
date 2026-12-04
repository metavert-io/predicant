// @vitest-environment happy-dom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it } from "vitest";
import { friendlyError } from "../lib/send";
import { FinalityTimer } from "./tx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

describe("a send that stops before anything is sent", () => {
  it("shows why, instead of a step spinning forever", async () => {
    const el = document.createElement("div");
    const root = createRoot(el);
    await act(async () => {
      root.render(createElement(FinalityTimer, { progress: { phase: "error", index: 0, total: 1, timings: [], error: "Your wallet didn't let this site sign." } }));
    });
    expect(el.textContent).toContain("Your wallet didn't let this site sign.");
    expect(el.textContent).toContain("Nothing was sent");
    expect(el.textContent).not.toContain("Processed");
    expect(el.querySelector(".animate-spin")).toBeNull();
    root.unmount();
  });

  it("explains Phantom's 'not authorized' refusal", async () => {
    const msg = await friendlyError(new Error("The requested method and/or account has not been authorized by the user."));
    expect(msg).toMatch(/locked, or set to a different account/);
  });
});
