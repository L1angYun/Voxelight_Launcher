// SPDX-License-Identifier: GPL-3.0-only
import "../../../src/design/tokens.css";
import { useState, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { I18nextProvider } from "react-i18next";
import { AppearanceProvider, useAppearance } from "../../../src/app/AppearanceProvider";
import { Dialog } from "../../../src/components/ui/Dialog";
import { ToastProvider, useToast } from "../../../src/components/ui/ToastProvider";
import { GlassProvider } from "../../../src/visual/glass/GlassSystem";
import { createLauncherI18n } from "../../../src/i18n";
import { defaults, type Config } from "../../../src/lib/launcher";
import "../../../src/design/global.css";
import "../../../src/design/surfaces.css";
import "../../../src/design/controls.css";
import "../../../src/design/overlays.css";

const parameters = new URLSearchParams(location.search);
const theme = parameters.get("theme") === "light" ? "light" : "dark";
const effects = parameters.get("effects") === "lite" ? "lite" : "full";
const config: Config = {
  ...defaults,
  gameDirectory: "C:\\ToastReview", javaPath: "", maxMemoryMb: 4096, memoryMode: "manual", jvmArguments: "", versionIsolation: true,
  theme, downloadConcurrency: 6, microsoftClientId: "", downloadLimitKib: 0, downloadSource: "official",
  screenWidth: 1280, screenHeight: 720, language: "en-US", accentColor: "#0078d4", effects,
  worldScene: "horizon", worldMaterial: "lattice", accentSource: "system", soundEnabled: false,
  javaAutoDownload: false, defaultSkin: "steve",
};

function Harness() {
  const { notify, dismiss } = useToast();
  const [open, setOpen] = useState(false);
  const [dismissed, setDismissed] = useState(0);
  const onDismiss = () => setDismissed(value => value + 1);
  return <main style={{ padding: 32, display: "grid", gap: 16, justifyItems: "start" }}>
    <h1>Toast and dialog motion acceptance</h1>
    <button id="notify-long" onClick={() => notify({ id: "launcher", kind: "info", onDismiss,
      message: "Preparing a large launcher installation with several additional downloads. This long notification must keep its original right and bottom alignment while a shorter launcher message replaces it." })}>Long launcher message</button>
    <button id="notify-short" onClick={() => notify({ id: "launcher", kind: "error", onDismiss, message: "Failed." })}>Short launcher message</button>
    <button id="notify-info-update" onClick={() => notify({ id: "launcher", kind: "info", onDismiss, message: "Still preparing." })}>Update launcher progress</button>
    <button id="dismiss-launcher" onClick={() => dismiss("launcher")}>Dismiss launcher</button>
    <button id="open-dialog" onClick={() => setOpen(true)}>Open dialog</button>
    <output id="dismissed-count">{dismissed}</output>
    <Dialog open={open} onOpenChange={setOpen} title="Notification host" description="A real modal dialog hosts the active notification.">
      <button id="dialog-first" data-dialog-autofocus="true">First dialog control</button>
      <button id="close-dialog" onClick={() => setOpen(false)}>Close dialog</button>
    </Dialog>
  </main>;
}

/** As in the app (AppProviders): notifications and dialogs live inside the glass system. */
function AppGlass({ children }: { children: ReactNode }) {
  const { effects, reducedMotion, reducedTransparency, highContrast } = useAppearance();
  return <GlassProvider effects={effects} reducedMotion={reducedMotion} reducedTransparency={reducedTransparency}
    highContrast={highContrast} className="vx-app">{children}</GlassProvider>;
}

const i18n = createLauncherI18n("en-US", "en-US");
await i18n.initPromise;
createRoot(document.getElementById("root")!).render(<I18nextProvider i18n={i18n}>
  <AppearanceProvider config={config}><AppGlass><ToastProvider><Harness /></ToastProvider></AppGlass></AppearanceProvider>
</I18nextProvider>);
