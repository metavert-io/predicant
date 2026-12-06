/**
 * A card that opens its market on a plain click anywhere on it, while its text
 * stays selectable and copyable. The title keeps a real link (keyboard, screen
 * readers, open in a new tab); a plain click on it or anywhere else on the card
 * opens the same page after a moment (CLICK_WAIT_MS), unless the click turns out
 * to be part of selecting text: a drag, a double or triple click (selecting a
 * word or a line), or a click that only clears a selection already inside the
 * card. Other links and buttons inside the card (tag chips) handle their own
 * clicks; a modified click (new tab) and the keyboard's Enter on the title act at once.
 */
import { useEffect, useRef, type MouseEvent } from "react";
import { useNavigate } from "react-router";

/** How far the pointer may move between press and release and still count as a click (CSS px). */
export const DRAG_SLOP_PX = 4;
/** How long a click waits for a second one (a double click selects a word instead of opening the market). */
export const CLICK_WAIT_MS = 250;
/** Marks the card's own title link. */
export const CARD_TITLE = "card__title";

const INTERACTIVE = "a, button, input, select, textarea, label, summary, [role='button'], [role='link'], [contenteditable='true']";

/** A non-empty text selection that starts or ends inside `root`. */
export function selectionInside(root: Element, sel: Pick<Selection, "isCollapsed" | "anchorNode" | "focusNode" | "toString"> | null): boolean {
  if (!sel || sel.isCollapsed || sel.toString().trim() === "") return false;
  return (!!sel.anchorNode && root.contains(sel.anchorNode)) || (!!sel.focusNode && root.contains(sel.focusNode));
}

export interface Press {
  x: number;
  y: number;
  /** A selection inside the card when the button went down: this click only clears it. */
  hadSelection: boolean;
}

/** Whether a click on the card is part of selecting text rather than a request to open it. */
export function isSelecting(press: Press | null, click: { clientX: number; clientY: number; detail: number }, selectedNow: boolean): boolean {
  if (click.detail > 1) return true;
  if (selectedNow) return true;
  if (!press) return false;
  if (press.hadSelection) return true;
  return Math.abs(click.clientX - press.x) > DRAG_SLOP_PX || Math.abs(click.clientY - press.y) > DRAG_SLOP_PX;
}

/**
 * Browsers don't select a word in a link on a double click (or its line on a
 * triple click): do it for the card's title, so it reads like the card's other text.
 */
function selectInTitle(title: Element, x: number, y: number, clicks: number): boolean {
  const sel = window.getSelection();
  if (!sel) return false;
  if (clicks >= 3) {
    sel.selectAllChildren(title);
    return true;
  }
  const doc = title.ownerDocument as Document & { caretPositionFromPoint?: (x: number, y: number) => { offsetNode: Node; offset: number } | null };
  const at = doc.caretRangeFromPoint?.(x, y) ?? null;
  const pos = at ? { node: at.startContainer, offset: at.startOffset } : (() => {
    const p = doc.caretPositionFromPoint?.(x, y);
    return p ? { node: p.offsetNode, offset: p.offset } : null;
  })();
  if (!pos || !title.contains(pos.node) || typeof sel.modify !== "function") return false;
  sel.collapse(pos.node, pos.offset);
  sel.modify("move", "backward", "word");
  sel.modify("extend", "forward", "word");
  return true;
}

/** Handlers for a card element that opens `to` on a plain click (see the file's comment). */
export function useCardClick(to: string) {
  const navigate = useNavigate();
  const press = useRef<Press | null>(null);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const cancel = () => {
    if (timer.current !== null) clearTimeout(timer.current);
    timer.current = null;
  };
  useEffect(() => cancel, []);
  return {
    onMouseDown(e: MouseEvent<HTMLElement>) {
      if (e.button === 0 && e.detail > 1) {
        const title = (e.target as Element).closest?.(`.${CARD_TITLE}`);
        if (title && e.currentTarget.contains(title) && selectInTitle(title, e.clientX, e.clientY, e.detail)) e.preventDefault();
      }
      press.current = e.button === 0 ? { x: e.clientX, y: e.clientY, hadSelection: selectionInside(e.currentTarget, window.getSelection()) } : null;
    },
    // Capture, so the decision is made before the title link follows itself.
    onClickCapture(e: MouseEvent<HTMLElement>) {
      if (e.button !== 0) return;
      const p = press.current;
      press.current = null;
      const card = e.currentTarget;
      if (isSelecting(p, e, selectionInside(card, window.getSelection()))) {
        e.preventDefault();
        cancel();
        return;
      }
      if (e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
      const hit = (e.target as Element).closest?.(INTERACTIVE);
      if (hit && !hit.classList.contains(CARD_TITLE)) return;
      // Enter on the focused title (a click with no pointer): follow it at once.
      if (e.detail === 0) return;
      e.preventDefault();
      cancel();
      timer.current = setTimeout(() => {
        timer.current = null;
        if (!selectionInside(card, window.getSelection())) navigate(to);
      }, CLICK_WAIT_MS);
    },
  };
}
