import { useEffect, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { Box, Copy, Maximize2, Minus, X } from "lucide-react";
import { IconButton } from "../components/ui/Button";
import { useConfirm } from "../components/ui/ConfirmDialog";
import { useToast } from "../components/ui/ToastProvider";
import { ICON } from "../design/icons";
import { command } from "../lib/launcher";
import { getLauncherWindow } from "../lib/window";
import { useGlassTint } from "../visual/glass/glassContext";
import "./shell.css";

function getBarMaterial() {
  const material = new URLSearchParams(window.location.search).get("bar-material");
  // Owner A/B 2026-12-05: the light frost is the default; ?bar-material=clear|frosted keeps the others.
  return material === "clear" || material === "frosted" ? material : "light";
}

interface ServerSummary { name: string; status: string; pid: number | null }

/** Names of the servers that closing the launcher stops. A slow answer never holds the window open. */
async function runningServers(): Promise<string[]> {
  const servers = await Promise.race([
    command<ServerSummary[]>("list_managed_servers").catch(() => []),
    new Promise<ServerSummary[]>((resolve) => { setTimeout(() => resolve([]), 1500); }),
  ]);
  // "error" with a process is a server that outlived an earlier session: closing leaves it alone.
  return (servers ?? []).filter((server) => server.pid && server.status !== "error").map((server) => server.name);
}

export function WindowChrome({ children, cluster, inert }: { children?: ReactNode; cluster?: ReactNode; inert?: boolean }) {
  const { t } = useTranslation();
  const barRef = useRef<HTMLDivElement>(null);
  const checkingClose = useRef(false);
  const [material] = useState(getBarMaterial);
  const expandedLabels = import.meta.env.DEV && new URLSearchParams(window.location.search).has("stress-locale");
  useGlassTint(barRef, "bar", material !== "clear");
  const { notify } = useToast();
  const confirm = useConfirm();
  const [maximized, setMaximized] = useState(false);
  useEffect(() => {
    const window = getLauncherWindow();
    if (!window) return;
    let active = true;
    // A resize follows every maximize and restore, so this is the one place that reads the state.
    const update = () => void window.isMaximized().then((value) => {
      if (!active) return;
      setMaximized(value);
      document.documentElement.dataset.windowState = value ? "maximized" : "normal";
    }).catch(() => {});
    update();
    const unlisten = window.onResized(update);
    unlisten.catch((cause) => console.error("[voxelight] could not follow the window size", cause));
    return () => {
      active = false;
      void unlisten.then((dispose) => dispose()).catch(() => {});
    };
  }, []);

  type LauncherWindow = NonNullable<ReturnType<typeof getLauncherWindow>>;
  async function control(action: (window: LauncherWindow) => Promise<unknown>) {
    const window = getLauncherWindow();
    if (!window) return;
    try {
      await action(window);
    } catch {
      notify({ id: "window-control", message: t("shell:window.controlFailed"), kind: "error" });
    }
  }

  async function toggleMaximize(window: LauncherWindow) {
    await window.toggleMaximize();
    const value = await window.isMaximized();
    setMaximized(value);
    document.documentElement.dataset.windowState = value ? "maximized" : "normal";
  }

  async function close(window: LauncherWindow) {
    if (checkingClose.current) return;
    checkingClose.current = true;
    const stage = (name: string) => window.emitTo(window.label, "launcher://close-stage", name);
    try {
      await stage("server-lookup");
      const names = await runningServers();
      if (names.length > 0) {
        await stage("decision");
        if (!await confirm(
          t("shell:window.closeServer", { name: names.join(", ") }),
          { title: t("shell:window.closeServerTitle"), confirmLabel: t("shell:window.closeServerConfirm"), tone: "danger" },
        )) {
          await stage("cancel");
          return;
        }
      }
      await stage("renderer");
      await window.close();
    } catch (error) {
      await stage("cancel").catch(() => {});
      throw error;
    } finally {
      checkingClose.current = false;
    }
  }

  return (
    <header
      className="vx-window-chrome"
      inert={inert}
      data-no-cursor-halo
      data-window-state={maximized ? "maximized" : "normal"}
      data-expanded-labels={expandedLabels ? "" : undefined}
      data-tauri-drag-region="deep"
    >
      <div ref={barRef} className="vx-window-chrome__bar" data-bar-material={material}>
        {material !== "clear" ? <span className="vx-window-chrome__material vx-glass-surface" aria-hidden="true" /> : null}
        <div className="vx-window-chrome__identity">
          <div className="vx-window-chrome__brand" aria-label={t("shell:brand.name")}><Box size={ICON.xl} aria-hidden="true" /><span>Voxelight</span></div>
          <div
            className="vx-window-chrome__drag"
            aria-hidden="true"
          />
        </div>
        {children}
        <div className="vx-topbar" data-no-world-hover>{cluster}</div>
        <div className="vx-window-chrome__controls" role="group" aria-label={t("common:a11y.windowControls")}>
          <IconButton size="sm" label={t("common:actions.minimize")} icon={<Minus />} onClick={() => void control((window) => window.minimize())} />
          <IconButton
            size="sm"
            label={maximized ? t("common:actions.restore") : t("common:actions.maximize")}
            icon={maximized ? <Copy /> : <Maximize2 />}
            onClick={() => void control(toggleMaximize)}
          />
          <IconButton size="sm" label={t("shell:window.close")} icon={<X />} onClick={() => void control(close)} />
        </div>
      </div>
    </header>
  );
}
