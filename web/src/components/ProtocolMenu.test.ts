// @vitest-environment happy-dom
import { act, createElement } from "react";
import { createRoot, Root } from "react-dom/client";
import { createMemoryRouter, RouterProvider } from "react-router";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { ProtocolMenu } from "./ProtocolMenu";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;
let router: ReturnType<typeof createMemoryRouter>;

async function mount(at = "/") {
  const page = createElement("div", null, createElement(ProtocolMenu), createElement("button", { id: "outside" }, "Elsewhere"));
  router = createMemoryRouter(["/", "/whitepaper", "/get-involved", "/agents", "/build", "/sources", "/witnesses", "/health"].map((path) => ({ path, element: page })), { initialEntries: [at] });
  await act(async () => root.render(createElement(RouterProvider, { router })));
}

const button = () => host.querySelector<HTMLButtonElement>("button.navlink")!;
const items = () => [...host.querySelectorAll<HTMLAnchorElement>("[data-menu-item]")];
const key = (el: Element, k: string) => act(async () => void el.dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true })));

beforeEach(() => {
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
});

describe("the header's Protocol menu", () => {
  it("opens on click with the seven links and closes on a second click", async () => {
    await mount();
    expect(button().getAttribute("aria-expanded")).toBe("false");
    expect(items()).toHaveLength(0);
    await act(async () => button().click());
    expect(button().getAttribute("aria-expanded")).toBe("true");
    expect(items().map((a) => a.textContent)).toEqual([
      expect.stringContaining("White paper"),
      expect.stringContaining("Get involved"),
      expect.stringContaining("API"),
      expect.stringContaining("Build on Predicant"),
      expect.stringContaining("Sources"),
      expect.stringContaining("Witnesses"),
      expect.stringContaining("Health"),
    ]);
    expect(button().getAttribute("aria-controls")).toBe(host.querySelector("[data-menu-item]")!.closest("[id]")!.id);
    await act(async () => button().click());
    expect(items()).toHaveLength(0);
  });

  it("moves through the links with the arrow keys and closes on Escape", async () => {
    await mount();
    button().focus();
    await key(button(), "ArrowDown");
    expect(document.activeElement).toBe(items()[0]);
    await key(items()[0], "ArrowDown");
    expect(document.activeElement).toBe(items()[1]);
    await key(items()[1], "End");
    expect(document.activeElement).toBe(items()[6]);
    await key(items()[6], "ArrowDown");
    expect(document.activeElement).toBe(items()[0]);
    await key(items()[0], "ArrowUp");
    expect(document.activeElement).toBe(items()[6]);
    await key(document.activeElement!, "Escape");
    expect(items()).toHaveLength(0);
    expect(document.activeElement).toBe(button());
  });

  it("Arrow up on the closed button opens it at the last link", async () => {
    await mount();
    button().focus();
    await key(button(), "ArrowUp");
    expect(document.activeElement).toBe(items()[6]);
  });

  it("closes on a tap outside and on a page change", async () => {
    await mount();
    await act(async () => button().click());
    await act(async () => void document.getElementById("outside")!.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true })));
    expect(items()).toHaveLength(0);
    await act(async () => button().click());
    expect(items()).toHaveLength(7);
    await act(async () => void router.navigate("/sources"));
    expect(items()).toHaveLength(0);
  });

  it("marks the page you're on", async () => {
    await mount("/witnesses");
    expect(button().getAttribute("aria-current")).toBe("true");
    await act(async () => button().click());
    expect(items().map((a) => a.getAttribute("aria-current"))).toEqual([null, null, null, null, null, "page", null]);
  });

  it("is not marked on other pages", async () => {
    await mount("/");
    expect(button().getAttribute("aria-current")).toBeNull();
  });
});
