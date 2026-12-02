/**
 * After a deploy, a tab still running the old build asks for code files that no
 * longer exist. Reload once to pick up the new build; never loop.
 */
const KEY = "predicant.staleReload";

export function isStaleBuildError(e: unknown): boolean {
  const msg = e instanceof Error ? e.message : String(e ?? "");
  return /dynamically imported module|Importing a module script failed|error loading dynamically imported module|Unable to preload CSS/i.test(msg);
}

/** Reload the page unless this tab already did so in the last minute. Returns whether it reloads. */
export function reloadForNewBuild(): boolean {
  try {
    const last = Number(sessionStorage.getItem(KEY) ?? 0);
    if (Date.now() - last < 60_000) return false;
    sessionStorage.setItem(KEY, String(Date.now()));
  } catch {
    /* storage blocked: reload anyway, once per page load */
  }
  window.location.reload();
  return true;
}
