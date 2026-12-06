// @vitest-environment happy-dom
import { act, createElement, Fragment } from "react";
import { createRoot, Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { TimeZoneProvider, useTimeZone, When } from "./timezone";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const TS = Date.parse("2026-12-05T21:00:00Z") / 1000;
let host: HTMLDivElement;
let root: Root;
let setZone: (z: string) => void = () => undefined;

function Probe() {
  const tz = useTimeZone();
  setZone = tz.setZone;
  return createElement(Fragment, null, createElement(When, { ts: TS, now: TS }), createElement(When, { ts: TS + 3600, kind: "time" }));
}

async function render() {
  await act(async () => root.render(createElement(TimeZoneProvider, null, createElement(Probe))));
}
const times = () => [...host.querySelectorAll("time")];
const clearCookie = () => (document.cookie = "predicant_tz=; path=/; max-age=0");

beforeEach(() => {
  clearCookie();
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
  clearCookie();
});

describe("the time-zone setting", () => {
  it("shows UTC by default, with no hover title", async () => {
    await render();
    expect(times().map((t) => t.textContent)).toEqual(["21:00 UTC, 5 Dec", "22:00 UTC"]);
    expect(times()[0].getAttribute("title")).toBeNull();
    expect(times()[0].getAttribute("datetime")).toBe("2026-12-05T21:00:00.000Z");
  });

  it("redraws every time at once when the zone changes, and saves it", async () => {
    await render();
    await act(async () => setZone("America/New_York"));
    expect(times().map((t) => t.textContent)).toEqual(["4:00 PM EST, 5 Dec", "5:00 PM EST"]);
    expect(times()[0].getAttribute("title")).toBe("21:00 UTC, Sat 5 Dec 2026");
    expect(document.cookie).toContain("predicant_tz=America%2FNew_York");
  });

  it("starts from the saved zone, and from UTC when the cookie isn't a zone", async () => {
    document.cookie = "predicant_tz=Asia%2FKolkata; path=/";
    await render();
    expect(times()[1].textContent).toBe("3:30 AM GMT+5:30");
    act(() => root.unmount());
    root = createRoot(host);
    document.cookie = "predicant_tz=Nowhere%2FAtAll; path=/";
    await render();
    expect(times()[1].textContent).toBe("22:00 UTC");
  });
});
