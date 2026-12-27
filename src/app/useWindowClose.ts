import { useEffect, useEffectEvent } from "react";
import { pauseWrites } from "./exitWrites";
import { getLauncherWindow } from "../lib/window";

export function closeStage(name: "settings" | "decision" | "cancel") {
  const win = getLauncherWindow();
  if (win) void win.emitTo(win.label, "launcher://close-stage", name).catch(() => {});
}

export function freezeForExit() {
  const resume = pauseWrites();
  // Modal dialogs escape inherited inertness. A pending crash report
  // can open one even after the native close has been approved.
  const frozen = new Set<Element>();
  const freeze = (element: Element) => {
    if (element.hasAttribute("inert")) return;
    frozen.add(element);
    element.setAttribute("inert", "");
  };
  freeze(document.body);
  document.querySelectorAll("dialog[open]").forEach(freeze);
  const dialogs = new MutationObserver((changes) => {
    for (const { target } of changes) {
      if (target instanceof HTMLDialogElement && target.open) freeze(target);
    }
  });
  dialogs.observe(document.body, { subtree: true, attributeFilter: ["open"] });
  const stopShortcut = (event: KeyboardEvent) => event.stopImmediatePropagation();
  window.addEventListener("keydown", stopShortcut, true);
  return () => {
    resume();
    window.removeEventListener("keydown", stopShortcut, true);
    dialogs.disconnect();
    frozen.forEach((element) => element.removeAttribute("inert"));
  };
}

/** Keep a single native registration across rerenders and locale changes. */
export function useWindowClose(canClose: () => Promise<boolean>, onFailure: () => void) {
  const ask = useEffectEvent(canClose);
  const failed = useEffectEvent(onFailure);
  useEffect(() => {
    const win = getLauncherWindow();
    if (!win) return;
    let active = true;
    let closing = false;
    let acknowledged = false;
    let earlyRequest = false;
    let restore: (() => void) | undefined;
    const blocked = () => {
      restore?.();
      restore = undefined;
      closing = false;
      if (active) failed();
    };
    const request = async () => {
      if (!active || closing || document.body.hasAttribute("inert")) return;
      if (!acknowledged) {
        earlyRequest = true;
        return;
      }
      closing = true;
      closeStage("settings");
      try {
        const allowed = await ask();
        if (!active || !allowed) {
          closeStage("cancel");
          closing = false;
          return;
        }
        restore = freezeForExit();
        await win.emitTo(win.label, "launcher://close-approved");
      } catch {
        closeStage("cancel");
        blocked();
      }
    };

    // Native requests stay pending until the guard is listening. Retry both
    // failed registration and a missing acknowledgement without approving.
    const listeners: Array<() => void> = [];
    let retry: ReturnType<typeof setTimeout>;
    const connect = async () => {
      if (!active || acknowledged) return;
      try {
        if (listeners.length === 0) {
          const registered = await Promise.allSettled([
            win.listen("launcher://close-blocked", blocked),
            win.listen<boolean>("launcher://close-guard-ack", ({ payload }) => {
              acknowledged = true;
              clearTimeout(retry);
              if (payload || earlyRequest) void request();
              earlyRequest = false;
            }),
            win.listen("launcher://close-requested", request),
          ]);
          const disposers = registered.flatMap((result) => result.status === "fulfilled" ? [result.value] : []);
          if (!active || disposers.length !== registered.length) {
            disposers.forEach((dispose) => dispose());
            if (!active) return;
            throw new Error("Close guard unavailable");
          }
          listeners.push(...disposers);
        }
        // A stalled delivery must not hold the retry timer hostage.
        void win.emitTo(win.label, "launcher://close-guard-ready").catch(() => {
          if (active && !acknowledged) failed();
        });
      } catch {
        if (active) failed();
      }
      if (active && !acknowledged) retry = setTimeout(() => void connect(), 1000);
    };
    void connect();
    return () => {
      active = false;
      clearTimeout(retry);
      listeners.forEach((dispose) => dispose());
      restore?.();
    };
  }, []);
}
