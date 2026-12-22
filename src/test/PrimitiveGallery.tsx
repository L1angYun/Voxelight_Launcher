import { useEffect, useMemo, useState } from "react";
import { I18nextProvider } from "react-i18next";
import {
  FolderOpen,
  MoreHorizontal,
  Plus,
  RefreshCw,
  Server,
  Settings,
  Shield,
  SlidersHorizontal,
  Sparkles,
} from "lucide-react";
import { AppearanceProvider } from "../app/AppearanceProvider";
import { DEFAULT_ACCENT } from "../design/accent";
import { createLauncherI18n } from "../i18n";
import { ICON } from "../design/icons";
import type { Config, SystemAppearance } from "../lib/launcher";
import { Badge, type BadgeTone } from "../components/ui/Badge";
import { Button, IconButton } from "../components/ui/Button";
import { Chip } from "../components/ui/Chip";
import { ChoiceCard, ChoiceGroup } from "../components/ui/ChoiceCard";
import { ErrorBanner, ErrorPanel } from "../components/ui/ErrorSurface";
import { Kbd } from "../components/ui/Kbd";
import { ListRow } from "../components/ui/ListRow";
import { Notice } from "../components/ui/Notice";
import { PageToolbar } from "../components/ui/PageToolbar";
import { RailNav } from "../components/ui/RailNav";
import { SearchField } from "../components/ui/SearchField";
import { SectionHeading } from "../components/ui/SectionHeading";
import { Segmented } from "../components/ui/Segmented";
import { StatusMark, type StatusMarkState } from "../components/ui/StatusMark";
import { Rail, RailList, RailListItem, Workspace } from "../components/ui/Workspace";
import "../components/ui/AnchoredListbox.css";
import "./primitive-gallery.css";

const STATUS_ITEMS: readonly { state: StatusMarkState; label: string }[] = [
  { state: "ok", label: "ok" },
  { state: "slow", label: "slow" },
  { state: "offline", label: "offline" },
  { state: "stopped", label: "stopped" },
  { state: "error", label: "error" },
  { state: "unknown", label: "unknown" },
  { state: "busy", label: "busy" },
];

const BADGE_TONES: readonly BadgeTone[] = ["neutral", "info", "success", "warning", "danger"];

export default function PrimitiveGallery() {
  const params = useMemo(() => new URLSearchParams(window.location.search), []);
  const theme = params.get("theme") === "light" ? "light" : "dark";
  const highContrast = params.get("hc") === "true";
  const motion = (params.get("motion") as "full" | "fade" | "none" | null) ?? "full";
  const lang = params.get("lang") || "en-US";

  const config = useMemo<Config>(() => ({
    gameDirectory: "",
    gameFolders: [],
    javaPath: "",
    maxMemoryMb: 4096,
    memoryMode: "auto",
    minMemoryMb: null,
    jvmArguments: "",
    versionIsolation: true,
    theme,
    downloadConcurrency: 4,
    microsoftClientId: "",
    downloadLimitKib: 0,
    downloadSource: "official",
    proxyMode: "system",
    proxyScheme: "http",
    proxyHost: "",
    proxyPort: 7890,
    gameProxyMode: "system",
    screenWidth: 854,
    screenHeight: 480,
    language: lang,
    accentColor: DEFAULT_ACCENT,
    effects: motion === "fade" ? "lite" : "full",
    worldScene: "horizon",
    worldMaterial: "lattice",
    accentSource: "system",
    soundEnabled: false,
    notificationsEnabled: true,
    customBackground: null,
    ambientLightEnabled: true,
    ambientLightIntensity: 0.6,
    backgroundBlur: 8,
    backgroundDim: 0.35,
    backgroundDrift: false,
    backgroundWorld: true,
    javaAutoDownload: true,
    usePatchedLwjgl: true,
    patchedLwjglNoticeShown: false,
    defaultSkin: "steve",
    checkForUpdates: false,
    updateSource: "auto",
    updateChannel: "stable",
    tourCompleted: true,
    assistantProvider: "openai",
    assistantBaseUrl: "",
    assistantModel: "",
    assistantPermission: "readOnly",
    assistantMcpPort: 0,
    assistantProactive: false,
  }), [theme, lang, motion]);

  const systemAppearance = useMemo<SystemAppearance>(() => ({
    accentColor: DEFAULT_ACCENT,
    animationsEnabled: motion !== "none",
    advancedEffectsEnabled: motion === "full",
    locale: lang,
  }), [motion, lang]);

  return (
    <AppearanceProvider config={config} systemAppearance={systemAppearance} resolved>
      <PrimitiveGalleryInner theme={theme} highContrast={highContrast} motion={motion} lang={lang} />
    </AppearanceProvider>
  );
}

function PrimitiveGalleryInner({
  theme,
  highContrast,
  motion,
  lang,
}: {
  theme: "dark" | "light";
  highContrast: boolean;
  motion: "full" | "fade" | "none";
  lang: string;
}) {
  const i18n = useMemo(() => createLauncherI18n(lang, lang, false), [lang]);

  useEffect(() => {
    const root = document.documentElement;
    if (highContrast) {
      root.dataset.highContrast = "true";
      root.dataset.motionTier = "none";
      root.dataset.reducedMotion = "true";
    }
    root.lang = lang;
  }, [highContrast, lang]);

  const [railNav, setRailNav] = useState("general");
  const [railItem, setRailItem] = useState("survival");
  const [searchMd, setSearchMd] = useState("");
  const [searchLg, setSearchLg] = useState("sodium");
  const [filterTab, setFilterTab] = useState("all");
  const [enSegTab, setEnSegTab] = useState("overview");
  const [choice, setChoice] = useState("fabric");
  const [pressedToggle, setPressedToggle] = useState(false);
  const [chips, setChips] = useState(["1.21.4", "Fabric", "Client"]);
  const [selectedRow, setSelectedRow] = useState("opt-1");

  return (
    <I18nextProvider i18n={i18n}>
      <div className="vx-gallery-root" data-gallery-ready="true">
        <main className="vx-gallery-inner">
          <header className="vx-gallery-header">
            <div>
              <h1>DL-05 Primitive Gallery</h1>
              <p>Dev-only verification surface for layout, status, badge, notice, and state-ladder primitives.</p>
            </div>
            <div className="vx-gallery-row">
              <Badge tone="info" variant="outline">{theme}</Badge>
              {highContrast ? <Badge tone="warning" variant="soft">HC</Badge> : null}
              <Badge tone="neutral" variant="soft">{motion}</Badge>
            </div>
          </header>

          <section className="vx-gallery-section" aria-label="Surface Roles">
            <SectionHeading title="Surface Roles" description="Panel (E1), sunken well (E-1), and raised card (E1+)." />
            <div className="vx-gallery-grid">
              <div className="vx-panel" data-gallery-panel>
                <SectionHeading title="Panel surface" rule="below" count={3} actions={<IconButton size="sm" variant="ghost" label="Refresh" icon={<RefreshCw size={ICON.sm} />} />} />
                <div className="vx-well" data-gallery-well>
                  <div className="vx-gallery-well-probe">
                    <span className="vx-gallery-indicator-dot" data-gallery-well-dot aria-hidden="true" />
                    <span>Sunken well inside panel</span>
                  </div>
                </div>
              </div>
              <div className="vx-card" data-gallery-card>
                <SectionHeading title="Card surface" variant="overline" />
                <p>Elevated card for standalone world-layer items.</p>
              </div>
            </div>
          </section>

          <section className="vx-gallery-section" aria-label="Workspace and Rail">
            <SectionHeading title="Workspace & Rail" />
            <Workspace data-gallery-workspace>
              <Rail label="Workspace rail" header={<SectionHeading title="Sections" variant="overline" />}>
                <div className="vx-gallery-stack">
                  <RailNav
                    label="Settings rail"
                    value={railNav}
                    onChange={setRailNav}
                    options={[
                      { value: "general", label: "General", icon: <Settings size={ICON.md} /> },
                      { value: "java", label: "Java & Memory", icon: <SlidersHorizontal size={ICON.md} /> },
                      { value: "security", label: "Security", icon: <Shield size={ICON.md} /> },
                    ]}
                  />
                  <RailList label="Servers">
                    <RailListItem
                      icon={<Server size={ICON.lg} />}
                      title="Survival SMP"
                      meta="play.voxelight.dev:25565"
                      selected={railItem === "survival"}
                      onSelect={() => setRailItem("survival")}
                      actions={<IconButton size="sm" variant="ghost" label="More options" icon={<MoreHorizontal size={ICON.sm} />} />}
                    />
                    <RailListItem
                      icon={<Server size={ICON.lg} />}
                      title="Creative Lab"
                      meta="192.168.1.40:25566"
                      selected={railItem === "creative"}
                      onSelect={() => setRailItem("creative")}
                      actions={<IconButton size="sm" variant="ghost" label="More options" icon={<MoreHorizontal size={ICON.sm} />} />}
                    />
                  </RailList>
                </div>
              </Rail>

              <div className="vx-panel">
                <PageToolbar
                  label="Library actions"
                  search={<SearchField label="Search workspace" value={searchMd} onChange={setSearchMd} placeholder="Filter items..." />}
                  filters={
                    <Segmented
                      semantic="tabs"
                      label="Filter type"
                      value={filterTab}
                      onChange={setFilterTab}
                      options={[
                        { value: "all", label: "All" },
                        { value: "mods", label: "Mods" },
                        { value: "packs", label: "Packs" },
                      ]}
                    />
                  }
                  overflow={<IconButton size="md" variant="ghost" label="More actions" icon={<MoreHorizontal size={ICON.md} />} />}
                  secondary={<Button variant="secondary" icon={<FolderOpen size={ICON.md} />}>Open folder</Button>}
                  primary={<Button variant="primary" icon={<Plus size={ICON.md} />}>Add instance</Button>}
                />

                <div className="vx-gallery-stack">
                  <SectionHeading title="Installed Mods" count={12} rule="below" />
                  <ListRow
                    size="md"
                    leading={<Sparkles size={ICON.lg} />}
                    title="Sodium"
                    description="Modern rendering engine for client optimization"
                    meta="0.6.5"
                    selected={selectedRow === "row-1"}
                    onClick={() => setSelectedRow("row-1")}
                    actions={<IconButton size="sm" variant="ghost" label="Refresh mod" icon={<RefreshCw size={ICON.sm} />} />}
                  />
                  <ListRow
                    size="lg"
                    leading={<Sparkles size={ICON.lg} />}
                    title="Lithium"
                    description="General-purpose server optimization mod"
                    meta="0.14.2"
                    selected={selectedRow === "row-2"}
                    onClick={() => setSelectedRow("row-2")}
                    actions={<IconButton size="sm" variant="ghost" label="More mod options" icon={<MoreHorizontal size={ICON.sm} />} />}
                  />
                </div>
              </div>
            </Workspace>
          </section>

          <section className="vx-gallery-section" aria-label="Search, Headings and Segmented">
            <div className="vx-gallery-grid">
              <div className="vx-panel vx-gallery-stack">
                <SearchField size="lg" label="Discover search" value={searchLg} onChange={setSearchLg} placeholder="Search Modrinth & CurseForge..." />
                <SearchField size="md" label="Disabled search" value="" onChange={() => {}} placeholder="Unavailable" disabled />
                <fieldset className="vx-gallery-fieldset">
                  <SectionHeading as="legend" title="Legend Heading" count={4} description="Rendered as fieldset legend." />
                  <div className="vx-gallery-row" data-gallery-segmented>
                    <Segmented
                      semantic="tabs"
                      label="Detail tabs"
                      value={enSegTab}
                      onChange={setEnSegTab}
                      options={[
                        { value: "overview", label: "Overview" },
                        { value: "mods", label: "Mods" },
                        { value: "settings", label: "Settings" },
                        { value: "logs", label: "Logs" },
                      ]}
                    />
                  </div>
                </fieldset>
              </div>

              <div className="vx-panel vx-gallery-stack" data-gallery-choices>
                <SectionHeading title="Choice Cards & Toggle" />
                <ChoiceGroup label="Mod loader" value={choice} onChange={setChoice} orientation="grid">
                  <ChoiceCard value="fabric" title="Fabric" description="Lightweight modular loader" />
                  <ChoiceCard value="neoforge" title="NeoForge" description="Community-driven Forge fork" />
                  <ChoiceCard value="vanilla" title="Vanilla" description="Unmodified official release" disabled />
                </ChoiceGroup>
                <div className="vx-gallery-row">
                  <Button
                    variant="secondary"
                    aria-pressed={pressedToggle}
                    onClick={() => setPressedToggle((v) => !v)}
                    data-gallery-toggle
                  >
                    Filter active ({pressedToggle ? "On" : "Off"})
                  </Button>
                </div>
              </div>
            </div>
          </section>

          <section className="vx-gallery-section" aria-label="Status Marks, Badges, Chips and Kbd">
            <div className="vx-gallery-grid">
              <div className="vx-panel vx-gallery-stack" data-gallery-status>
                <SectionHeading title="StatusMark" description="All semantic states at md (8px) and sm (6px)." />
                <div className="vx-gallery-status-grid">
                  {STATUS_ITEMS.map(({ state, label }) => (
                    <div key={`${state}-md`} className="vx-gallery-status-tile">
                      <span className="vx-gallery-status-pad" data-gallery-status-tile={`${state}-md`}>
                        <StatusMark state={state} size="md" label={label} />
                      </span>
                      <span className="vx-gallery-status-label">{label}</span>
                    </div>
                  ))}
                  {STATUS_ITEMS.map(({ state, label }) => (
                    <div key={`${state}-sm`} className="vx-gallery-status-tile">
                      <span className="vx-gallery-status-pad" data-gallery-status-tile={`${state}-sm`}>
                        <StatusMark state={state} size="sm" label={`${label} small`} />
                      </span>
                      <span className="vx-gallery-status-label">{label} sm</span>
                    </div>
                  ))}
                  <div className="vx-gallery-status-tile">
                    <span className="vx-gallery-status-pad" data-gallery-status-tile="busy-weave">
                      <StatusMark state="busy" variant="weave" label="busy weave" />
                    </span>
                    <span className="vx-gallery-status-label">weave</span>
                  </div>
                </div>
              </div>

              <div className="vx-panel vx-gallery-stack" data-gallery-badges>
                <SectionHeading title="Badge, Chip & Kbd" />
                <div className="vx-gallery-row">
                  {BADGE_TONES.map((tone) => (
                    <Badge key={`${tone}-soft`} tone={tone} variant="soft" data-gallery-badge={`${tone}-soft`}>
                      {tone} soft
                    </Badge>
                  ))}
                </div>
                <div className="vx-gallery-row">
                  {BADGE_TONES.map((tone) => (
                    <Badge key={`${tone}-outline`} tone={tone} variant="outline" data-gallery-badge={`${tone}-outline`}>
                      {tone} outline
                    </Badge>
                  ))}
                </div>
                <div className="vx-gallery-row">
                  {chips.map((chip) => (
                    <Chip
                      key={chip}
                      label={chip}
                      onRemove={() => setChips((prev) => prev.filter((item) => item !== chip))}
                    />
                  ))}
                  <Chip label="Locked" onRemove={() => {}} disabled />
                  <Kbd>Ctrl</Kbd>
                  <Kbd>F</Kbd>
                </div>
              </div>
            </div>
          </section>

          <section className="vx-gallery-section" aria-label="Notices and Error Surfaces" data-gallery-notices>
            <SectionHeading title="Notice & ErrorSurface" />
            <div className="vx-gallery-grid">
              <div className="vx-gallery-stack">
                <Notice tone="info" title="Metadata synced">CurseForge and Modrinth indexes are up to date.</Notice>
                <Notice tone="success" title="Export complete" actions={<Button size="sm" variant="ghost">Open</Button>}>Saved archive to instances folder.</Notice>
                <Notice tone="warning" title="Java 21 recommended">Selected profile targets Minecraft 1.21.4.</Notice>
                <Notice tone="danger" title="Launch failed" actions={<Button size="sm" variant="secondary">Retry</Button>}>Missing authentication token.</Notice>
              </div>
              <div className="vx-gallery-stack">
                <ErrorBanner
                  message="Couldn't reach Modrinth."
                  hint="Check your network connection and retry."
                  actions={<Button size="sm" variant="secondary">Retry</Button>}
                />
                <div className="vx-panel vx-gallery-error-slot">
                  <ErrorPanel
                    headingLevel={2}
                    title="Unable to load view"
                    description="Bounded slot error panel without outer stroke."
                    details="ERR_SLOT_TIMEOUT"
                    retryLabel="Retry"
                    onRetry={() => {}}
                  />
                </div>
              </div>
            </div>
          </section>

          <section className="vx-gallery-section" aria-label="Interactive State Ladder" data-gallery-states>
            <SectionHeading title="Interactive State Ladder" description="Hover, press, disabled contrast, and zero bleed-through over dot lattice." />
            <div className="vx-gallery-lattice-strip" data-gallery-lattice-strip>
              <Button variant="primary" disabled data-gallery-disabled-btn="primary">Disabled Primary</Button>
              <Button variant="secondary" disabled data-gallery-disabled-btn="secondary">Disabled Secondary</Button>
              <Button variant="ghost" disabled data-gallery-disabled-btn="ghost">Disabled Ghost</Button>
              <Button variant="secondary" data-gallery-state-target="button">Hover/Press Button</Button>
              <Button variant="primary" data-gallery-state-target="primary">Primary Action</Button>
            </div>

            <div className="vx-gallery-grid">
              <div className="vx-gallery-select-box" role="listbox" aria-label="State ladder options">
                <div
                  role="option"
                  aria-selected={selectedRow === "opt-1"}
                  className="vx-select__option"
                  tabIndex={0}
                  data-gallery-state-target="select-option"
                  onClick={() => setSelectedRow("opt-1")}
                >
                  <span className="vx-select__value">Select Option 1</span>
                </div>
                <div
                  role="option"
                  aria-selected={selectedRow === "opt-2"}
                  className="vx-select__option"
                  tabIndex={0}
                  onClick={() => setSelectedRow("opt-2")}
                >
                  <span className="vx-select__value">Select Option 2</span>
                </div>
              </div>

              <div className="vx-gallery-menu-surface" role="menu" aria-label="State ladder menu">
                <button type="button" role="menuitem" className="vx-menu__item vx-gallery-menu-item" data-gallery-state-target="menu-item">
                  Menu Item
                </button>
              </div>
            </div>
          </section>
        </main>
      </div>
    </I18nextProvider>
  );
}
