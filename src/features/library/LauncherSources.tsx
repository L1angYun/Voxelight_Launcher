import { useCallback, useEffect, useId, useRef, useState, type RefObject } from "react";
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import { Boxes, FolderSearch, FolderUp, PackageOpen, X } from "lucide-react";
import { Button } from "../../components/ui/Button";
import { Dialog } from "../../components/ui/Dialog";
import { Field } from "../../components/ui/Field";
import { LoadingStatus } from "../../components/ui/LoadingStatus";
import { Select } from "../../components/ui/Select";
import { useConfirm } from "../../components/ui/ConfirmDialog";
import { ICON } from "../../design/icons";
import { sameGameFolderPath } from "../../lib/gameFolders";
import { pickLauncherPath } from "../../lib/nativePaths";
import { normalizeError, type LauncherError } from "../../lib/errors";
import { formatBytes } from "../../i18n/format";
import { LatticeFrame } from "../../visual/lattice/LatticeFrame";
import {
  dismissLauncherSuggestion,
  importLauncherInstance,
  inspectLauncherSource,
  isLauncherLoader,
  LAUNCHER_LOADERS,
  listLauncherSources,
  normaliseLauncherLoader,
  type LauncherImportResult,
  type LauncherLoader,
  type LauncherSource,
  type LauncherSuggestion,
} from "../../lib/launcherSources";
import { errorText, loaderDisplayName } from "./utils";
import "./launcher-sources.css";

const ORIGIN_LABEL_KEYS: Record<string, string> = {
  official: "official",
  tlauncher: "tlauncher",
  hmcl: "hmcl",
  hmclConfig: "hmclConfig",
  prism: "prism",
  modrinth: "modrinth",
  curseforge: "curseforge",
};

const LAUNCHER_NAME_KEYS: Record<Exclude<LauncherSource["kind"], "gameFolder">, string> = {
  prism: "prism",
  multiMc: "multiMc",
  modrinth: "modrinth",
  curseforge: "curseforge",
};

export function suggestionOriginKey(origin: string): string {
  return ORIGIN_LABEL_KEYS[origin] ?? "other";
}

export function sourceKindKey(kind: LauncherSource["kind"]): string {
  return kind;
}

/** Read-only suggestions, refreshed when the page or dialog needs them. */
export function useLauncherSuggestions(enabled: boolean) {
  const [items, setItems] = useState<LauncherSuggestion[]>([]);
  const [loading, setLoading] = useState(enabled);
  const [error, setError] = useState<LauncherError | null>(null);
  const mounted = useRef(true);

  useEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; };
  }, []);

  const refresh = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const value = await listLauncherSources();
      if (mounted.current) setItems(Array.isArray(value) ? value : []);
    } catch (cause) {
      if (mounted.current) setError(normalizeError(cause));
    } finally {
      if (mounted.current) setLoading(false);
    }
  }, []);

  useEffect(() => {
    if (enabled) void refresh();
  }, [enabled, refresh]);

  const dismiss = useCallback(async (path: string) => {
    setItems((current) => current.filter((item) => item.source.path !== path));
    try {
      await dismissLauncherSuggestion(path);
    } catch (cause) {
      // Refresh first: its own `setError(null)` must not erase the dismissal
      // failure in the same render.
      await refresh();
      if (mounted.current) setError(normalizeError(cause));
    }
  }, [refresh]);

  return { items, loading, error, refresh, dismiss };
}

function kindLabel(t: TFunction, source: LauncherSource): string {
  return t(`library:launcherSources.kinds.${sourceKindKey(source.kind)}`, {
    defaultValue: t("library:launcherSources.kinds.other"),
  });
}

function launcherName(t: TFunction, source: LauncherSource): string {
  if (source.kind === "gameFolder") return kindLabel(t, source);
  return t(`library:launcherSources.launcherNames.${LAUNCHER_NAME_KEYS[source.kind]}`, {
    defaultValue: kindLabel(t, source),
  });
}

function sourceMeta(t: TFunction, source: LauncherSource): string {
  if (source.kind === "gameFolder") {
    return t("library:launcherSources.versionFolders", { count: source.versionCount });
  }
  const loader = loaderDisplayName(source.loader, t);
  if (source.gameVersion) {
    return t("library:launcherSources.detectedRuntime", {
      version: source.gameVersion,
      loader: source.loaderVersion ? `${loader} ${source.loaderVersion}` : loader,
    });
  }
  return source.loaderVersion ? `${loader} ${source.loaderVersion}` : loader;
}

export function LauncherSuggestionList({
  suggestions,
  onAdd,
  onImport,
  onDismiss,
  busy = false,
  showOrigin = true,
  fallbackFocus,
}: {
  suggestions: LauncherSuggestion[];
  onAdd: (source: LauncherSource) => void | Promise<void>;
  onImport: (source: LauncherSource) => void;
  onDismiss: (path: string) => void;
  busy?: boolean;
  showOrigin?: boolean;
  /** Focused when removing a suggestion leaves no neighboring action. */
  fallbackFocus?: RefObject<HTMLElement | null>;
}) {
  const { t } = useTranslation();
  const rows = useRef<Array<HTMLLIElement | null>>([]);
  const pendingFocus = useRef<{
    row: HTMLLIElement;
    neighbors: Array<HTMLLIElement | null | undefined>;
    previousFocus: Element | null;
  } | null>(null);
  function rememberFocus(index: number) {
    const row = rows.current[index];
    if (!row) return;
    pendingFocus.current = {
      row,
      neighbors: [rows.current[index + 1], rows.current[index - 1]],
      previousFocus: document.activeElement,
    };
  }
  function attachRow(index: number, row: HTMLLIElement | null) {
    if (!row) return;
    rows.current[index] = row;
    return () => {
      if (rows.current[index] === row) rows.current[index] = null;
      const pending = pendingFocus.current;
      if (pending?.row !== row) return;
      // The ref also detaches on re-render. Only move focus after actual removal.
      queueMicrotask(() => {
        if (row.isConnected || pendingFocus.current !== pending) return;
        pendingFocus.current = null;
        if (document.activeElement !== document.body && document.activeElement !== pending.previousFocus) return;
        const action = pending.neighbors
          .map((neighbor) => neighbor?.querySelector<HTMLButtonElement>(".vx-launcher-source__actions button:not(:disabled)"))
          .find((button) => button?.isConnected);
        (action ?? fallbackFocus?.current)?.focus();
      });
    };
  }
  return (
    <ul className="vx-launcher-sources">
      {suggestions.map((suggestion, index) => {
        const source = suggestion.source;
        const label = source.label || source.path;
        return (
          <li
            className="vx-launcher-source"
            key={source.path}
            data-kind={source.kind}
            ref={(node) => attachRow(index, node)}
          >
            <span className="vx-launcher-source__icon" aria-hidden="true">
              {source.kind === "gameFolder" ? <FolderUp size={ICON.md} /> : <Boxes size={ICON.md} />}
            </span>
            <span className="vx-launcher-source__body">
              <strong title={label}>{label}</strong>
              <small title={source.path}>{source.path}</small>
              <span className="vx-launcher-source__meta">
                <span>{kindLabel(t, source)}</span>
                {showOrigin && source.kind === "gameFolder" ? (
                  <span className="vx-launcher-source__origin">
                    {t(`library:launcherSources.origins.${suggestionOriginKey(suggestion.origin)}`)}
                  </span>
                ) : null}
                <span>{sourceMeta(t, source)}</span>
              </span>
            </span>
            <span className="vx-launcher-source__actions">
              {source.kind === "gameFolder" ? (
                <Button variant="secondary" size="sm" disabled={busy} onClick={(event) => {
                  if (document.activeElement === event.currentTarget) rememberFocus(index);
                  void onAdd(source);
                }}>
                  {t("library:launcherSources.addFolder")}
                </Button>
              ) : (
                <Button variant="secondary" size="sm" disabled={busy} onClick={() => onImport(source)}>
                  {t("library:launcherSources.importReview")}
                </Button>
              )}
              <Button
                variant="ghost"
                size="sm"
                icon={<X size={ICON.sm} />}
                aria-label={t("library:launcherSources.dismiss", { name: label })}
                title={t("library:launcherSources.dismiss", { name: label })}
                disabled={busy}
                onClick={() => {
                  rememberFocus(index);
                  onDismiss(source.path);
                }}
              />
            </span>
          </li>
        );
      })}
    </ul>
  );
}

function warningLabel(t: TFunction, warning: string): string {
  return t(`library:launcherSources.warnings.${warning}`, {
    defaultValue: t("library:launcherSources.warnings.other"),
  });
}

function SourceDetails({
  source,
  name,
  setName,
  version,
  setVersion,
  loader,
  setLoader,
  loaderVersion,
  setLoaderVersion,
  configuredFolders,
  activeFolder,
}: {
  source: LauncherSource;
  name: string;
  setName: (value: string) => void;
  version: string;
  setVersion: (value: string) => void;
  loader: LauncherLoader | "";
  setLoader: (value: LauncherLoader | "") => void;
  loaderVersion: string;
  setLoaderVersion: (value: string) => void;
  configuredFolders: string[];
  activeFolder?: string;
}) {
  const { t } = useTranslation();
  const versionId = useId();
  const loaderId = useId();
  const loaderVersionId = useId();
  const nameId = useId();
  const asksForVersion = source.requiresVersion || !source.gameVersion;
  const alreadyListed = configuredFolders.some((path) => sameGameFolderPath(path, source.path));
  const active = Boolean(activeFolder && sameGameFolderPath(activeFolder, source.path));
  return (
    <div className="vx-launcher-source-detail">
      <header>
        <span className="vx-launcher-source__icon" aria-hidden="true">
          {source.kind === "gameFolder" ? <FolderUp size={ICON.lg} /> : <PackageOpen size={ICON.lg} />}
        </span>
        <div>
          <h3 tabIndex={-1}>{kindLabel(t, source)}</h3>
          <p title={source.path}>{source.path}</p>
        </div>
      </header>
      {source.kind === "gameFolder" ? (
        <>
          {source.versionCount > 0 ? (
            <p>{t("library:launcherSources.gameFolderExplain", { count: source.versionCount })}</p>
          ) : source.empty ? (
            <p>{t("library:launcherSources.emptyFolderExplain")}</p>
          ) : (
            <p>{t("library:launcherSources.missingVersionsExplain")}</p>
          )}
          {alreadyListed ? (
            <p className="vx-launcher-source__warning" role="status">
              {active
                ? t("library:launcherSources.activeFolder")
                : t("library:launcherSources.alreadyListed")}
            </p>
          ) : null}
          <p className="vx-muted">{t("library:launcherSources.usedInPlace")}</p>
        </>
      ) : (
        <>
          {source.warnings.length ? (
            <ul className="vx-launcher-source-warnings">
              {source.warnings.map((warning) => (
                <li key={warning}>{warningLabel(t, warning)}</li>
              ))}
            </ul>
          ) : null}
          {!source.loader ? (
            <p className="vx-muted">{t("library:launcherSources.manualFieldsExplain")}</p>
          ) : null}
          {asksForVersion ? (
            <div className="vx-launcher-source-fields">
              <Field label={t("library:launcherSources.minecraftVersionLabel")} htmlFor={versionId}>
                <input
                  id={versionId}
                  aria-label={t("library:launcherSources.minecraftVersionLabel")}
                  value={version}
                  maxLength={64}
                  placeholder={t("library:launcherSources.minecraftVersionPlaceholder")}
                  onChange={(event) => setVersion(event.target.value)}
                />
              </Field>
              <Field label={t("library:launcherSources.loaderLabel")} htmlFor={loaderId}>
                <Select
                  id={loaderId}
                  aria-label={t("library:launcherSources.loaderLabel")}
                  value={loader}
                  onChange={(value) => {
                    if (value === "") setLoader("");
                    else setLoader(normaliseLauncherLoader(value));
                  }}
                  options={[
                    { value: "", label: t("library:launcherSources.chooseLoader") },
                    ...LAUNCHER_LOADERS.map((value) => ({ value, label: loaderDisplayName(value, t) })),
                  ]}
                />
              </Field>
              {loader === "vanilla" || loader === "" ? null : (
                <Field label={t("library:launcherSources.loaderVersionLabel")} htmlFor={loaderVersionId}>
                  <input
                    id={loaderVersionId}
                    aria-label={t("library:launcherSources.loaderVersionLabel")}
                    value={loaderVersion}
                    maxLength={64}
                    placeholder={t("library:launcherSources.loaderVersionPlaceholder")}
                    onChange={(event) => setLoaderVersion(event.target.value)}
                  />
                </Field>
              )}
            </div>
          ) : (
            <p>{t("library:launcherSources.detectedRuntime", {
              version: source.gameVersion ?? "",
              loader: source.loaderVersion
                ? `${loaderDisplayName(source.loader, t)} ${source.loaderVersion}`
                : loaderDisplayName(source.loader, t),
            })}</p>
          )}
          <Field label={t("library:launcherSources.instanceName")} htmlFor={nameId}>
            <input
              id={nameId}
              aria-label={t("library:launcherSources.instanceName")}
              value={name}
              maxLength={80}
              onChange={(event) => setName(event.target.value)}
            />
          </Field>
          <p className="vx-muted">{t("library:launcherSources.copyExplain")}</p>
        </>
      )}
    </div>
  );
}

export function LauncherImportDialog({
  open,
  onOpenChange,
  autoPick = false,
  initialSource = null,
  configuredFolders = [],
  activeFolder,
  onAddGameFolder,
  onImported,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  /** Open the native folder picker as soon as the dialog opens. Off by default:
      the dialog first shows what it found, with "Choose folder…" beside it. */
  autoPick?: boolean;
  initialSource?: LauncherSource | null;
  /** Game folders already configured, used to explain an add that is a no-op. */
  configuredFolders?: string[];
  activeFolder?: string;
  /** Resolves false when saving the folder failed or was cancelled. */
  onAddGameFolder: (source: LauncherSource) => boolean | void | Promise<boolean | void>;
  /** `dismissed` means the dialog was closed while the copy ran: the instance is
      there, but the page the user went on with must stay as it is. */
  onImported: (result: LauncherImportResult, dismissed: boolean) => void | Promise<void>;
}) {
  const { t, i18n } = useTranslation();
  const confirm = useConfirm();
  const { items, loading, error: listError, refresh, dismiss } = useLauncherSuggestions(open);
  const [selected, setSelected] = useState<LauncherSource | null>(initialSource);
  const [error, setError] = useState<LauncherError | null>(null);
  const [inspecting, setInspecting] = useState(false);
  const [importing, setImporting] = useState(false);
  const [result, setResult] = useState<LauncherImportResult | null>(null);
  const [name, setName] = useState(initialSource?.label ?? "");
  const [version, setVersion] = useState(initialSource?.gameVersion ?? "");
  const [loader, setLoader] = useState<LauncherLoader | "">(
    initialSource?.loader ? normaliseLauncherLoader(initialSource.loader) : "",
  );
  const [loaderVersion, setLoaderVersion] = useState(initialSource?.loaderVersion ?? "");
  const picked = useRef(false);
  // Closing ends the session; a request begun in it no longer touches the dialog.
  const session = useRef(0);
  const hadSelection = useRef(false);
  const detailsRef = useRef<HTMLDivElement>(null);
  const resultRef = useRef<HTMLHeadingElement>(null);
  const chooseRef = useRef<HTMLButtonElement>(null);

  function resetFields(source: LauncherSource | null) {
    setName(source?.label ?? "");
    setVersion(source?.gameVersion ?? "");
    setLoader(source?.loader ? normaliseLauncherLoader(source.loader) : "");
    setLoaderVersion(source?.loaderVersion ?? "");
  }

  function chooseSource(source: LauncherSource) {
    setSelected(source);
    setResult(null);
    setError(null);
    resetFields(source);
  }

  function backToBrowser() {
    setSelected(null);
    setResult(null);
    setError(null);
  }

  async function inspect(path: string) {
    const started = session.current;
    setInspecting(true);
    setError(null);
    try {
      const source = await inspectLauncherSource(path);
      if (session.current === started) chooseSource(source);
    } catch (cause) {
      if (session.current === started) setError(normalizeError(cause));
    } finally {
      if (session.current === started) setInspecting(false);
    }
  }

  async function browse() {
    const started = session.current;
    try {
      const path = await pickLauncherPath("gameDirectory");
      if (typeof path !== "string" || session.current !== started) return;
      await inspect(path);
    } catch (cause) {
      if (session.current === started) setError(normalizeError(cause));
    }
  }

  useEffect(() => {
    if (!open) {
      session.current += 1;
      picked.current = false;
      hadSelection.current = false;
      setSelected(null);
      setResult(null);
      setError(null);
      setImporting(false);
      setInspecting(false);
      resetFields(null);
      return;
    }
    if (initialSource) {
      chooseSource(initialSource);
      picked.current = true;
      return;
    }
    if (picked.current) return;
    picked.current = true;
    // Opening without a source must start at the browser. Otherwise a source
    // viewed before the dialog closed would still be importable while the
    // native picker is open.
    setSelected(null);
    setResult(null);
    setError(null);
    resetFields(null);
    if (autoPick) void browse();
    // Choosing a different path while open is a new inspection, not a reset.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, initialSource, autoPick]);

  useEffect(() => {
    if (!open) return;
    if (result) {
      resultRef.current?.focus();
      return;
    }
    if (selected) {
      hadSelection.current = true;
      const target = detailsRef.current?.querySelector<HTMLInputElement>("input")
        ?? detailsRef.current?.querySelector<HTMLHeadingElement>("h3");
      target?.focus();
      return;
    }
    if (hadSelection.current) {
      hadSelection.current = false;
      chooseRef.current?.focus();
    }
  }, [open, selected, result]);

  const alreadyListed = Boolean(
    selected && configuredFolders.some((path) => sameGameFolderPath(path, selected.path)),
  );

  async function addFolder(source: LauncherSource) {
    if (importing) return;
    const listed = configuredFolders.some((path) => sameGameFolderPath(path, source.path));
    if (listed) return;
    const started = session.current;
    const saved = await onAddGameFolder(source);
    // Only an explicit false means the folder was not saved; a draft-only
    // caller (Settings) adds synchronously and returns void. A cancelled
    // native confirmation keeps this source and its focus in place.
    if (saved !== false && session.current === started) onOpenChange(false);
  }

  async function runImport() {
    if (!selected || importing) return;
    const asksForVersion = selected.requiresVersion || !selected.gameVersion;
    if (asksForVersion && !version.trim()) {
      setError(normalizeError({ code: "launcherSource.requiresVersion", params: {}, detail: "version" }));
      return;
    }
    if (asksForVersion && !isLauncherLoader(loader)) {
      setError(normalizeError({ code: "launcherSource.requiresLoader", params: {}, detail: "loader" }));
      return;
    }
    if (asksForVersion && loader !== "vanilla" && !loaderVersion.trim()) {
      setError(normalizeError({ code: "launcherSource.requiresLoader", params: {}, detail: "loader" }));
      return;
    }
    const confirmed = await confirm(
      asksForVersion
        ? t("library:launcherSources.confirmImportManual", {
            name: name.trim() || selected.label,
            version: version.trim(),
            loader: loaderDisplayName(loader, t),
          })
        : t("library:launcherSources.confirmImport", {
            name: name.trim() || selected.label,
            launcher: launcherName(t, selected),
          }),
      { title: t("library:launcherSources.confirmImportTitle"), confirmLabel: t("library:launcherSources.importCopy") },
    );
    if (!confirmed) return;
    const started = session.current;
    setImporting(true);
    setError(null);
    try {
      const value = await importLauncherInstance({
        path: selected.path,
        name: name.trim() || undefined,
        gameVersion: asksForVersion ? version.trim() : undefined,
        loader: asksForVersion && isLauncherLoader(loader) ? loader : undefined,
        loaderVersion: asksForVersion && loader !== "vanilla" ? loaderVersion.trim() : undefined,
      });
      const dismissed = session.current !== started;
      if (!dismissed) setResult(value);
      await onImported(value, dismissed);
      await refresh();
    } catch (cause) {
      if (session.current === started) setError(normalizeError(cause));
    } finally {
      if (session.current === started) setImporting(false);
    }
  }

  const busy = inspecting || importing;
  const listMessage = listError
    ? errorText(listError.code, t, listError.params)
    : null;

  return (
    <Dialog
      open={open}
      onOpenChange={onOpenChange}
      title={t("library:launcherSources.title")}
      description={t("library:launcherSources.description")}
      className="vx-launcher-import-dialog"
      closeLabel={t("common:a11y.closeDialog")}
      footer={result ? (
        <Button variant="primary" onClick={() => onOpenChange(false)}>{t("common:actions.close")}</Button>
      ) : selected ? (
        <>
          <Button variant="ghost" disabled={busy} onClick={backToBrowser}>
            {t("common:actions.back")}
          </Button>
          {selected.kind === "gameFolder" ? (
            <Button
              variant="primary"
              disabled={busy || alreadyListed}
              onClick={() => void addFolder(selected)}
            >
              {t("library:launcherSources.addFolder")}
            </Button>
          ) : (
            <Button variant="primary" loading={importing} disabled={busy} onClick={() => void runImport()}>
              {t("library:launcherSources.importCopy")}
            </Button>
          )}
        </>
      ) : (
        <Button ref={chooseRef} variant="secondary" disabled={busy} onClick={() => void browse()}>
          {t("library:launcherSources.chooseFolder")}
        </Button>
      )}
    >
      {result ? (
        <div className="vx-launcher-source-result" role="status">
          <h3 ref={resultRef} tabIndex={-1}>{t("library:launcherSources.imported", { name: result.instance.name })}</h3>
          <p>{t("library:launcherSources.importedFiles", {
            count: result.copiedFiles,
            size: formatBytes(result.copiedBytes, i18n.language),
          })}</p>
          {result.warnings.length ? (
            <ul>
              {result.warnings.map((warning) => (
                <li key={warning}>{warningLabel(t, warning)}</li>
              ))}
            </ul>
          ) : null}
        </div>
      ) : selected ? (
        <div ref={detailsRef}>
          <SourceDetails
            source={selected}
            name={name}
            setName={setName}
            version={version}
            setVersion={setVersion}
            loader={loader}
            setLoader={setLoader}
            loaderVersion={loaderVersion}
            setLoaderVersion={setLoaderVersion}
            configuredFolders={configuredFolders}
            activeFolder={activeFolder}
          />
        </div>
      ) : (
        <div className="vx-launcher-source-browser">
          <LoadingStatus active={loading}>{t("library:launcherSources.scanning")}</LoadingStatus>
          {listMessage ? <p role="alert">{listMessage}</p> : null}
          {items.length ? (
            <LauncherSuggestionList
              suggestions={items}
              onAdd={(source) => void addFolder(source)}
              onImport={chooseSource}
              onDismiss={(path) => void dismiss(path)}
              busy={busy}
              fallbackFocus={chooseRef}
            />
          ) : loading ? null : (
            <p className="vx-muted">{t("library:launcherSources.noneFound")}</p>
          )}
        </div>
      )}
      {inspecting ? <LoadingStatus active>{t("library:launcherSources.inspecting")}</LoadingStatus> : null}
      {error ? <p role="alert">{errorText(error.code, t, error.params)}</p> : null}
    </Dialog>
  );
}

/** The library's empty state: the same read-only suggestions and one entry. */
export function LauncherSourcesEmpty({
  onAddGameFolder,
  onOpenDialog,
}: {
  onAddGameFolder: (source: LauncherSource) => boolean | void | Promise<boolean | void>;
  onOpenDialog: (source?: LauncherSource) => void;
}) {
  const { t } = useTranslation();
  const { items, loading, error, dismiss, refresh } = useLauncherSuggestions(true);
  const headingRef = useRef<HTMLHeadingElement>(null);
  const folders = items.filter((item) => item.source.kind === "gameFolder");
  const instances = items.filter((item) => item.source.kind !== "gameFolder");
  async function addFolder(source: LauncherSource) {
    await onAddGameFolder(source);
    // The backend drops configured folders on the next scan; ask for that scan
    // so the row cannot stay active after it has been added.
    await refresh();
  }
  return (
    <section className="vx-launcher-empty" data-visual-owner="lattice" aria-labelledby="vx-launcher-empty-title">
      <LatticeFrame signature="launcher-sources" />
      <header>
        <FolderSearch size={ICON.lg} aria-hidden="true" />
        <div>
          <h2 id="vx-launcher-empty-title" ref={headingRef} tabIndex={-1}>{t("library:launcherSources.emptyTitle")}</h2>
          <p>{t("library:launcherSources.emptyDescription")}</p>
        </div>
      </header>
      <LoadingStatus active={loading}>{t("library:launcherSources.scanning")}</LoadingStatus>
      {error ? <p role="alert">{errorText(error.code, t, error.params)}</p> : null}
      {folders.length ? (
        <LauncherSuggestionList
          suggestions={folders}
          onAdd={(source) => void addFolder(source)}
          onImport={() => onOpenDialog()}
          onDismiss={(path) => void dismiss(path)}
          fallbackFocus={headingRef}
        />
      ) : null}
      {instances.length ? (
        <LauncherSuggestionList
          suggestions={instances}
          onAdd={() => onOpenDialog()}
          onImport={(source) => onOpenDialog(source)}
          onDismiss={(path) => void dismiss(path)}
          fallbackFocus={headingRef}
        />
      ) : null}
      <div className="vx-launcher-empty__action">
        <Button variant="secondary" icon={<PackageOpen size={ICON.md} />} onClick={() => onOpenDialog()}>
          {t("library:launcherSources.importGame")}
        </Button>
      </div>
    </section>
  );
}
