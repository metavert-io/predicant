/**
 * Page tests: the whole app in demo mode (VITE_MOCK=1, the same fixtures and
 * simulated keeper the demo build shows), mounted in happy-dom at a hash route.
 * Test files using it start with `// @vitest-environment happy-dom`.
 */
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { vi } from "vitest";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | null = null;
let host: HTMLElement | null = null;

/** Mount the app at `hash` (e.g. "/portfolio") and wait until `ready` holds. */
export async function openPage(hash: string, ready: (text: string) => boolean): Promise<HTMLElement> {
  vi.stubEnv("VITE_MOCK", "1");
  window.location.hash = `#${hash}`;
  const { App } = await import("../App");
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  await act(async () => root!.render(createElement(App)));
  await waitFor(() => ready(text()));
  return host;
}

/** Go to another route in the mounted app. */
export async function go(hash: string, ready: (text: string) => boolean): Promise<void> {
  await act(async () => {
    window.location.hash = `#${hash}`;
    window.dispatchEvent(new HashChangeEvent("hashchange"));
  });
  await waitFor(() => ready(text()));
}

export function text(): string {
  return host?.textContent ?? "";
}

export function main(): HTMLElement {
  const m = host?.querySelector("main");
  if (!m) throw new Error("no <main> on the page");
  return m as HTMLElement;
}

/** Poll (letting React and the demo's timers run) until `cond` holds, or fail with what the page showed. */
export async function waitFor(cond: () => boolean, ms = 5000): Promise<void> {
  const until = Date.now() + ms;
  while (!cond()) {
    if (Date.now() > until) throw new Error(`timed out; the page shows: ${text().slice(0, 600)}`);
    await act(async () => {
      await new Promise((r) => setTimeout(r, 25));
    });
  }
}

export async function click(el: Element | null | undefined): Promise<void> {
  if (!el) throw new Error("nothing to click");
  await act(async () => (el as HTMLElement).click());
}

export function button(name: string | RegExp, within: ParentNode = document): HTMLButtonElement | undefined {
  return [...within.querySelectorAll("button")].find((b) => (typeof name === "string" ? b.textContent?.trim() === name : name.test(b.textContent ?? ""))) as HTMLButtonElement | undefined;
}

export async function closePage(): Promise<void> {
  if (root) await act(async () => root!.unmount());
  host?.remove();
  root = null;
  host = null;
  vi.unstubAllEnvs();
}

/** Type into a controlled input or choose in a select, the way React sees a user do it. */
export async function setValue(el: HTMLInputElement | HTMLSelectElement | null | undefined, value: string): Promise<void> {
  if (!el) throw new Error("no field");
  const proto = el instanceof HTMLSelectElement ? HTMLSelectElement.prototype : HTMLInputElement.prototype;
  Object.getOwnPropertyDescriptor(proto, "value")!.set!.call(el, value);
  await act(async () => {
    el.dispatchEvent(new Event(el instanceof HTMLSelectElement ? "change" : "input", { bubbles: true }));
  });
}

/** The text of each of a table's body rows' first cell. */
export function firstCells(table: Element | null | undefined): string[] {
  return [...(table?.querySelectorAll("tbody tr") ?? [])].map((r) => r.querySelector("td")?.textContent?.trim() ?? "");
}
