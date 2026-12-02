/** Scroll to an id on this page without touching the hash route (a bare "#id" link would be read as a route). */
export function scrollToSection(id: string, smooth = true) {
  const el = document.getElementById(id);
  if (!el) return false;
  const reduce = window.matchMedia?.("(prefers-reduced-motion: reduce)").matches;
  el.scrollIntoView({ behavior: smooth && !reduce ? "smooth" : "auto", block: "start" });
  if (el.tagName === "LI") {
    // A reference briefly lights up so the eye finds it.
    el.classList.remove("flash");
    void el.offsetWidth;
    el.classList.add("flash");
  }
  return true;
}
