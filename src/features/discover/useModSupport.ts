import { useEffect, useState } from "react";
import { normalizeError } from "../../lib/errors";
import { command } from "../../lib/launcher";
import { mergeSupportRows } from "./modSupport";
import type { ModSupportPage, ModSupportRow, ResourceSource } from "./types";

interface SupportState {
  rows: ModSupportRow[];
  loading: boolean;
  loadingMore: boolean;
  error: string;
  moreError: string;
  hasMore: boolean;
  limited: boolean;
  retry: () => void;
  loadMore: () => void;
}

const idle: SupportState = {
  rows: [], loading: false, loadingMore: false, error: "", moreError: "",
  hasMore: false, limited: false, retry: () => {}, loadMore: () => {},
};

export function useModSupport(source: ResourceSource, projectId?: string): SupportState {
  const [result, setResult] = useState<{ source: ResourceSource; projectId: string; state: SupportState }>();

  useEffect(() => {
    if (!projectId) {
      setResult(undefined);
      return;
    }

    const project = { source, projectId };
    let active = true;
    let nextOffset: number | null = null;
    let state: SupportState = {
      ...idle,
      retry: () => { if (state.error) void load(0); },
      loadMore: () => { if (nextOffset !== null) void load(nextOffset); },
    };

    function update(patch: Partial<SupportState>) {
      // Claim the request immediately, before React can render a disabled button.
      state = { ...state, ...patch };
      setResult({ ...project, state });
    }

    async function load(offset: number) {
      if (!active || state.loading || state.loadingMore) return;
      const more = offset > 0;
      update({ loading: !more, loadingMore: more, error: "", moreError: "" });
      try {
        const page = await command<ModSupportPage>("get_mod_support", { ...project, offset });
        if (!active) return;
        const rows = mergeSupportRows([...state.rows, ...page.versions]);
        // An empty page can still advance past files filtered by the source.
        const next = page.nextOffset;
        const stalled = next !== null && (!Number.isSafeInteger(next) || next <= offset);
        nextOffset = stalled ? null : next;
        update({
          rows, loading: false, loadingMore: false, hasMore: nextOffset !== null,
          limited: state.limited || page.limited || stalled,
        });
      } catch (cause) {
        if (!active) return;
        const code = normalizeError(cause).code;
        update({ loading: false, loadingMore: false, error: more ? "" : code, moreError: more ? code : "" });
      }
    }

    // StrictMode can dispose the first effect before its request is sent.
    queueMicrotask(() => { void load(0); });
    return () => { active = false; };
  }, [source, projectId]);

  if (!projectId) return idle;
  if (result?.source !== source || result.projectId !== projectId) return { ...idle, loading: true };
  return result.state;
}
