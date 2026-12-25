import { createContext } from "react";
import { navigationRegistry } from "./registry";

export type NavigationPage = ReturnType<typeof navigationRegistry.ids>[number];
export type LayerPage = "downloads" | "accounts";
export type DestinationPage = Exclude<NavigationPage, LayerPage>;

export function isLayerPage(page: NavigationPage): page is LayerPage {
  return navigationRegistry.get(page).placement === "layer";
}

export interface InstanceDetailRequest {
  instanceId: string;
  tab?: "overview" | "content" | "worlds" | "logs" | "settings";
  /** With the logs: analyse the crash and show the result at once. */
  report?: boolean;
  presentation?: "drawer" | "page";
  requestId: number;
}

export type NavigationIntent =
  | { type: "instance"; instanceId: string; tab?: InstanceDetailRequest["tab"]; report?: boolean; presentation?: InstanceDetailRequest["presentation"] }
  | { type: "discover"; boundInstanceId: string };

export const PageBackContext = createContext<{ label: string; goBack: () => void } | null>(null);

function historyState() {
  const state: unknown = window.history.state;
  return state && typeof state === "object" ? state as Record<string, unknown> : {};
}

export function createLayerHistory() {
  const key = `layer-${Date.now()}-${Math.random().toString(36).slice(2)}`;
  let entry: { destination: DestinationPage; opener: HTMLElement | null } | null = null;

  const ownsEntry = () => historyState().vxLayerPage === key;

  function push() {
    window.history.pushState({ ...historyState(), vxLayerPage: key }, "");
  }

  return {
    get entry() { return entry; },
    ownsEntry,
    enter(destination: DestinationPage, opener: HTMLElement | null) {
      if (entry) return;
      entry = { destination, opener };
      const state = historyState();
      if ("vxDrawerSession" in state) {
        // The drawer is leaving with the Library page. Transfer its drill-in
        // entry so a single Back press returns to the Library list.
        const { vxDrawerSession: _session, vxLibraryDrawer: _drawer, ...rest } = state;
        window.history.replaceState({ ...rest, vxLayerPage: key }, "");
      } else {
        push();
      }
    },
    restore() {
      if (!ownsEntry()) push();
    },
    leave() {
      entry = null;
      if (!ownsEntry()) return Promise.resolve();
      return new Promise<void>((resolve) => {
        function settled() {
          window.clearTimeout(timer);
          window.removeEventListener("popstate", settled);
          resolve();
        }
        const timer = window.setTimeout(() => {
          if (ownsEntry()) {
            const { vxLayerPage: _layer, ...rest } = historyState();
            window.history.replaceState(rest, "");
          }
          settled();
        }, 500);
        window.addEventListener("popstate", settled, { once: true });
        window.history.back();
      });
    },
  };
}
