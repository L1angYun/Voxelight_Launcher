import { useEffect, useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Archive, Globe2, Image, Package, RefreshCw, Trash2, Upload } from "lucide-react";
import { command } from "../../lib/launcher";
import { useLauncher } from "../../app/controller/LauncherProvider";
import { Button, IconButton } from "../../components/ui/Button";
import { Badge } from "../../components/ui/Badge";
import { Dialog } from "../../components/ui/Dialog";
import { EmptyState } from "../../components/ui/Feedback";
import { Field } from "../../components/ui/Field";
import { MenuButton, MenuItem } from "../../components/ui/Menu";
import { Notice } from "../../components/ui/Notice";
import { Collapse } from "../../components/ui/Collapse";
import { PageToolbar } from "../../components/ui/PageToolbar";
import { SearchField } from "../../components/ui/SearchField";
import { ICON } from "../../design/icons";
import { useMotionTier } from "../../design/useMotionTier";
import { LoadingSwap } from "../../components/ui/LoadingSwap";
import { LatticePlaceholder } from "../../visual/lattice/LatticePlaceholder";
import { ResourceSwitch } from "./InstanceContent";
import type { World } from "./types";
import { useWorlds } from "./useInstanceContent";
import { useWorldDatapacks } from "./useWorldDatapacks";
import { errorText, noticeText, sizeText } from "./utils";
import { formatDate } from "../../i18n/format";

export function InstanceWorlds({ versionId, instanceId }: { versionId: string; instanceId?: string }) {
  const { t, i18n } = useTranslation();
  const { run } = useLauncher();
  const manager = useWorlds(versionId, instanceId);
  const { worlds, screenshots, preview, worldName, setWorldName, busy, error, notice } = manager;
  const { backup, clearBackup } = manager;
  const { tier } = useMotionTier();
  const copies = useRef<HTMLSpanElement>(null);
  const [foldingRequest, setFoldingRequest] = useState<number | null>(null);
  const folding = backup?.request === foldingRequest;
  const [query, setQuery] = useState("");
  const [importOpen, setImportOpen] = useState(false);
  const [datapackWorld, setDatapackWorld] = useState<string | null>(null);
  const [showAllShots, setShowAllShots] = useState(false);
  const [previewOpen, setPreviewOpen] = useState(false);
  const importNameId = useId();
  const activeWorld = worlds.find((world) => world.folderName === datapackWorld) ?? null;
  const datapacks = useWorldDatapacks(versionId, instanceId, activeWorld?.folderName ?? null);

  useEffect(() => {
    setDatapackWorld(null);
    setImportOpen(false);
    setPreviewOpen(false);
    setShowAllShots(false);
    setQuery("");
  }, [versionId, instanceId]);

  useEffect(() => {
    if (datapackWorld && !worlds.some((world) => world.folderName === datapackWorld)) setDatapackWorld(null);
  }, [datapackWorld, worlds]);

  useEffect(() => {
    if (!backup?.saved) return;
    const stack = copies.current;
    if (!stack || tier !== "full") {
      clearBackup(backup.request);
      return;
    }

    // A fast save can be the first render of the copies. Let both layers open
    // before folding, without holding the command or timing a long backup.
    let active = true;
    const animations = stack.getAnimations?.({ subtree: true }) ?? [];
    void Promise.allSettled(animations.map((animation) => animation.finished)).then(() => {
      if (!active) return;
      if (folding || copies.current !== stack) clearBackup(backup.request);
      else setFoldingRequest(backup.request);
    });
    return () => { active = false; };
  }, [backup, clearBackup, folding, tier]);

  function renderWorldIcon(world: World) {
    const icon = world.iconDataUrl ? <img src={world.iconDataUrl} alt="" /> : <Globe2 size={ICON.xl} />;
    return (
      <span className="vx-world-row__stack" aria-hidden="true">
        {backup?.folderName === world.folderName ? (
          <span className="vx-world-row__copies" key={backup.request} ref={copies} data-folding={folding || undefined}>
            <span className="vx-world-row__icon">{icon}</span>
            <span className="vx-world-row__icon">{icon}</span>
          </span>
        ) : null}
        <span className="vx-world-row__icon">{icon}</span>
      </span>
    );
  }

  const term = query.trim().toLocaleLowerCase();
  const visible = term
    ? worlds.filter((world) => world.name.toLocaleLowerCase().includes(term) || world.folderName.toLocaleLowerCase().includes(term))
    : worlds;
  const shots = showAllShots ? screenshots : screenshots.slice(0, 12);
  const openInstanceFolder = () => void run("folder.open", () => command("open_folder", { kind: "instance", instanceId }));

  return (
    <div className="vx-worlds">
      <PageToolbar
        className="vx-worlds__toolbar"
        label={t("library:worlds")}
        search={<SearchField label={t("library:workspace.worldsSearch")} placeholder={t("library:workspace.worldsSearchPlaceholder")} value={query} onChange={setQuery} registerCtrlF shortcutPriority={4} />}
        secondary={<Button variant="secondary" icon={<Upload size={ICON.md} />} disabled={Boolean(busy)} onClick={() => setImportOpen(true)}>{t("library:importWorld")}</Button>}
      />
      <Collapse open={Boolean(error)}>
        {error ? (
          <Notice tone="danger" actions={<Button variant="secondary" size="sm" onClick={() => error === "world.reservedName" ? setImportOpen(true) : void manager.retry()}>{t("common:actions.retry")}</Button>}>
            {errorText(error, t)}
          </Notice>
        ) : null}
      </Collapse>
      <Collapse open={Boolean(notice)}>
        {notice ? <Notice tone="success" live="status">{noticeText(notice, t)}</Notice> : null}
      </Collapse>

      {busy === "worlds" && !worlds.length ? <span className="sr-only" role="status">{t("common:status.loading")}</span> : null}
      {/* The skeleton rows dissolve while the worlds (or the empty state) arrive under them. */}
      <LoadingSwap loading={busy === "worlds" && !worlds.length} placeholder={
        <div className="vx-worlds__skeleton">
          {Array.from({ length: 3 }, (_, index) => <div className="vx-worlds__skeleton-row" key={index} aria-hidden="true"><LatticePlaceholder active rows={1} delayMs={0} minHoldMs={0} /></div>)}
        </div>
      }>
        {!busy && !error && worlds.length === 0 ? (
          <div className="vx-panel">
            <EmptyState
              title={t("library:noWorlds")}
              description={t("library:noWorldsDescription")}
              action={<div className="vx-empty__actions">
                <Button variant="secondary" icon={<Upload size={ICON.md} />} disabled={Boolean(busy)} onClick={() => setImportOpen(true)}>{t("library:importWorld")}</Button>
                <Button variant="ghost" onClick={openInstanceFolder}>{t("library:openFolder")}</Button>
              </div>}
            />
          </div>
        ) : null}

        {visible.length ? (
          <div className="vx-worlds__list vx-arrive" role="list" aria-label={t("library:worlds")}>
            {visible.map((world) => (
              <div className="vx-world-row" role="listitem" key={world.folderName} aria-busy={busy === `backup:${world.folderName}` || undefined}>
                {renderWorldIcon(world)}
                <div className="vx-world-row__name">
                  <strong>{world.name}</strong>
                  <small>
                    {world.versionName ? <span>{world.versionName}</span> : null}
                    <span>{sizeText(world.sizeBytes, i18n.language)}</span>
                    {world.lastPlayed ? <span>{t("library:lastPlayed")} {formatDate(world.lastPlayed, i18n.language)}</span> : null}
                  </small>
                </div>
                <span className="vx-world-row__mode">{world.gameMode ? <Badge variant="outline">{world.gameMode}</Badge> : null}</span>
                <IconButton size="sm" label={t("library:backupWorld")} icon={<Archive />} disabled={Boolean(busy)} onClick={() => void manager.backupWorld(world)} />
                <MenuButton
                  label={t("library:workspace.worldActions", { name: world.name })}
                  title={t("library:moreActions")}
                  size="md"
                  minimumWidth={200}
                >
                  <MenuItem onSelect={() => setDatapackWorld(world.folderName)}>
                    <span className="vx-detail-menu__item"><Package size={ICON.md} aria-hidden="true" />{t("library:datapacks")}</span>
                  </MenuItem>
                  <MenuItem disabled={Boolean(busy)} onSelect={() => void manager.backupWorld(world)}>
                    <span className="vx-detail-menu__item"><Archive size={ICON.md} aria-hidden="true" />{t("library:backupWorld")}</span>
                  </MenuItem>
                </MenuButton>
              </div>
            ))}
          </div>
        ) : null}
      </LoadingSwap>

      {!busy && !error && worlds.length > 0 && visible.length === 0 ? (
        <p className="vx-worlds__no-match">{t("library:resourceNoMatch")}</p>
      ) : null}

      {screenshots.length ? (
        <>
          <div className="vx-worlds__rule" role="separator" />
          <div className="vx-worlds__shots">
            {shots.map((screenshot) => (
              <button
                type="button"
                className="vx-world-shot"
                key={screenshot.fileName}
                disabled={Boolean(busy)}
                title={screenshot.fileName}
                onClick={() => { void manager.readScreenshot(screenshot.fileName); setPreviewOpen(true); }}
              >
                <span className="vx-world-row__icon" aria-hidden="true"><Image size={ICON.md} /></span>
                <span className="vx-world-shot__text">
                  <strong>{screenshot.fileName}</strong>
                  <small>{sizeText(screenshot.sizeBytes, i18n.language)}</small>
                </span>
              </button>
            ))}
          </div>
          {screenshots.length > 12 ? (
            <Button variant="ghost" size="sm" onClick={() => setShowAllShots((current) => !current)}>
              {showAllShots ? t("library:workspace.showLess") : t("library:workspace.showAll")}
            </Button>
          ) : null}
        </>
      ) : null}

      <Dialog
        open={importOpen}
        onOpenChange={(open) => { if (!open) setImportOpen(false); }}
        title={t("library:workspace.importWorldTitle")}
        description={t("library:worldNamePlaceholder")}
        footer={<>
          <Button variant="ghost" onClick={() => setImportOpen(false)}>{t("common:actions.cancel")}</Button>
          <Button variant="primary" disabled={Boolean(busy)} onClick={() => { void manager.importWorld(); setImportOpen(false); }}>{t("library:importWorld")}</Button>
        </>}
      >
        <Field label={t("library:worldName")} htmlFor={importNameId}>
          <input id={importNameId} value={worldName} maxLength={80} onChange={(event) => setWorldName(event.target.value)} placeholder={t("library:worldNamePlaceholder")} />
        </Field>
      </Dialog>

      <Dialog
        open={Boolean(activeWorld)}
        onOpenChange={(open) => { if (!open) setDatapackWorld(null); }}
        title={activeWorld ? t("library:datapacksForWorld", { world: activeWorld.name }) : t("library:datapacks")}
        footer={<Button variant="ghost" onClick={() => setDatapackWorld(null)}>{t("common:actions.close")}</Button>}
      >
        <div className="vx-worlds__datapack-actions">
          <Button variant="secondary" size="sm" icon={<Upload size={ICON.md} />} disabled={Boolean(datapacks.busy)} onClick={() => void datapacks.importDatapacks()}>{t("library:importDatapacks")}</Button>
          <IconButton label={t("library:refresh")} icon={<RefreshCw />} disabled={Boolean(datapacks.busy)} onClick={() => void datapacks.refresh()} />
        </div>
        {datapacks.error ? <Notice tone="danger">
          {errorText(datapacks.error, t)}
          {datapacks.checkFiles ? " " + t("library:batchCompleted.imported", { names: datapacks.checkFiles }) : null}
        </Notice> : null}
        {datapacks.notice ? <Notice tone="success" live="status">{noticeText(datapacks.notice, t)}</Notice> : null}
        {datapacks.datapacks.length ? (
          <div className="vx-worlds__datapacks">
            {datapacks.datapacks.map((pack) => (
              <div className="vx-worlds__datapack" key={pack.fileName}>
                <div>
                  <strong>{pack.name}</strong>
                  <small className="vx-path">{pack.fileName}</small>
                </div>
                <ResourceSwitch checked={pack.enabled} disabled={Boolean(datapacks.busy)}
                  label={pack.name}
                  onToggle={() => void datapacks.toggleDatapack(pack)} />
                <IconButton label={t("library:deleteDatapack")} icon={<Trash2 />} disabled={Boolean(datapacks.busy)}
                  onClick={() => void datapacks.deleteDatapack(pack, t("library:deleteDatapackConfirm", { name: pack.name }))} />
              </div>
            ))}
          </div>
        ) : !datapacks.busy ? (
          <EmptyState variant="inline" title={t("library:noDatapacks")} description={t("library:noDatapacksDescription")} />
        ) : null}
      </Dialog>

      <Dialog
        open={previewOpen && Boolean(preview)}
        onOpenChange={(open) => { if (!open) { setPreviewOpen(false); manager.clearPreview(); } }}
        title={preview?.fileName ?? t("library:screenshots")}
        footer={<Button variant="ghost" onClick={() => { setPreviewOpen(false); manager.clearPreview(); }}>{t("common:actions.close")}</Button>}
      >
        {preview ? <img className="vx-world-shot-preview" src={preview.dataUrl} alt={preview.fileName} /> : null}
      </Dialog>
    </div>
  );
}
