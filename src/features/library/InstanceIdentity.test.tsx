// @vitest-environment jsdom
import { act, createElement, Fragment, type HTMLAttributes, type ReactNode, type Ref } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { InstanceIdentity, InstanceIdentityProvider } from "./InstanceIdentity";
import { InstanceCard } from "./InstanceCard";
import { InstanceDetailPage } from "./InstanceDetailPage";
import type { Instance } from "../../lib/launcher";
import type { MotionTier } from "../../design/motion";

type LayoutEvents = { onLayoutAnimationStart?: () => void; onLayoutAnimationComplete?: () => void };
const layoutEvents = new Map<string, LayoutEvents>();
const layoutBindings = new Map<string, { layoutId?: string; dependency?: string }>();
// jsdom has no layout projection. Drive Motion's public lifecycle boundary;
// the identity component still owns the real card DOM and its cleanup.
vi.mock("motion/react", () => {
  const span = ({ layoutId, layoutDependency, transition: _transition,
    onLayoutAnimationStart, onLayoutAnimationComplete, ...props }:
    HTMLAttributes<HTMLSpanElement> & LayoutEvents & { ref?: Ref<HTMLSpanElement>; "data-identity": string;
      layoutId?: string; layoutDependency?: string; transition?: unknown }) => {
    layoutEvents.set(props["data-identity"], { onLayoutAnimationStart, onLayoutAnimationComplete });
    layoutBindings.set(props["data-identity"], { layoutId, dependency: layoutDependency });
    return createElement("span", props);
  };
  // The card's opacity is a motion value that only the real motion reads.
  const article = ({ transition: _transition, layout: _layout, layoutDependency: _dependency, style: _style, ...props }:
    HTMLAttributes<HTMLElement> & { transition?: unknown; layout?: unknown; layoutDependency?: unknown; style?: unknown }) =>
    createElement("article", props);
  const useMotionValue = (value: number) => ({ get: () => value, set: () => undefined });
  return { motion: { span, article }, useIsPresent: () => true, useMotionValue, LayoutGroup: ({ children }: { children?: ReactNode }) => createElement(Fragment, null, children) };
});
vi.mock("../../lib/launcher", () => ({ desktop: false }));
vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key, i18n: { language: "en-US" } }),
}));
vi.mock("../../app/AppearanceProvider", () => ({
  useAppearance: () => ({ effects: "lite", reducedMotion: true, reducedTransparency: false, highContrast: false }),
}));
vi.mock("../../app/controller/LauncherProvider", () => ({
  useLauncher: () => ({ run: async (_key: string, action: () => Promise<void>) => action() }),
}));
vi.mock("./InstanceOverview", () => ({ InstanceOverview: () => null }));
vi.mock("./InstanceContent", () => ({ InstanceContent: () => null }));
vi.mock("./InstanceWorlds", () => ({ InstanceWorlds: () => null }));
vi.mock("./InstanceLogs", () => ({ InstanceLogs: () => null }));
vi.mock("./InstanceSettings", () => ({ InstanceSettings: () => null }));

let container: HTMLDivElement;
let root: Root;
type Kind = "instance" | "version-directory";

function render({ tier = "full", kind = "instance", returning = true, placement = "card", visible = true,
  loader, versionId = "1.21.1", crystallize = false }:
  { tier?: MotionTier; kind?: Kind; returning?: boolean; placement?: "card" | "detail"; visible?: boolean;
    loader?: string | null; versionId?: string; crystallize?: boolean } = {}) {
  act(() => root.render(<InstanceIdentityProvider tier={tier} returningIdentity={returning ? `${kind}:origin` : undefined}>
    <article className="vx-instance-card" data-card="origin">
      {visible && <InstanceIdentity kind={kind} placement={placement} crystallize={crystallize}
        instance={{ id: "origin", loader, versionId, createdAt: "2026-11-01" }} />}
    </article>
    <article className="vx-instance-card" data-card="other">
      <InstanceIdentity kind={kind} instance={{ id: "other", versionId: "1.21.1", createdAt: "2026-11-01" }} />
    </article>
  </InstanceIdentityProvider>));
}
function card(id = "origin") { return container.querySelector<HTMLElement>(`[data-card="${id}"]`)!; }
function emit(event: keyof LayoutEvents, id = "origin") { act(() => layoutEvents.get(id)?.[event]?.()); }
function renderNode(node: ReactNode) { act(() => root.render(node)); }
function iconFamily(element: Element | null) {
  return element?.querySelector(".vx-instance-icon-tile")?.getAttribute("data-family");
}

const fabricInstance: Instance = {
  id: "fabric-world",
  name: "Fabric World",
  versionId: "24w14a",
  gameDirectory: "C:\\Glyph",
  createdAt: "2026-01-01T00:00:00Z",
  category: "",
  iconPath: null,
  notes: "",
  maxMemoryMb: null,
  javaPath: null,
  jvmArguments: null,
  screenWidth: null,
  screenHeight: null,
  totalPlayTime: 0,
  loader: "fabric",
  loaderVersion: "0.16.10",
};
const loaderVersion: Instance = {
  id: "fabric-loader-0.16.10-24w14a",
  name: "Fabric 24w14a",
  versionId: "fabric-loader-0.16.10-24w14a",
  gameDirectory: "C:\\Loader",
  createdAt: "2026-01-01T00:00:00Z",
  category: "",
  iconPath: null,
  notes: "",
  maxMemoryMb: null,
  javaPath: null,
  jvmArguments: null,
  screenWidth: null,
  screenHeight: null,
  totalPlayTime: 0,
  loader: "fabric",
  loaderVersion: "0.16.10",
  kind: "version",
};

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  container = document.createElement("div"); document.body.append(container); root = createRoot(container);
  layoutEvents.clear();
  layoutBindings.clear();
});
afterEach(() => { act(() => root.unmount()); container.remove(); });

describe("return identity card elevation", () => {
  it.each(["instance", "version-directory"] as const)("passes a stable %s shared layout key and distinct placement dependencies to Motion", kind => {
    render({ kind, placement: "card" });
    expect(layoutBindings.get("origin")).toEqual({ layoutId: `${kind}-identity-origin`, dependency: "origin:card" });
    render({ kind, placement: "detail", returning: false });
    expect(layoutBindings.get("origin")).toEqual({ layoutId: `${kind}-identity-origin`, dependency: "origin:detail" });
    render({ kind, placement: "card", tier: "fade" });
    expect(layoutBindings.get("origin")).toEqual({ layoutId: undefined, dependency: undefined });
  });

  it.each(["instance", "version-directory"] as const)("raises only the returning %s card for its active flight", kind => {
    render({ kind });
    expect(card().hasAttribute("data-identity-flight")).toBe(false);
    emit("onLayoutAnimationStart", "other");
    expect(card("other").hasAttribute("data-identity-flight")).toBe(false);
    emit("onLayoutAnimationStart");
    expect(card().hasAttribute("data-identity-flight")).toBe(true);
    // The library consumes its previous-detail record before the flight ends.
    render({ kind, returning: false });
    expect(card().hasAttribute("data-identity-flight")).toBe(true);
    emit("onLayoutAnimationComplete");
    expect(card().hasAttribute("data-identity-flight")).toBe(false);
    emit("onLayoutAnimationStart");
    expect(card().hasAttribute("data-identity-flight")).toBe(false);
  });

  it("does not raise an initial card during collection reordering", () => {
    render({ returning: false }); emit("onLayoutAnimationStart");
    expect(card().hasAttribute("data-identity-flight")).toBe(false);
  });

  it("clears the elevation when a return is interrupted by opening details", () => {
    render(); emit("onLayoutAnimationStart");
    expect(card().hasAttribute("data-identity-flight")).toBe(true);
    render({ placement: "detail", returning: false });
    expect(card().hasAttribute("data-identity-flight")).toBe(false);
    emit("onLayoutAnimationStart");
    expect(card().hasAttribute("data-identity-flight")).toBe(false);
  });

  it("clears an interrupted flight when its identity is removed", () => {
    render(); emit("onLayoutAnimationStart");
    expect(card().hasAttribute("data-identity-flight")).toBe(true);
    render({ visible: false, returning: false });
    expect(card().hasAttribute("data-identity-flight")).toBe(false);
    render({ returning: false }); emit("onLayoutAnimationStart");
    expect(card().hasAttribute("data-identity-flight")).toBe(false);
  });

  it.each(["fade", "none"] as const)("clears an active flight when the tier changes to %s", tier => {
    render(); emit("onLayoutAnimationStart");
    expect(card().hasAttribute("data-identity-flight")).toBe(true);
    render({ tier });
    expect(card().hasAttribute("data-identity-flight")).toBe(false);
    emit("onLayoutAnimationStart");
    expect(card().hasAttribute("data-identity-flight")).toBe(false);
  });
});

describe("Library icon identity", () => {
  it("keeps the icon decorative and marks the instance for its install reveal", () => {
    render({ loader: "forge", crystallize: true });
    const identity = card().querySelector(".vx-instance-identity")!;
    expect(identity.getAttribute("aria-hidden")).toBe("true");
    expect(identity.getAttribute("data-crystallize")).toBe("true");
    expect(iconFamily(identity)).toBe("forge");
  });
});

const cardHandlers = {
  onOpen: () => {},
  onLaunch: () => {},
  onStop: () => {},
  onCancel: () => {},
  onLogs: () => {},
  onOpenFolder: () => {},
  onHide: () => {},
  onRecycle: () => {},
  onActivate: () => {},
  onToggle: () => {},
};

describe("instance icon callers", () => {
  it("keeps the same instance tile on the card, detail page and back", () => {
    const expected = "fabric";
    const instanceCard = <InstanceCard instance={fabricInstance} {...cardHandlers} />;
    renderNode(instanceCard);
    expect(iconFamily(container.querySelector(".vx-instance-card__select"))).toBe(expected);
    renderNode(<InstanceDetailPage instance={fabricInstance} onBack={() => {}} onChanged={async () => {}} onLaunch={() => {}} />);
    expect(iconFamily(container.querySelector(".vx-detail-header"))).toBe(expected);
    renderNode(instanceCard);
    expect(iconFamily(container.querySelector(".vx-instance-card__select"))).toBe(expected);
  });

  it("keeps the same loader-profile instance tile on the card, detail page and back", () => {
    const expected = "fabric";
    const instanceCard = <InstanceCard instance={loaderVersion} {...cardHandlers} />;
    renderNode(instanceCard);
    expect(iconFamily(container.querySelector(".vx-instance-card__select"))).toBe(expected);
    renderNode(<InstanceDetailPage instance={loaderVersion} onBack={() => {}} onChanged={async () => {}} onLaunch={() => {}} />);
    expect(iconFamily(container.querySelector(".vx-detail-header"))).toBe(expected);
    renderNode(instanceCard);
    expect(iconFamily(container.querySelector(".vx-instance-card__select"))).toBe(expected);
  });
});
