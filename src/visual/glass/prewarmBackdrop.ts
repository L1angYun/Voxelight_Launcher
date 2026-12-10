/**
 * Prewarms Chromium/ANGLE D3D11's frosted backdrop-filter + rounded-corner + shadow
 * shader pipeline during startup idle so the first drawer or tour card does not pay a
 * ~70-90 ms GPU compile stall. Removes the probe element after three animation frames
 * so material audits never observe it.
 */
export function prewarmFrostedBackdrop(host?: HTMLElement | null): () => void {
  if (typeof document === "undefined" || typeof window === "undefined") {
    return () => {};
  }

  let cancelled = false;
  let idleHandle: number | null = null;
  let timeoutHandle: number | null = null;
  let raf1 = 0;
  let raf2 = 0;
  let raf3 = 0;
  let probe: HTMLDivElement | null = null;

  const cleanupProbe = () => {
    if (raf1) cancelAnimationFrame(raf1);
    if (raf2) cancelAnimationFrame(raf2);
    if (raf3) cancelAnimationFrame(raf3);
    raf1 = 0;
    raf2 = 0;
    raf3 = 0;
    probe?.remove();
    probe = null;
  };

  const run = () => {
    idleHandle = null;
    timeoutHandle = null;
    if (cancelled || document.hidden) return;
    const root = document.documentElement.dataset;
    if (
      root.effects !== "full" ||
      root.overlayMaterial !== "frosted" ||
      root.reducedTransparency === "true" ||
      root.highContrast === "true"
    ) {
      return;
    }
    const container = host ?? document.body;
    if (!container) return;

    probe = document.createElement("div");
    probe.setAttribute("aria-hidden", "true");
    probe.dataset.vxPrewarm = "backdrop";
    Object.assign(probe.style, {
      position: "fixed",
      right: "0px",
      top: "82px",
      width: "160px",
      height: "160px",
      pointerEvents: "none",
      zIndex: "0",
      transform: "translateX(159px)",
      willChange: "transform",
      borderLeft: "1px solid var(--glass-rim-outer)",
      borderTop: "1px solid var(--glass-rim-outer)",
      borderTopLeftRadius: "var(--radius-lg)",
      background: "color-mix(in oklab, var(--surface-overlay) 80%, transparent)",
      boxShadow: "var(--edge-overlay-rim)",
      backdropFilter: "blur(var(--glass-blur-frosted)) saturate(var(--glass-saturate))",
      webkitBackdropFilter: "blur(var(--glass-blur-frosted)) saturate(var(--glass-saturate))",
    });

    const shadow = document.createElement("div");
    shadow.setAttribute("aria-hidden", "true");
    Object.assign(shadow.style, {
      position: "absolute",
      inset: "0px",
      borderTopLeftRadius: "var(--radius-lg)",
      pointerEvents: "none",
      zIndex: "-1",
      boxShadow: "var(--shadow-5)",
    });
    probe.append(shadow);
    container.append(probe);

    if (typeof requestAnimationFrame === "function") {
      raf1 = requestAnimationFrame(() => {
        raf1 = 0;
        if (cancelled) {
          cleanupProbe();
          return;
        }
        raf2 = requestAnimationFrame(() => {
          raf2 = 0;
          if (cancelled) {
            cleanupProbe();
            return;
          }
          raf3 = requestAnimationFrame(() => {
            raf3 = 0;
            cleanupProbe();
          });
        });
      });
    } else {
      cleanupProbe();
    }
  };

  const w = window as Window & {
    requestIdleCallback?: (cb: () => void, opts?: { timeout: number }) => number;
    cancelIdleCallback?: (id: number) => void;
  };
  if (typeof w.requestIdleCallback === "function") {
    idleHandle = w.requestIdleCallback(run, { timeout: 1200 });
  } else {
    timeoutHandle = window.setTimeout(run, 300);
  }

  return () => {
    cancelled = true;
    if (idleHandle !== null && typeof w.cancelIdleCallback === "function") {
      w.cancelIdleCallback(idleHandle);
      idleHandle = null;
    }
    if (timeoutHandle !== null) {
      window.clearTimeout(timeoutHandle);
      timeoutHandle = null;
    }
    cleanupProbe();
  };
}
