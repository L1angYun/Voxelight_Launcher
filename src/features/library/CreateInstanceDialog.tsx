import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type DragEvent, type FocusEvent, type FormEvent, type KeyboardEvent, type ReactNode, type TransitionEvent } from "react";
import { useTranslation } from "react-i18next";
import { Check, Folder, FolderPlus, PackageOpen, Upload, X } from "lucide-react";
import { ICON } from "../../design/icons";
import { pickLauncherPath } from "../../lib/nativePaths";
import { command, type Config, type Instance, type RemoteVersion, type ResourceProject, type ResourceSource, type VersionManifest } from "../../lib/launcher";
import { useLauncher } from "../../app/controller/LauncherProvider";
import { droppedFileName, useFileDrop } from "../../app/FileDropContext";
import { Badge } from "../../components/ui/Badge";
import { Button, IconButton } from "../../components/ui/Button";
import { ChoiceCard, ChoiceGroup } from "../../components/ui/ChoiceCard";
import { useToast } from "../../components/ui/ToastProvider";
import { Dialog } from "../../components/ui/Dialog";
import { Field } from "../../components/ui/Field";
import { LoadingStatus } from "../../components/ui/LoadingStatus";
import { Notice } from "../../components/ui/Notice";
import { SearchField } from "../../components/ui/SearchField";
import { SectionPanel } from "../../components/ui/SectionPanel";
import { Segmented } from "../../components/ui/Segmented";
import { Select } from "../../components/ui/Select";
import { extractVersionSeries, seriesForVersion, VersionRuler } from "../../components/ui/VersionRuler";
import { LatticeFrame } from "../../visual/lattice/LatticeFrame";
import { LatticePlaceholder } from "../../visual/lattice/LatticePlaceholder";
import { OptifineManualHint } from "./OptifineManualHint";
import type { Loader, LoaderResult, LoaderVersion, ModpackVersion, PackResult } from "./types";
import { formatDate } from "../../i18n/format";
import { catalogVersions, categoryCounts, VERSION_CATEGORIES, VERSION_SORTS, visibleVersions, type VersionCategory, type VersionSort } from "./versionCatalog";
import { gameFolderChoices, sameGameFolderPath } from "../../lib/gameFolders";
import { useMotionTier } from "../../design/useMotionTier";
import "./create-instance.css";

/** The loader choices keep the order of the reference launcher: vanilla first, OptiFine last. */
const LOADERS: readonly Loader[] = ["vanilla", "fabric", "forge", "neoforge", "quilt", "optifine"];

/**
 * The loader version field grows out of a zero-height row. Keyboard focus can
 * land on the field while that row is still opening; the browser then scrolls
 * for the half-open row and leaves the settled field's focus ring under the
 * dialog body's edge. Reveal it again once the row reaches its final height.
 */
function revealLoaderField(event: FocusEvent<HTMLDivElement>) {
  const slot = event.currentTarget;
  const target = event.target;
  if (!(target instanceof HTMLElement) || !target.matches(".vx-select__button")) return;
  const animations = typeof slot.getAnimations === "function" ? slot.getAnimations() : [];
  if (!animations.length) target.scrollIntoView?.({ block: "nearest" });
}

/** Scrolls the loader version field into the right column, never the page. */
function revealLoaderVersion(slot: HTMLElement | null) {
  slot?.querySelector<HTMLElement>(".vx-select__button")?.scrollIntoView?.({ block: "nearest" });
}

function settleLoaderField(event: TransitionEvent<HTMLDivElement>) {
  const slot = event.currentTarget;
  if (event.target !== slot || slot.dataset.expanded !== "true") return;
  revealLoaderVersion(slot);
}

export function CreateInstanceDialog({
  open: isOpen,
  onOpenChange,
  onInstalled,
  initialMode = "version",
  initialPackPath = null,
  project,
  source,
  onImportFromLauncher,
  onDownloads,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onInstalled: (versionId: string, instanceId?: string) => void | Promise<void>;
  initialMode?: "version" | "import";
  initialPackPath?: string | null;
  project?: ResourceProject;
  source?: ResourceSource;
  /** Open the "from another launcher" picker from the Import tab. */
  onImportFromLauncher?: () => void;
  /** Shows the Downloads page, where a started install reports its progress. */
  onDownloads?: () => void;
}) {
  const { t, i18n } = useTranslation();
  const modeId = useId();
  const { tier: motionTier } = useMotionTier();
  const { data, manifest: initialManifest, run, reload, selectInstance, busy, saveConfig } = useLauncher();
  const { notify } = useToast();
  const [creationMode, setMode] = useState<"version" | "import">(initialMode);
  const [droppedPackPath, setDroppedPackPath] = useState<string | null>(initialPackPath);
  const packSource = source ?? "modrinth";
  const projectId = project?.project_id;
  const projectKey = projectId ? `${packSource}:${projectId}` : "";
  const mode = project ? "modpack" : creationMode;
  const projectName = project?.title;
  const [manifest, setManifest] = useState<VersionManifest | undefined>(initialManifest ?? undefined);
  const [category, setCategory] = useState<VersionCategory>("release");
  const [versionQuery, setVersionQuery] = useState("");
  const [versionSort, setVersionSort] = useState<VersionSort>("newest");
  const [gameVersion, setGameVersion] = useState("");
  const [loader, setLoader] = useState<Loader>("vanilla");
  const [loaderVersions, setLoaderVersions] = useState<LoaderVersion[]>([]);
  const [loaderVersion, setLoaderVersion] = useState("");
  const [loaderResponseKey, setLoaderResponseKey] = useState("");
  const [loaderLoading, setLoaderLoading] = useState(false);
  const [instanceName, setInstanceName] = useState(projectName ?? "");
  const [nameEdited, setNameEdited] = useState(false);
  const [curseforgeKey, setCurseforgeKey] = useState("");
  const [packChoice, setPackChoice] = useState<{ key: string; versions: ModpackVersion[]; selected: string }>({ key: "", versions: [], selected: "" });
  const [includeOptional, setIncludeOptional] = useState(false);
  // Where the new instance goes. Only shown when more than one game folder is set up.
  const folders = useMemo(() => gameFolderChoices(data.config), [data.config]);
  const [targetFolder, setTargetFolder] = useState(data.config.gameDirectory);
  const [error, setError] = useState("");
  const [manifestState, setManifestState] = useState<"idle" | "pending" | "ready" | "failed">("idle");
  const [loaderFailure, setLoaderFailure] = useState("");
  const [packState, setPackState] = useState<"idle" | "pending" | "ready" | "failed">("idle");
  const [manifestAttempt, retryManifest] = useState(0);
  const [loaderAttempt, retryLoader] = useState(0);
  const [packAttempt, retryPack] = useState(0);
  const [addingFolder, setAddingFolder] = useState(false);
  const [dragOver, setDragOver] = useState(false);
  // A dialog that was never opened keeps no version rows: Home, Library and Discover
  // each mount one, and a closed dialog then lists nothing.
  const [listed, setListed] = useState(isOpen);
  if (isOpen && !listed) setListed(true);
  const loaderGeneration = useRef(0);
  const packGeneration = useRef(0);
  const manifestGeneration = useRef(0);
  const loaderSlotRef = useRef<HTMLDivElement>(null);
  // A click and a Ctrl+Enter can land in the same frame; start one request only.
  const submitting = useRef(false);
  // The launcher's own list stands in until this dialog's request answers.
  const allVersions = useMemo(() => catalogVersions(manifest ?? initialManifest ?? undefined), [initialManifest, manifest]);
  const shownVersions = useMemo(() => visibleVersions(allVersions, { category, query: versionQuery, sort: versionSort }),
    [allVersions, category, versionQuery, versionSort]);
  // Only a version the list shows is ever requested or installed; a pick the
  // current type or search hides counts as no choice.
  const chosenVersion = shownVersions.some(version => version.id === gameVersion) ? gameVersion : "";
  const filters = useRef({ category, query: versionQuery, sort: versionSort });
  filters.current = { category, query: versionQuery, sort: versionSort };
  const firstShown = (versions: RemoteVersion[]) => visibleVersions(versions, filters.current)[0]?.id ?? "";
  const loaderKey = `${loader}:${chosenVersion}`;
  const requestContext = useRef({ isOpen, mode, loaderKey, projectKey });
  requestContext.current = { isOpen, mode, loaderKey, projectKey };
  // A different project, or the same id from another source, must never expose
  // the last dialog's install choice - including the render before its opening
  // effect has reset the request.
  const packVersions = packChoice.key === projectKey ? packChoice.versions : [];
  const packVersion = packChoice.key === projectKey ? packChoice.selected : "";
  const numericPackVersion = /^[1-9]\d*$/.test(packVersion) ? Number(packVersion) : 0;
  const validPackVersion = packSource === "curseforge"
    ? numericPackVersion > 0 && numericPackVersion <= 0xffff_ffff
    : Boolean(packVersion);
  const versionCounts = useMemo(() => categoryCounts(allVersions, versionQuery), [allVersions, versionQuery]);
  const installedIds = useMemo(() => new Set(data.installedVersions.filter(version => version.installed).map(version => version.id)),
    [data.installedVersions]);
  const searching = versionQuery.trim() !== "";
  const manifestChoices = allVersions.length > 0;
  const names: Record<Loader, string> = { vanilla: t("library:vanilla"), fabric: "Fabric", quilt: "Quilt", forge: "Forge", neoforge: "NeoForge", optifine: "OptiFine" };
  const loaderReady = loaderResponseKey === loaderKey && !loaderLoading && loaderFailure !== loaderKey;
  // Keep the mounted control's previous text during its collapse; it remains inert and cannot submit.
  const displayLoaderChoice = loaderReady || loader === "vanilla";
  // OptiFine is only imported from a JAR, never installed from a list.
  const validSelection = Boolean(chosenVersion && (loader === "vanilla" || loader !== "optifine" && loaderReady && loaderVersion));
  const noManifestVersions = manifestState === "ready" && !manifestChoices;
  const noPackVersions = packState === "ready" && packVersions.length === 0;
  const retry = (handler: () => void) => <Button type="button" size="sm" variant="ghost" onClick={handler}>{t("common:actions.retry")}</Button>;
  const manifestFailure = manifestState === "failed" || noManifestVersions ? <Notice
    tone={manifestState === "failed" ? "danger" : "info"}
    live={manifestState === "failed" ? "alert" : "off"}
    actions={retry(() => retryManifest(value => value + 1))}
  >{t(manifestState === "failed" ? "library:createMetadata.failedGame" : "library:createMetadata.emptyGame")}</Notice> : null;
  // The chosen version is always one of those shown, so a search never installs a hidden one.
  const chooseCategory = (next: VersionCategory) => {
    if (next === category) return;
    setCategory(next);
    setGameVersion(visibleVersions(allVersions, { category: next, query: versionQuery, sort: versionSort })[0]?.id ?? "");
  };
  const searchVersions = (next: string) => {
    setVersionQuery(next);
    const shown = visibleVersions(allVersions, { category, query: next, sort: versionSort });
    // Typing a whole id picks that version, even when a longer id that contains it is listed first.
    const exact = shown.find(version => version.id.toLowerCase() === next.trim().toLowerCase());
    if (exact) setGameVersion(exact.id);
    else if (!shown.some(version => version.id === gameVersion)) setGameVersion(shown[0]?.id ?? "");
  };
  // Built once per list change: the launcher re-renders this dialog for every log
  // line and progress event, and those renders must not rebuild hundreds of rows.
  const versionRows = useMemo<VersionListOption[]>(() => !listed ? [] : shownVersions.map((version) => ({
    id: version.id,
    date: version.releaseTime ? formatDate(version.releaseTime, i18n.language) : "",
    dateTime: version.releaseTime,
    // The type filter already names releases, snapshots and April Fools; only
    // Beta and Alpha share a filter, so only they carry a type badge.
    badges: [
      ...(version.type === "old_beta" ? [{ label: t("library:oldBeta") }] : version.type === "old_alpha" ? [{ label: t("library:oldAlpha") }] : []),
      ...(installedIds.has(version.id) ? [{ label: t("library:versionInstalled"), tone: "success" as const }] : []),
    ],
  })), [i18n.language, installedIds, listed, shownVersions, t]);
  const versionSeries = useMemo(
    () => (category === "release" && !searching && listed ? extractVersionSeries(shownVersions.map((v) => v.id)) : []),
    [category, listed, searching, shownVersions],
  );
  const categoryLabel = (value: VersionCategory) => {
    const label = t(`library:versionCategory.${value}`);
    return searching
      ? /^(?:zh|ja)/i.test(i18n.language) ? `${label}（${versionCounts[value]}）` : `${label} (${versionCounts[value]})`
      : label;
  };
  const panelId = `${modeId}-panel`;
  const formId = `${modeId}-create-${mode === "modpack" ? "modpack" : mode}-form`;
  const versionLabelId = `${modeId}-create-game-version-label`;
  const listId = `${modeId}-create-game-version`;
  const nameId = `${modeId}-create-instance-name`;

  useEffect(() => {
    if (!isOpen) return;
    setMode(initialPackPath ? "import" : initialMode);
    setDroppedPackPath(initialPackPath ?? null);
    setInstanceName(projectName ?? "");
    setNameEdited(false);
    setTargetFolder(data.config.gameDirectory);
    setError("");
    // A reopened dialog starts without the last search; the type and order stay.
    setVersionQuery("");
    filters.current = { ...filters.current, query: "" };
    setGameVersion(current => current || firstShown(catalogVersions(manifest ?? initialManifest ?? undefined)));
  }, [initialMode, initialPackPath, isOpen, projectName]);

  // Switching to the pack importer drops a name that was only suggested for a
  // version and loader; a name the user typed is theirs to keep.
  useEffect(() => {
    if (mode === "import" && !nameEdited) setInstanceName("");
  }, [mode, nameEdited]);

  // The default folder name follows the version and loader until the user edits it.
  useEffect(() => {
    if (!isOpen || mode !== "version" || nameEdited || !chosenVersion) return;
    let current = true;
    void command<string>("suggest_instance_name", { gameVersion: chosenVersion, loader })
      .then((name) => {
        if (current && typeof name === "string" && name.trim()) setInstanceName(name);
      })
      .catch(() => {
        if (!current) return;
        const label = loader === "vanilla" ? "" : names[loader];
        setInstanceName((value) => (nameEdited ? value : label ? `${chosenVersion}-${label}` : chosenVersion));
      });
    return () => { current = false; };
  }, [chosenVersion, isOpen, loader, mode, nameEdited]);

  useFileDrop((dropped) => {
    const candidate = dropped.modpacks[0] ?? (dropped.zips.length === 1 ? dropped.zips[0] : undefined);
    if (!candidate) return false;
    setMode("import");
    setDroppedPackPath(candidate);
    setError("");
    return true;
  }, { priority: 30, enabled: isOpen && !project, hintKey: "shell:drop.hintModpack" });

  useEffect(() => {
    const request = ++manifestGeneration.current;
    if (!isOpen || mode !== "version") return;
    const current = () => request === manifestGeneration.current && requestContext.current.isOpen && requestContext.current.mode === "version";
    setManifestState("pending");
    void command<VersionManifest>("list_versions").then(value => {
      if (!current()) return;
      setManifest(value);
      setGameVersion(selected => selected || firstShown(catalogVersions(value)));
      setManifestState("ready");
    }).catch(() => { if (current()) setManifestState("failed"); });
    return () => { ++manifestGeneration.current; };
  }, [isOpen, manifestAttempt, mode]);

  useEffect(() => {
    const request = ++packGeneration.current;
    if (!isOpen || !projectId || mode !== "modpack") return;
    const key = `${packSource}:${projectId}`;
    const current = () => request === packGeneration.current && requestContext.current.isOpen
      && requestContext.current.projectKey === key && requestContext.current.mode === "modpack";
    setPackState("pending");
    setPackChoice({ key, versions: [], selected: "" });
    const load = packSource === "curseforge"
      ? command<ModpackVersion[]>("list_curseforge_modpack_versions", { projectId })
      : command<ModpackVersion[]>("list_modpack_versions", { projectId });
    void load.then(versions => {
      if (!current()) return;
      setPackChoice({ key, versions, selected: versions[0]?.id ?? "" });
      setPackState("ready");
    }).catch(() => { if (current()) setPackState("failed"); });
    return () => { ++packGeneration.current; };
  }, [isOpen, mode, packAttempt, packSource, projectId]);

  useEffect(() => {
    const request = ++loaderGeneration.current;
    if (!isOpen || mode !== "version" || loader === "vanilla" || loader === "optifine" || !chosenVersion) return;
    const current = () => request === loaderGeneration.current && requestContext.current.isOpen
      && requestContext.current.mode === "version" && requestContext.current.loaderKey === loaderKey;
    setLoaderFailure("");
    setLoaderLoading(true);
    setLoaderVersions([]);
    setLoaderVersion("");
    void command<LoaderVersion[]>("list_loader_versions", { loader, gameVersion: chosenVersion }).then(versions => {
      if (!current()) return;
      setLoaderVersions(versions);
      setLoaderVersion((versions.find((version) => version.recommended) ?? versions.find((version) => version.stable) ?? versions[0])?.id ?? "");
    }).catch(() => { if (current()) setLoaderFailure(loaderKey); })
      .finally(() => {
        if (current()) {
          setLoaderResponseKey(loaderKey);
          setLoaderLoading(false);
        }
      });
    return () => { ++loaderGeneration.current; };
  }, [chosenVersion, isOpen, loader, loaderAttempt, loaderKey, mode]);

  // Reveal the loader version field when the row opens without a transition
  // (Lite, reduced motion, high contrast). The full tier settles it from the
  // slot's transitionend instead.
  useEffect(() => {
    if (!isOpen || loader === "vanilla" || motionTier === "full") return;
    revealLoaderVersion(loaderSlotRef.current);
  }, [isOpen, loader, motionTier]);

  /** The one background hand-over every accepted request uses. */
  function continueInBackground(name: string) {
    onOpenChange(false);
    notify({
      id: "instance-install-started",
      kind: "info",
      message: t("library:installStarted", { name }),
      action: onDownloads ? { label: t("discover:installTarget.downloads"), onClick: onDownloads } : undefined,
    });
  }

  /** Installs go into the active game folder, so a different target becomes active first. */
  async function enterTargetFolder() {
    if (!targetFolder || sameGameFolderPath(targetFolder, data.config.gameDirectory)) return;
    await command<Config>("set_active_game_folder", { path: targetFolder });
    await reload();
  }

  async function installNow() {
    if (!isOpen || busy || !validSelection || submitting.current) return;
    submitting.current = true;
    try {
      await run("instance.install", async () => {
        await enterTargetFolder();
        continueInBackground(instanceName.trim() || chosenVersion);
        const instance = await command<Instance>("create_game_instance", {
          name: instanceName.trim() || undefined,
          gameVersion: chosenVersion,
          loader,
          loaderVersion,
        });
        await reload();
        selectInstance(instance.id);
        await onInstalled(instance.versionId, instance.id);
      });
    } finally {
      submitting.current = false;
    }
  }

  async function importOptifineJar() {
    if (busy || submitting.current) return;
    setError("");
    submitting.current = true;
    try {
      await run("instance.install", async () => {
        const path = await pickLauncherPath("optifineInstaller");
        if (!path) return;
        await enterTargetFolder();
        continueInBackground(instanceName.trim() || "OptiFine");
        const installed = await command<LoaderResult>("install_optifine_installer", {
          path,
          expectedGameVersion: chosenVersion || undefined,
        });
        // The installer writes a shared loader profile. Promote it into the
        // standard named instance folder so it behaves like every other instance.
        const instance = await command<Instance>("create_instance_from_version", {
          name: instanceName.trim() || undefined,
          versionId: installed.versionId,
        });
        await reload();
        selectInstance(instance.id);
        await onInstalled(installed.versionId, instance.id);
      });
    } finally {
      submitting.current = false;
    }
  }

  async function importPack(useDropped = false) {
    if (!isOpen || busy || submitting.current) return;
    setError("");
    submitting.current = true;
    try {
      await run("instance.import", async () => {
        const preselected = useDropped ? droppedPackPath : null;
        const path = preselected ?? (await pickLauncherPath("packRead"));
        if (!path) return;
        if (preselected) setDroppedPackPath(null);
        if (project && packSource === "curseforge" && !/\.zip$/i.test(path)) { setError(t("discover:curseforgeZipRequired")); return; }
        await enterTargetFolder();
        continueInBackground(instanceName.trim() || path.split(/[\\/]/).pop() || path);
        const result = await command<PackResult>("import_modpack", {
          path,
          name: instanceName.trim() || undefined,
          // From Discover's modpack dialog the key field is not shown: the saved
          // or built-in key is used, never one typed earlier in another mode.
          curseforgeApiKey: project ? undefined : curseforgeKey.trim() || undefined,
          includeOptional,
        });
        await onInstalled(result.instance.versionId, result.instance.id);
      });
    } finally {
      submitting.current = false;
    }
  }

  async function installModpackNow() {
    if (!isOpen || busy || submitting.current || !project || packState !== "ready" || !validPackVersion || !instanceName.trim()) return;
    const name = instanceName.trim();
    submitting.current = true;
    try {
      await run("instance.modpack", async () => {
        await enterTargetFolder();
        continueInBackground(name);
        let result: PackResult;
        if (packSource === "curseforge") {
          result = await command<PackResult>("install_curseforge_modpack", {
            projectId: project.project_id,
            fileId: Number(packVersion),
            name,
            includeOptional,
          });
        } else {
          result = await command<PackResult>("install_modrinth_modpack", {
            projectId: project.project_id,
            modpackVersionId: packVersion,
            name,
            includeOptional,
          });
        }
        await onInstalled(result.instance.versionId, result.instance.id);
      });
    } finally {
      submitting.current = false;
    }
  }

  async function choosePackFile() {
    setError("");
    try {
      const path = await pickLauncherPath("packRead");
      if (!path) return;
      setMode("import");
      setDroppedPackPath(path);
    } catch {
      setError(t("common:errors.internalUnexpected"));
    }
  }

  async function addGameFolder() {
    if (addingFolder || busy) return;
    setAddingFolder(true);
    try {
      const path = await pickLauncherPath("gameDirectory");
      if (!path) return;
      await run("folder.add", async () => {
        const current = data.config.gameFolders.length
          ? data.config.gameFolders
          : [{ path: data.config.gameDirectory, label: "", active: true }];
        if (!current.some((folder) => sameGameFolderPath(folder.path, path))) {
          await saveConfig(
            { ...data.config, gameFolders: [...current, { path, label: "", active: false }] },
            { preserveAppearance: true },
          );
        }
        await reload();
        setTargetFolder(path);
      });
    } finally {
      setAddingFolder(false);
    }
  }

  function submitCurrent() {
    if (!isOpen || busy) return;
    if (mode === "version") {
      if (validSelection) void installNow();
    } else if (mode === "import") {
      void importPack(Boolean(droppedPackPath));
    } else if (project && packState === "ready" && validPackVersion && instanceName.trim()) {
      void installModpackNow();
    }
  }

  function formKeyDown(event: KeyboardEvent<HTMLFormElement | HTMLDivElement>) {
    if (event.key !== "Enter" || event.nativeEvent.isComposing) return;
    if (event.ctrlKey || event.metaKey) {
      event.preventDefault();
      submitCurrent();
      return;
    }
    const target = event.target as HTMLElement;
    // A button owns its Enter: choices, tabs and the footer actions keep working.
    if (target.closest("button, a, textarea, summary")) return;
    // Enter in a text field, a Select or the version listbox never submits.
    event.preventDefault();
  }

  function submitVersion(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    void installNow();
  }

  function submitImport(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    void importPack(Boolean(droppedPackPath));
  }

  function submitModpack(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    void installModpackNow();
  }

  const folderChoices = folders.length ? folders : [{ path: data.config.gameDirectory, label: data.config.gameDirectory }];
  const currentFolder = folderChoices.find((folder) => sameGameFolderPath(folder.path, data.config.gameDirectory));
  const targetFolderChoice = folderChoices.find((folder) => sameGameFolderPath(folder.path, targetFolder)) ?? folderChoices[0];
  const folderChanges = targetFolder && !sameGameFolderPath(targetFolder, data.config.gameDirectory);
  const loaderHint = loader === "vanilla"
    ? t("library:createVanillaHint")
    : loaderLoading
      ? t("library:createLoaderPending")
      : loader === "optifine"
        ? t("library:createLoaderHint")
        : loaderFailure === loaderKey
          ? t("library:createMetadata.failedLoader", { loader: names[loader] })
          : t("library:createLoaderHint");
  const selectedPack = packVersions.find((version) => version.id === packVersion);
  const packFile = droppedPackPath ? droppedFileName(droppedPackPath) : "";
  const title = mode === "modpack" ? t("library:installModpack") : mode === "import" ? t("library:importPack") : t("library:createInstance");
  const description = mode === "import" ? t("library:importDescription") : t("library:createDescription");
  const packInstallDisabled = Boolean(busy) || packState !== "ready" || !validPackVersion || !instanceName.trim();
  const versionPrimary = <Button variant="primary" type="submit" form={formId} data-create-primary="version"
    disabled={Boolean(busy) || !validSelection}
    onClick={(event) => { event.preventDefault(); void installNow(); }}>{t("library:installPrepare")}</Button>;
  const importPrimary = <Button variant="primary" type="submit" form={formId} data-create-primary="import"
    disabled={Boolean(busy)}
    onClick={(event) => { event.preventDefault(); void importPack(Boolean(droppedPackPath)); }}>{t("library:importPack")}</Button>;
  const modpackPrimary = <Button variant="primary" type="submit" form={formId} data-create-primary="modpack"
    disabled={packInstallDisabled}
    onClick={(event) => { event.preventDefault(); void installModpackNow(); }}>{t("library:installModpack")}</Button>;
  const footerSummary = mode === "version" ? (
    <>
      <span>{chosenVersion || t("library:selectVersion")}</span>
      <span>{loader === "vanilla" ? names.vanilla : `${names[loader]}${loaderVersion ? ` ${loaderVersion}` : ""}`}</span>
      {folderChanges ? <span className="vx-create-footer__switch">{t("library:createFolderSwitches", { name: targetFolderChoice.label })}</span> : null}
    </>
  ) : mode === "import" ? (
    <>
      <span>{packFile || t("library:createChooseFile")}</span>
      {folderChanges ? <span>{t("library:createFolderSwitches", { name: targetFolderChoice.label })}</span> : null}
    </>
  ) : (
    <>
      <span>{projectName}</span>
      <span>{selectedPack ? `${selectedPack.name || selectedPack.versionNumber}` : ""}</span>
      {folderChanges ? <span>{t("library:createFolderSwitches", { name: targetFolderChoice.label })}</span> : null}
    </>
  );

  const folderBlock = (
    <fieldset className="vx-create-folder-group">
      <legend>{t("library:installFolder")}</legend>
      {folderChoices.length > 1 ? (
        <>
          <div className="vx-create-folder-list">
            <ChoiceGroup label={t("library:installFolder")} orientation="vertical"
              value={targetFolder} onChange={(value) => setTargetFolder(value)}>
              {folderChoices.map((folder) => (
                <ChoiceCard key={folder.path} value={folder.path} title={folder.label}
                  description={folder.label === folder.path ? undefined : folder.path}
                  badge={sameGameFolderPath(folder.path, data.config.gameDirectory)
                    ? <Badge>{t("library:current")}</Badge> : undefined}
                  className="vx-create-folder-choice" />
              ))}
            </ChoiceGroup>
          </div>
          <Button variant="ghost" size="sm" icon={<FolderPlus size={ICON.sm} />} loading={addingFolder}
            onClick={() => void addGameFolder()}>{t("library:import.addFolder")}</Button>
        </>
      ) : (
        <div className="vx-create-folder-row" data-current="true">
          <span className="vx-create-folder-row__icon" aria-hidden="true"><Folder size={ICON.lg} /></span>
          <span className="vx-create-folder-row__body">
            <strong title={currentFolder?.label}>{currentFolder?.label || t("library:gameFolder")}</strong>
            {currentFolder?.path && currentFolder.path !== currentFolder.label
              ? <small title={currentFolder.path}>{currentFolder.path}</small> : null}
          </span>
          <Badge>{t("library:current")}</Badge>
        </div>
      )}
    </fieldset>
  );

  const summary = mode === "version" ? (
    <div className="vx-create-summary vx-well">
      <dl>
        <div><dt>{t("library:version")}</dt><dd data-summary="version" title={chosenVersion}>{chosenVersion || t("library:selectVersion")}</dd></div>
        <div><dt>{t("library:loader")}</dt><dd data-summary="loader">{loader === "vanilla" ? names.vanilla : `${names[loader]}${loaderVersion ? ` ${loaderVersion}` : ""}`}</dd></div>
        <div><dt>{t("library:gameFolder")}</dt><dd data-summary="folder" title={targetFolderChoice.path}>{targetFolderChoice.label}</dd></div>
      </dl>
    </div>
  ) : mode === "import" ? (
    <div className="vx-create-summary vx-well">
      <dl>
        <div><dt>{t("library:importMode")}</dt><dd data-summary="file" title={packFile}>{packFile || t("library:createChooseFile")}</dd></div>
        <div><dt>{t("library:gameFolder")}</dt><dd data-summary="folder" title={targetFolderChoice.path}>{targetFolderChoice.label}</dd></div>
        <div><dt>{t("library:createStatus")}</dt><dd data-summary="status">{droppedPackPath ? t("library:createFileReady") : t("library:createChooseFile")}</dd></div>
      </dl>
    </div>
  ) : (
    <div className="vx-create-summary vx-well">
      <dl>
        <div><dt>{t("library:instanceName")}</dt><dd data-summary="name" title={projectName}>{projectName}</dd></div>
        <div><dt>{t("library:version")}</dt><dd data-summary="version">{selectedPack?.gameVersions.join(", ") || "—"}</dd></div>
        <div><dt>{t("library:loader")}</dt><dd data-summary="loader">{selectedPack?.loaders.join(", ") || "—"}</dd></div>
        <div><dt>{t("library:gameFolder")}</dt><dd data-summary="folder" title={targetFolderChoice.path}>{targetFolderChoice.label}</dd></div>
      </dl>
    </div>
  );

  const versionRight = (
    <>
      <Segmented className="vx-create-categories" semantic="toggle" label={t("library:channel")}
        value={category} onChange={chooseCategory}
        options={VERSION_CATEGORIES.map((value) => ({ value, label: categoryLabel(value) }))} />
      <div className="vx-create-version-tools">
        <SearchField id={`${modeId}-create-version-search`} label={t("library:versionSearch")}
          placeholder={t("library:versionSearchPlaceholder")} value={versionQuery}
          onChange={(value) => searchVersions(value)} registerCtrlF={false} />
        <Select id={`${modeId}-create-version-sort`} className="vx-create-sort" compact aria-label={t("library:versionSort")}
          value={versionSort} onChange={(value) => setVersionSort(value as VersionSort)}
          options={VERSION_SORTS.map((value) => ({ value, label: t(`library:versionSorts.${value}`) }))} />
      </div>
      <VersionRuler label={t("library:versionRulerLabel")} series={versionSeries}
        activeSeries={seriesForVersion(chosenVersion)} onSelect={(item) => setGameVersion(item.firstId)} />
      <div className="vx-field vx-create-version-field">
        {/* A label's for cannot point at a list: the list names itself by this label's id,
            and a click on the label focuses the list as it would a control. */}
        <label id={versionLabelId} onClick={() => document.getElementById(listId)?.focus()}>{t("library:version")}</label>
        <VersionList id={listId} labelledBy={versionLabelId} open={isOpen} autoFocus value={chosenVersion}
          onChange={setGameVersion} options={versionRows}
          status={!listed ? null : manifestState === "pending" && !manifestChoices ? <>
            <LatticePlaceholder className="vx-create-version-skeleton" active rows={6} variant="row" />
            <LoadingStatus active visuallyHidden>{t("library:createMetadata.loadingGame")}</LoadingStatus>
          </> : manifestFailure && !manifestChoices ? manifestFailure
            : manifestState !== "idle" ? <p className="vx-muted" role="status">{t("library:versionNoMatch")}</p> : null} />
      </div>
      {/* A failed refresh keeps the launcher's own list usable and says so below it. */}
      {manifestFailure && manifestChoices ? manifestFailure : null}
      <fieldset className="vx-create-loader-group">
        <legend>{t("library:loader")}</legend>
        <ChoiceGroup className="vx-create-loader-choices" label={t("library:loader")} orientation="horizontal"
          value={loader} onChange={(value) => setLoader(value as Loader)}>
          {LOADERS.map((value) => (
            <ChoiceCard key={value} value={value} title={names[value]} className="vx-create-loader-choice" />
          ))}
        </ChoiceGroup>
        <p className="vx-create-loader-hint">{loaderHint}</p>
        <div ref={loaderSlotRef} className="vx-create-loader-slot" data-expanded={loader !== "vanilla"}
          data-static={motionTier !== "full" || undefined}
          onFocusCapture={revealLoaderField} onTransitionEnd={settleLoaderField}
          inert={loader === "vanilla" || !isOpen || undefined} aria-hidden={loader === "vanilla" || !isOpen || undefined}>
          <div className="vx-create-loader-slot__content">
            {loader === "optifine" ? <div className="vx-create-loader-note">
              <OptifineManualHint />
              <div className="vx-action-row">
                <Button type="button" size="sm" variant="secondary" disabled={Boolean(busy)}
                  onClick={() => void importOptifineJar()}>{t("library:optifineImportJar")}</Button>
              </div>
            </div> : <>
              <Field label={t("library:loaderVersion")} htmlFor={`${modeId}-create-loader-version`}>
                <Select id={`${modeId}-create-loader-version`} compact aria-label={t("library:loaderVersion")}
                  value={displayLoaderChoice ? loaderVersion : ""} onChange={setLoaderVersion}
                  disabled={!isOpen || loader === "vanilla" || !loaderReady || !loaderVersions.length} required
                  options={[
                    { value: "", label: displayLoaderChoice ? t("library:noLoaderVersions") : "\u00a0" },
                    ...(displayLoaderChoice ? loaderVersions.map((version) => ({
                      value: version.id,
                      label: `${version.id}${version.recommended ? ` / ${t("library:recommended")}` : ""}`,
                    })) : []),
                  ]} />
              </Field>
              <LoadingStatus active={loader !== "vanilla" && loaderLoading} className="vx-create-loader-status">
                {t("common:status.loading")}
              </LoadingStatus>
              {loader !== "vanilla" && (loaderFailure === loaderKey || loaderReady && !loaderVersions.length)
                ? <div className="vx-action-row">
                  {loaderFailure === loaderKey
                    ? <span role="alert">{t("library:createMetadata.failedLoader", { loader: names[loader] })}</span>
                    : null}
                  {retry(() => retryLoader(value => value + 1))}
                </div> : null}
            </>}
          </div>
        </div>
      </fieldset>
    </>
  );

  const importRight = (
    <>
      <div className="vx-create-drop vx-well" data-active={dragOver || undefined} data-visual-owner="lattice"
        onDragOver={(event: DragEvent<HTMLDivElement>) => { event.preventDefault(); setDragOver(true); }}
        onDragLeave={() => setDragOver(false)}
        onDrop={(event: DragEvent<HTMLDivElement>) => {
          event.preventDefault();
          setDragOver(false);
          const file = event.dataTransfer.files[0] as (File & { path?: string }) | undefined;
          const path = file?.path ?? file?.name;
          if (path) { setDroppedPackPath(path); setError(""); }
        }}>
        <LatticeFrame hovered={dragOver} signature="create-drop" />
        <span className="vx-create-drop__glyph" aria-hidden="true"><Upload size={ICON.lg} /></span>
        <p>{t("library:createDropHere")}</p>
        <Button variant="secondary" size="sm"
          data-dialog-autofocus={!droppedPackPath ? "true" : undefined}
          onClick={() => void choosePackFile()}>{t("library:createChooseFile")}</Button>
      </div>
      {droppedPackPath ? (
        <div className="vx-create-file" role="status">
          <span className="vx-create-file__glyph" aria-hidden="true"><PackageOpen size={ICON.md} /></span>
          <span className="vx-create-file__body">
            <strong title={packFile}>{packFile}</strong>
            <small>{t("library:droppedPackReady", { name: packFile })}</small>
          </span>
          <IconButton size="sm" label={t("common:actions.remove")} icon={<X size={ICON.sm} />}
            onClick={() => setDroppedPackPath(null)} />
        </div>
      ) : null}
      <label className="vx-check-row">
        <input type="checkbox" checked={includeOptional} onChange={(event) => setIncludeOptional(event.target.checked)} />
        {t("library:includeOptional")}
      </label>
      <p className="vx-create-note">{t("library:importHint")}</p>
      <details className="vx-create-advanced">
        <summary>{t("library:createAdvanced")}</summary>
        <Field label={t("library:curseforgeKeyOptional")} htmlFor={`${modeId}-create-curseforge-key`}>
          <input id={`${modeId}-create-curseforge-key`} type="password" autoComplete="off"
            value={curseforgeKey} onChange={(event) => setCurseforgeKey(event.target.value)} />
        </Field>
        {onImportFromLauncher ? (
          <div className="vx-action-row">
            <Button type="button" variant="ghost" size="sm" onClick={onImportFromLauncher}>
              {t("library:launcherSources.fromAnotherLauncher")}
            </Button>
          </div>
        ) : null}
      </details>
    </>
  );

  const modpackRight = project ? (
    <>
      <header className="vx-create-project">
        <span className="vx-create-project__icon" aria-hidden="true">
          {project.icon_url
            ? <img src={project.icon_url} alt="" />
            : <PackageOpen size={ICON.lg} />}
        </span>
        <div>
          <h3>{project.title}</h3>
          <p>{project.author}</p>
        </div>
      </header>
      <Field label={t("library:modpackVersion")} htmlFor={`${modeId}-create-pack-version`}>
        <Select id={`${modeId}-create-pack-version`} compact aria-label={t("library:modpackVersion")}
          value={packVersion} disabled={!isOpen || packState !== "ready" || noPackVersions}
          onChange={(selected) => setPackChoice((current) => current.key === projectKey && current.versions.some((version) => version.id === selected)
            ? { ...current, selected } : current)} required
          options={packVersions.map((version) => ({
            value: version.id,
            label: `${version.name || version.versionNumber} / ${version.gameVersions.join(", ")}`,
          }))} />
      </Field>
      {packSource === "curseforge" ? <p className="vx-create-note">{t("library:curseforgePackHint")}</p> : null}
      {packState === "pending" ? <>
        <LatticePlaceholder active rows={6} variant="row" className="vx-create-pack-skeleton" />
        <LoadingStatus active visuallyHidden>{t("library:createMetadata.loadingPack")}</LoadingStatus>
      </> : null}
      {packState === "failed" || noPackVersions ? (
        <Notice tone={packState === "failed" ? "danger" : "info"}
          live={packState === "failed" ? "alert" : "off"}
          actions={retry(() => retryPack(value => value + 1))}>
          {t(packState === "failed" ? "library:createMetadata.failedPack" : "library:createMetadata.emptyPack")}
        </Notice>
      ) : null}
      <label className="vx-check-row">
        <input type="checkbox" checked={includeOptional} onChange={(event) => setIncludeOptional(event.target.checked)} />
        {t("library:includeOptional")}
      </label>
      <p className="vx-create-note">{t("library:createModpackNote")}</p>
    </>
  ) : null;

  return (
    <Dialog
      open={isOpen}
      onOpenChange={onOpenChange}
      title={title}
      error={error || undefined}
      description={description}
      closeLabel={t("common:actions.close")}
      className="vx-create-dialog"
      footer={<div className="vx-create-footer" onKeyDown={formKeyDown}>
        <div className="vx-create-footer__summary" aria-live="off">{footerSummary}</div>
        <div className="vx-create-footer__actions">
          <Button variant="ghost" onClick={() => onOpenChange(false)}>{t("common:actions.cancel")}</Button>
          {mode === "version" ? versionPrimary : mode === "import" ? importPrimary : (
            <>
              {project && packSource === "curseforge"
                ? <Button variant="secondary" disabled={Boolean(busy)} onClick={() => void importPack()}>
                  {t("discover:importCurseforgeZip")}
                </Button> : null}
              {modpackPrimary}
            </>
          )}
        </div>
      </div>}
    >
      <form id={formId} className="vx-create-form" data-mode={mode}
        onSubmit={mode === "version" ? submitVersion : mode === "import" ? submitImport : submitModpack}
        onKeyDown={formKeyDown}>
        <div className="vx-create-columns">
          <div className="vx-create-column vx-create-column--left">
            {!projectName ? <Segmented className="vx-create-modes" semantic="tabs" fill
              label={t("library:createModes")} value={creationMode} onChange={setMode}
              idPrefix={`${modeId}-mode`} panelId={panelId}
              options={[{ value: "version", label: t("library:versionMode") }, { value: "import", label: t("library:importMode") }]} /> : null}
            {folderBlock}
            <Field label={t("library:instanceNameOptional")} htmlFor={nameId}
              description={mode === "version" ? t("library:createNameHint") : undefined}>
              <input id={nameId} maxLength={mode === "version" ? 64 : 80} value={instanceName}
                onChange={(event) => { setNameEdited(true); setInstanceName(event.target.value); }}
                placeholder={t("library:instanceNamePlaceholder")} />
            </Field>
            <SectionPanel selectionKey={mode} className="vx-create-summary-panel">{summary}</SectionPanel>
          </div>
          <SectionPanel key={`${mode}-panel`} id={panelId} selectionKey={mode}
            className="vx-create-column vx-create-column--right"
            role={!projectName ? "tabpanel" : undefined}
            aria-labelledby={!projectName ? `${modeId}-mode-${creationMode}` : undefined}>
            {mode === "version" ? versionRight : mode === "import" ? importRight : modpackRight}
          </SectionPanel>
        </div>
      </form>
    </Dialog>
  );
}

export interface VersionListOption {
  id: string;
  /** Localized release date; empty when the source has none. */
  date: string;
  dateTime: string;
  badges: { label: string; tone?: "success" }[];
}

/** Rows a Page Up or Page Down moves through. */
const VERSION_PAGE = 5;

/** Scrolls the list just far enough to show its picked row. */
function revealPick(list: HTMLUListElement | null) {
  const row = list?.querySelector<HTMLElement>('[role="option"][aria-selected="true"]');
  if (!list || !row) return;
  if (row.offsetTop < list.scrollTop) list.scrollTop = row.offsetTop;
  else if (row.offsetTop + row.offsetHeight > list.scrollTop + list.clientHeight) list.scrollTop = row.offsetTop + row.offsetHeight - list.clientHeight;
}

/**
 * Every version the filters show, as one scrollable single-choice list: the
 * pick is visible without opening a menu, and the arrow keys move it.
 */
export function VersionList({ id, labelledBy, open, autoFocus = false, value, onChange, options, status }: {
  id: string;
  /** The id of the visible label that names the list. */
  labelledBy: string;
  /** Whether the surrounding dialog is open. */
  open: boolean;
  /** Takes the dialog's initial focus, as the version list does in the reference launcher. */
  autoFocus?: boolean;
  value: string;
  onChange: (value: string) => void;
  options: readonly VersionListOption[];
  /** Shown in place of the rows while there are none: loading, failure or no match. */
  status?: ReactNode;
}) {
  const listRef = useRef<HTMLUListElement>(null);
  const selectedIndex = options.findIndex((option) => option.id === value);
  const optionIds = useMemo(() => options.map((option) => option.id).join("\n"), [options]);

  // Keep the pick in view when the keyboard, a filter or the sort moves it. Only
  // a new pick or other rows move the list: any other render (a log line, a
  // download's progress) leaves it where the user scrolled.
  useLayoutEffect(() => revealPick(listRef.current), [optionIds, value]);

  // A closed dialog lays the list out at no height, and the dialog only opens in
  // its own effect, after this one: reveal the pick in the first opened frame.
  useEffect(() => {
    if (!open) return;
    const frame = requestAnimationFrame(() => revealPick(listRef.current));
    return () => cancelAnimationFrame(frame);
  }, [open]);

  function move(event: KeyboardEvent<HTMLUListElement>) {
    const last = options.length - 1;
    const from = Math.max(0, selectedIndex);
    const next = event.key === "ArrowDown" ? (selectedIndex < 0 ? 0 : Math.min(last, from + 1))
      : event.key === "ArrowUp" ? Math.max(0, from - 1)
      : event.key === "Home" ? 0
      : event.key === "End" ? last
      : event.key === "PageDown" ? Math.min(last, from + VERSION_PAGE)
      : event.key === "PageUp" ? Math.max(0, from - VERSION_PAGE)
      : undefined;
    if (next === undefined || last < 0) return;
    event.preventDefault();
    onChange(options[next].id);
  }

  return (
    <div className="vx-create-version-well" data-empty={options.length ? undefined : "true"}>
      {options.length ? (
        <ul ref={listRef} id={id} role="listbox" aria-labelledby={labelledBy} tabIndex={0} className="vx-create-version-list"
          data-dialog-autofocus={autoFocus ? "true" : undefined}
          aria-activedescendant={selectedIndex >= 0 ? `${id}-option-${selectedIndex}` : undefined} onKeyDown={move}>
          {options.map((option, index) => {
            const selected = index === selectedIndex;
            return (
              <li key={option.id} id={`${id}-option-${index}`} role="option" aria-selected={selected} data-value={option.id}
                className="vx-create-version-option" onClick={() => onChange(option.id)}>
                <span className="vx-create-version-option__name">
                  <span className="vx-create-version-option__id" title={option.id}>{option.id}</span>
                  {option.badges.map((badge) => (
                    <span key={badge.label} className="vx-create-version-option__badge" data-tone={badge.tone}>{badge.label}</span>
                  ))}
                </span>
                {option.date ? <time className="vx-create-version-option__date" dateTime={option.dateTime}>{option.date}</time> : <span />}
                {selected ? <Check size={ICON.md} data-selected-mark aria-hidden="true" /> : <span aria-hidden="true" />}
              </li>
            );
          })}
        </ul>
      ) : <div className="vx-create-version-status">{status}</div>}
    </div>
  );
}
