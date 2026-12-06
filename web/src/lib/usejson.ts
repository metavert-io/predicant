import { useEffect, useState } from "react";
import { getJson } from "./pickers";

export interface JsonLoad<T> {
  data: T | null;
  error: string | null;
  loading: boolean;
}

/** Load and parse a JSON URL (null: nothing to load); the latest URL wins when it changes. */
export function useJson<T>(url: string | null, parse: (json: unknown) => T): JsonLoad<T> {
  const [state, setState] = useState<JsonLoad<T> & { url: string | null }>({ url: null, data: null, error: null, loading: false });
  useEffect(() => {
    if (!url) {
      setState({ url, data: null, error: null, loading: false });
      return;
    }
    let live = true;
    setState({ url, data: null, error: null, loading: true });
    getJson(url)
      .then((j) => live && setState({ url, data: parse(j), error: null, loading: false }))
      .catch((e) => live && setState({ url, data: null, error: e instanceof Error ? e.message : String(e), loading: false }));
    return () => {
      live = false;
    };
    // `parse` is a stable module function at every call site.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [url]);
  // Until the effect runs for a new URL, report it as loading rather than the old URL's data.
  return state.url === url ? state : { data: null, error: null, loading: !!url };
}
