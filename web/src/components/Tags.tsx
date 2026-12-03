/** Market tags: small chips that filter the market list, and the chips input on the create form. */
import { X } from "@phosphor-icons/react";
import { useId, useRef, useState } from "react";
import { Link } from "react-router";
import { MAX_TAG_LEN, MAX_TAGS, normalizeTag, TAG_ERROR_TEXT } from "../lib/tags";

/** The market list filtered by one tag (a URL query param, so it can be shared). */
export function tagHref(tag: string) {
  return { pathname: "/", search: `?tag=${encodeURIComponent(tag)}` };
}

/** A market's tags as chips; each opens the market list filtered by it. `current` marks the active filter. */
export function TagChips({ tags, current, className = "" }: { tags?: string[]; current?: string | null; className?: string }) {
  if (!tags?.length) return null;
  return (
    <ul className={`flex flex-wrap gap-1.5 ${className}`} aria-label="Tags">
      {tags.map((t) => (
        <li key={t} className="relative z-[1]">
          <Link className="tag" to={tagHref(t)} aria-current={t === current ? "true" : undefined} title={`Markets tagged ${t}`}>
            {t}
          </Link>
        </li>
      ))}
    </ul>
  );
}

/**
 * Up to three tags as chips. Letters are lowercased as you type; Enter,
 * comma, space or Tab adds the tag, Backspace on an empty field removes the
 * last one. Checked with the program's own rules (lib/tags.ts).
 */
export function TagInput({ value, onChange, disabled }: { value: string[]; onChange: (tags: string[]) => void; disabled?: boolean }) {
  const id = useId();
  const [text, setText] = useState("");
  const [error, setError] = useState<string | null>(null);
  const input = useRef<HTMLInputElement>(null);
  const full = value.length >= MAX_TAGS;

  /** Add every tag in `raw` (split on spaces and commas); keep what didn't fit or failed in the field. */
  function commit(raw: string): boolean {
    const parts = raw.split(/[\s,]+/).filter(Boolean);
    if (!parts.length) return true;
    const next = [...value];
    for (let i = 0; i < parts.length; i++) {
      if (next.length >= MAX_TAGS) {
        setError(TAG_ERROR_TEXT.count);
        setText(parts.slice(i).join(" "));
        onChange(next);
        return false;
      }
      const n = normalizeTag(parts[i]);
      const problem = "error" in n ? TAG_ERROR_TEXT[n.error] : next.includes(n.tag) ? TAG_ERROR_TEXT.duplicate : null;
      if (problem || "error" in n) {
        setError(problem);
        setText(parts.slice(i).join(" "));
        onChange(next);
        return false;
      }
      next.push(n.tag);
    }
    setError(null);
    setText("");
    onChange(next);
    return true;
  }

  function onType(v: string) {
    // Lowercase as you type, the way the program will store it.
    const lower = v.replace(/[A-Z]/g, (c) => c.toLowerCase());
    if (/[\s,]/.test(lower)) {
      commit(lower);
      return;
    }
    setText(lower);
    const n = lower ? normalizeTag(lower) : null;
    // While typing, a trailing hyphen is fine: the next letter may follow it.
    setError(n && "error" in n && !(n.error === "hyphen" && /^[a-z0-9]+(-[a-z0-9]+)*-$/.test(lower)) ? TAG_ERROR_TEXT[n.error] : null);
  }

  function remove(t: string) {
    onChange(value.filter((x) => x !== t));
    setError(null);
    input.current?.focus();
  }

  return (
    <div className="field">
      {full ? <span className="field__label">Tags (optional)</span> : <label htmlFor={id}>Tags (optional)</label>}
      <div className="taginput" aria-invalid={!!error} onClick={() => input.current?.focus()}>
        {value.map((t) => (
          <span key={t} className="tag">
            {t}
            <button type="button" className="tag__x" aria-label={`Remove tag ${t}`} onClick={() => remove(t)} disabled={disabled}>
              <X size={12} weight="bold" aria-hidden />
            </button>
          </span>
        ))}
        {!full && (
          <input
            ref={input}
            id={id}
            value={text}
            disabled={disabled}
            maxLength={MAX_TAG_LEN + 8}
            autoCapitalize="none"
            autoCorrect="off"
            spellCheck={false}
            placeholder={value.length ? "Add another" : "nba, playoffs"}
            aria-describedby={`${id}-hint`}
            onChange={(e) => onType(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" || (e.key === "Tab" && text)) {
                if (!commit(text) || e.key === "Enter") e.preventDefault();
              } else if (e.key === "Backspace" && !text && value.length) {
                e.preventDefault();
                onChange(value.slice(0, -1));
              }
            }}
            onBlur={() => text && commit(text)}
          />
        )}
      </div>
      <span id={`${id}-hint`} className={error ? "field__error" : "field__hint"} aria-live="polite">
        {error ??
          (full
            ? "Three tags, the most a market takes. Tags are set once, with the market, and can't change."
            : `Up to ${MAX_TAGS} words people can find the market by: letters, digits and hyphens, ${MAX_TAG_LEN} characters at most. Set once, with the market.`)}
      </span>
    </div>
  );
}
