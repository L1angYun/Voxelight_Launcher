import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Copy, Download, FolderOpen } from "lucide-react";
import { pickLauncherPath } from "../../lib/nativePaths";
import { command, type Instance } from "../../lib/launcher";
import { useLauncher } from "../../app/controller/LauncherProvider";
import { Button } from "../../components/ui/Button";
import { useConfirm } from "../../components/ui/ConfirmDialog";
import { Dialog } from "../../components/ui/Dialog";
import { Notice } from "../../components/ui/Notice";
import { derivePlayRings, InstanceRings } from "../../components/ui/InstanceRings";
import {
  evaluatePreflightStatuses,
  PreflightChecklist,
  type PreflightItem,
} from "../../components/ui/PreflightChecklist";
import { ICON } from "../../design/icons";
import { GameVersion } from "../../lib/useInstanceGameVersion";
import { formatDate } from "../../i18n/format";
import { ModpackUpdate } from "./ModpackUpdate";
import { formatPlaytime, loaderText } from "./utils";
import "../../components/ui/spec-nameplate.css";

interface SharePreview {
  downloadReferences: string[];
  bundledFiles: string[];
  excludedFiles: { path: string; reason: string }[];
  fingerprint: string;
}

function folderLabel(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).at(-1) ?? path;
}

/** The left column is one facts well; the right column is readiness, modpack and operations. */
export function InstanceOverview({
  instance,
  onChanged,
  onRequestBackup,
  onBackupsChanged,
  onOpenSettings,
}: {
  instance: Instance;
  onChanged: () => Promise<void>;
  onRequestBackup?: () => void;
  /** Reads the backup list again after a modpack update wrote or restored one. */
  onBackupsChanged?: () => Promise<void>;
  onBrowseContent?: () => void;
  onOpenSettings?: () => void;
}) {
  const { t, i18n } = useTranslation();
  const confirm = useConfirm();
  const { activeAccount, config, run } = useLauncher();
  const [notice, setNotice] = useState("");
  const [exportOpen, setExportOpen] = useState(false);
  const [share, setShare] = useState<{ instanceId: string; options: Record<string, boolean>; preview: SharePreview } | null>(null);
  const [includeConfigs, setIncludeConfigs] = useState(false);
  const [includeResourcePacks, setIncludeResourcePacks] = useState(false);
  const [includeShaderPacks, setIncludeShaderPacks] = useState(false);
  const [includeSaves, setIncludeSaves] = useState(false);
  const [includeOwnedAssets, setIncludeOwnedAssets] = useState(false);
  const owner = useRef(instance.id);
  if (owner.current !== instance.id) owner.current = instance.id;

  const effectiveJava = instance.javaPath || config?.javaPath || "";
  const folder = instance.gameFolder ?? instance.gameDirectory;
  const effectiveMemMode = instance.memoryMode ?? (instance.maxMemoryMb != null ? "manual" : config?.memoryMode ?? "auto");
  const effectiveMaxMem = instance.maxMemoryMb ?? config?.maxMemoryMb ?? null;
  const memoryText = effectiveMemMode === "auto" || !effectiveMaxMem
    ? t("library:preflight.memoryAuto")
    : t("library:workspace.gbValue", { value: Math.round((effectiveMaxMem / 1024) * 10) / 10 });
  const javaText = instance.javaPath
    ? t("library:preflight.javaCustom")
    : config?.javaPath
      ? config.javaPath
      : config?.javaAutoDownload !== false
        ? t("library:preflight.javaAuto")
        : t("library:preflight.javaUnset");
  const preflightStatuses = evaluatePreflightStatuses({
    hasIssue: Boolean(instance.issue),
    accountName: activeAccount?.username,
    javaPath: effectiveJava,
    javaAutoDownload: config?.javaAutoDownload,
    memoryMode: effectiveMemMode,
    maxMemoryMb: effectiveMaxMem,
  });
  const items: PreflightItem[] = [
    {
      id: "files",
      label: t("library:preflight.files"),
      detail: instance.issue ? t("library:preflight.issueFound") : t("library:preflight.ready"),
      status: preflightStatuses.files,
      statusLabel: instance.issue ? t("library:preflight.issueFound") : t("library:preflight.ready"),
    },
    {
      id: "account",
      label: t("library:preflight.account"),
      detail: activeAccount?.username || t("library:preflight.accountMissing"),
      status: preflightStatuses.account,
      statusLabel: activeAccount?.username || t("library:preflight.accountMissing"),
    },
    {
      id: "java",
      label: t("library:preflight.java"),
      detail: javaText,
      status: preflightStatuses.java,
      statusLabel: javaText,
    },
    {
      id: "memory",
      label: t("library:preflight.memory"),
      detail: memoryText,
      status: preflightStatuses.memory,
      statusLabel: memoryText,
    },
  ];

  const openGameFolder = () => {
    void run("folder.open", () => command("open_game_folder", { path: folder }));
  };

  const openInstanceFolder = () => {
    void run("folder.open", () => command("open_folder", { kind: "instance", instanceId: instance.id }));
  };

  const duplicate = () =>
    void run("instance.clone", async () => {
      await command("copy_instance", { instanceId: instance.id });
      setNotice("instanceCloned");
      await onChanged();
    });

  const convert = async () => {
    if (!await confirm(t("library:convertConfirm", { name: instance.name }))) return;
    void run("instance.convert", async () => {
      await command("convert_managed_instance", { instanceId: instance.id });
      setNotice("instanceConverted");
      await onChanged();
    });
  };

  const exportZip = () =>
    void run("instance.exportZip", async () => {
      const outputPath = await pickLauncherPath("instanceArchive", `${instance.name}-backup.zip`);
      if (!outputPath) return;
      await command("export_instance_zip", { instanceId: instance.id, outputPath });
      setExportOpen(false);
      setNotice("exportComplete");
    });

  const previewPack = () =>
    void run("instance.exportPack", async () => {
      const options = { includeConfigs, includeResourcePacks, includeShaderPacks, includeSaves, includeOwnedAssets };
      const preview = await command<SharePreview>("plan_modrinth_export", { instanceId: instance.id, options });
      setShare({ instanceId: instance.id, options, preview });
    });

  const exportPack = () => {
    if (!share || share.instanceId !== instance.id) return;
    const approved = share;
    setShare(null);
    void run("instance.exportPack", async () => {
      const outputPath = await pickLauncherPath("packWrite", `${instance.name}.mrpack`);
      if (!outputPath) return;
      await command("export_modrinth_modpack", {
        instanceId: approved.instanceId,
        outputPath,
        name: instance.name,
        options: approved.options,
        confirmedFingerprint: approved.preview.fingerprint,
      });
      setNotice("exportComplete");
    });
  };

  const onModpackRecovery = (error: unknown) => {
    const code = error && typeof error === "object" && "code" in error ? String((error as { code: unknown }).code) : "";
    if (code === "backup.restoreRecoveryRequired" || code === "backup.restoreRolledBack") onRequestBackup?.();
  };

  const recentSeconds = derivePlayRings(instance.playDays).recentSeconds;
  return (
    <div className="vx-overview vx-overview-ledger">
      <div className="vx-overview__left">
        <section className="vx-well vx-overview__facts" aria-label={t("library:workspace.facts")}>
          <dl className="vx-facts">
            <div>
              <dt>{t("library:version")}</dt>
              <dd><GameVersion instance={instance} /></dd>
            </div>
            <div>
              <dt>{t("library:loader")}</dt>
              <dd>{loaderText(instance, t)}</dd>
            </div>
            <div>
              <dt>{t("library:workspace.gameFolder")}</dt>
              <dd>
                <button type="button" className="vx-detail-link vx-path" title={folder} onClick={openGameFolder}>
                  {folderLabel(folder)}
                </button>
              </dd>
            </div>
            <div>
              <dt>{t("library:preflight.memory")}</dt>
              <dd>{memoryText}</dd>
            </div>
            <div>
              <dt>{t("library:preflight.java")}</dt>
              <dd className="vx-path" title={javaText}>{javaText}</dd>
            </div>
            <div>
              <dt>{t("library:lastPlayed")}</dt>
              <dd>{instance.lastPlayed ? formatDate(instance.lastPlayed, i18n.language) : t("library:neverPlayed")}</dd>
            </div>
            <div>
              <dt>{t("library:playtime")}</dt>
              <dd className="vx-overview__playtime">
                <span>{formatPlaytime(instance.totalPlayTime, t)}</span>
                {/* The rings are a chart, so they carry a visible caption: what
                    they cover and how much was played in that span. */}
                {recentSeconds > 0 ? (
                  <span className="vx-overview__recent">
                    <InstanceRings key={instance.id} playDays={instance.playDays} className="vx-overview__rings" />
                    <span className="vx-overview__recent-text">
                      <span>{t("library:rings.caption")}</span>
                      <span>{formatPlaytime(recentSeconds, t)}</span>
                    </span>
                  </span>
                ) : null}
              </dd>
            </div>
          </dl>
        </section>
      </div>

      <div className="vx-overview__right">
        <section className="vx-well vx-overview__preflight">
          <PreflightChecklist
            title={t("library:preflight.title")}
            items={items.map((item) => item.id === "java" || item.id === "memory"
              ? { ...item, fixLabel: t("library:workspace.fix"), onFix: onOpenSettings }
              : item)}
          />
        </section>

        <ModpackUpdate
          key={instance.id}
          instance={instance}
          onChanged={onChanged}
          onBackupsChanged={onBackupsChanged ?? (async () => {})}
          onRecoveryFault={onModpackRecovery}
        />

        <div className="vx-overview__rule" role="separator" />

        <section className="vx-detail-section vx-overview__operations vx-overview-operations" aria-label={t("library:workspace.operations")}>
          <h2>{t("library:workspace.operations")}</h2>
          <div className="vx-action-row">
            <Button variant="secondary" icon={<Download size={ICON.md} />} onClick={() => setExportOpen(true)}>
              {t("library:workspace.export")}
            </Button>
            <Button variant="secondary" icon={<Copy size={ICON.md} />} onClick={duplicate}>
              {t("library:copyInstance")}
            </Button>
            <Button variant="secondary" icon={<FolderOpen size={ICON.md} />} onClick={openInstanceFolder}>
              {t("library:openFolder")}
            </Button>
            {instance.kind === "managed" ? (
              <Button variant="secondary" onClick={() => void convert()}>
                {t("library:convertInstance")}
              </Button>
            ) : null}
          </div>
          {notice ? <Notice tone="success" live="status">{t(`library:notice.${notice}`)}</Notice> : null}
        </section>
      </div>

      <Dialog
        open={exportOpen}
        onOpenChange={(open) => { if (!open) setExportOpen(false); }}
        title={t("library:export")}
        className="vx-detail-export-dialog"
        footer={<>
          <Button variant="ghost" onClick={() => setExportOpen(false)}>{t("common:actions.cancel")}</Button>
          <Button variant="secondary" onClick={exportZip}>{t("library:exportZip")}</Button>
          <Button variant="primary" onClick={() => { setExportOpen(false); previewPack(); }}>{t("library:exportPack")}</Button>
        </>}
      >
        <fieldset className="vx-export-pack">
          <legend>{t("library:exportPackContents")}</legend>
          <div className="vx-check-grid">
            <label><input type="checkbox" checked={includeConfigs} onChange={(event) => setIncludeConfigs(event.target.checked)} />{t("library:includeConfigs")}</label>
            <label><input type="checkbox" checked={includeResourcePacks} onChange={(event) => setIncludeResourcePacks(event.target.checked)} />{t("library:includeResourcePacks")}</label>
            <label><input type="checkbox" checked={includeShaderPacks} onChange={(event) => setIncludeShaderPacks(event.target.checked)} />{t("library:includeShaderPacks")}</label>
            <label><input type="checkbox" checked={includeSaves} onChange={(event) => setIncludeSaves(event.target.checked)} />{t("library:includeSaves")}</label>
            {includeResourcePacks || includeShaderPacks ? (
              <label><input type="checkbox" checked={includeOwnedAssets} onChange={(event) => setIncludeOwnedAssets(event.target.checked)} />{t("library:includeOwnedAssets")}</label>
            ) : null}
          </div>
        </fieldset>
      </Dialog>

      {share?.instanceId === instance.id ? (
        <Dialog
          open
          onOpenChange={(open) => { if (!open) setShare(null); }}
          title={t("library:sharePreview.title")}
          description={t("library:sharePreview.description")}
          className="vx-detail-export-dialog"
          footer={<>
            <Button variant="ghost" data-dialog-autofocus onClick={() => setShare(null)}>{t("common:actions.cancel")}</Button>
            <Button variant="primary" onClick={exportPack}>{t("library:sharePreview.confirm")}</Button>
          </>}
        >
          <details open><summary>{t("library:sharePreview.references", { count: share.preview.downloadReferences.length })}</summary>
            <ul>{share.preview.downloadReferences.map((path) => <li className="vx-path" key={path}>{path}</li>)}</ul></details>
          <details open><summary>{t("library:sharePreview.bundled", { count: share.preview.bundledFiles.length })}</summary>
            <ul>{share.preview.bundledFiles.map((path) => <li className="vx-path" key={path}>{path}</li>)}</ul></details>
          <details><summary>{t("library:sharePreview.excluded", { count: share.preview.excludedFiles.length })}</summary>
            <ul>{share.preview.excludedFiles.map((file) => <li className="vx-path vx-share-excluded" key={file.path}><span>{file.path}</span><span>{t(`library:sharePreview.reason.${file.reason}`)}</span></li>)}</ul></details>
        </Dialog>
      ) : null}
    </div>
  );
}
