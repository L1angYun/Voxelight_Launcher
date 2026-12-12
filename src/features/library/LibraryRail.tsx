import { useState } from "react";
import { useTranslation } from "react-i18next";
import { motion } from "motion/react";
import {
  Clock3,
  EyeOff,
  Folder,
  FolderInput,
  FolderPlus,
  MoreHorizontal,
  PackageOpen,
  Play,
  TriangleAlert,
} from "lucide-react";
import { SectionHeading } from "../../components/ui/SectionHeading";
import { Rail, RailList } from "../../components/ui/Workspace";
import { MenuButton, MenuItem } from "../../components/ui/Menu";
import { ICON } from "../../design/icons";
import { MOTION, motionDuration } from "../../design/motion";
import { useMotionTier } from "../../design/useMotionTier";
import { cn } from "../../lib/utils";
import type { LibraryFilter, LibraryFolderRow } from "./useLibraryInstances";

const viewIcons = {
  running: <Play size={ICON.sm} />,
  attention: <TriangleAlert size={ICON.sm} />,
  recent: <Clock3 size={ICON.sm} />,
} as const;

export function LibraryRail({
  folders,
  busyPath,
  filter,
  onFilter,
  onSwitch,
  onRename,
  onRestore,
  onMove,
  onOpen,
  onRescan,
  onRemove,
  onHidden,
  onAddFolder,
  onImportLauncher,
  onImportModpack,
}: {
  folders: readonly LibraryFolderRow[];
  onAddFolder: (mode: "new" | "existing") => void;
  busyPath: string | null;
  filter: LibraryFilter;
  onFilter: (filter: LibraryFilter) => void;
  onSwitch: (path: string) => void;
  onRename: (folder: LibraryFolderRow) => void;
  onRestore: (folder: LibraryFolderRow) => void;
  onMove: (from: number, to: number) => void;
  onOpen: (folder: LibraryFolderRow) => void;
  onRescan: (folder: LibraryFolderRow) => void;
  onRemove: (folder: LibraryFolderRow) => void;
  onHidden: () => void;
  onImportLauncher: () => void;
  onImportModpack: () => void;
}) {
  const { t } = useTranslation();
  const { tier } = useMotionTier();
  const [dragging, setDragging] = useState<number | null>(null);
  const [dropTarget, setDropTarget] = useState<number | null>(null);
  const dragEnabled = tier !== "none";

  function folderMenu(folder: LibraryFolderRow, index: number) {
    return (
      <MenuButton
        className="vx-library-folder__menu"
        label={t("library:folderMenu.label", { name: folder.name })}
        size="sm"
        minimumWidth={192}
      >
        <MenuItem onSelect={() => onRename(folder)}>{t("library:folderMenu.rename")}</MenuItem>
        <MenuItem disabled={index === 0} onSelect={() => onMove(index, index - 1)}>
          {t("library:folderMenu.moveUp")}
        </MenuItem>
        <MenuItem disabled={index === folders.length - 1} onSelect={() => onMove(index, index + 1)}>
          {t("library:folderMenu.moveDown")}
        </MenuItem>
        <MenuItem onSelect={() => onOpen(folder)}>{t("library:folderMenu.open")}</MenuItem>
        <MenuItem onSelect={() => onRescan(folder)}>{t("library:folderMenu.rescan")}</MenuItem>
        {folder.builtIn && folder.label.trim() ? (
          <MenuItem onSelect={() => onRestore(folder)}>{t("library:folderMenu.restore")}</MenuItem>
        ) : null}
        <MenuItem tone="danger" disabled={folders.length <= 1} onSelect={() => onRemove(folder)}>
          {t("library:folderMenu.remove")}
        </MenuItem>
      </MenuButton>
    );
  }

  return (
    <Rail className="vx-library-rail" label={t("library:folders")}>
      <SectionHeading
        className="vx-library-rail__heading"
        variant="overline"
        title={t("library:folders")}
        count={folders.length}
      />
      <RailList label={t("library:folders")} className="vx-library-folder-list">
        {folders.map((folder, index) => {
          const busy = busyPath !== null && busyPath === folder.path;
          const row = (
            <div
              key={folder.path}
              className={cn("vx-rail-list__item", "vx-library-folder")}
              data-current={folder.current || undefined}
              data-selected={folder.current || undefined}
              data-busy={busy || undefined}
              data-dragging={dragging === index || undefined}
              data-drop-target={(dropTarget === index && dragging !== null && dragging !== index) || undefined}
              draggable={dragEnabled}
              onDragStart={(event) => {
                setDragging(index);
                event.dataTransfer.effectAllowed = "move";
                event.dataTransfer.setData("text/plain", String(index));
              }}
              onDragOver={(event) => {
                if (dragging === null) return;
                event.preventDefault();
                event.dataTransfer.dropEffect = "move";
                setDropTarget(index);
              }}
              onDragLeave={() => setDropTarget((current) => (current === index ? null : current))}
              onDrop={(event) => {
                event.preventDefault();
                if (dragging !== null && dragging !== index) onMove(dragging, index);
                setDragging(null);
                setDropTarget(null);
              }}
              onDragEnd={() => { setDragging(null); setDropTarget(null); }}
              onContextMenu={(event) => {
                event.preventDefault();
                event.currentTarget.querySelector<HTMLButtonElement>(".vx-library-folder__menu")?.click();
              }}
            >
              <button
                type="button"
                role="option"
                aria-selected={folder.current}
                aria-current={folder.current ? "true" : undefined}
                aria-busy={busy || undefined}
                data-selected={folder.current || undefined}
                data-focus-mode="inset"
                className="vx-rail-list__button vx-row-interactive"
                onClick={() => onSwitch(folder.path)}
              >
                <span className="vx-rail-list__icon" aria-hidden="true">
                  {folder.available ? <Folder size={ICON.md} /> : <TriangleAlert size={ICON.md} />}
                </span>
                <span className="vx-rail-list__text">
                  <span className="vx-rail-list__title">{folder.name}</span>
                  <span className="vx-rail-list__meta" title={folder.detail}>{folder.detail}</span>
                  {!folder.available ? (
                    <span className="vx-rail-list__meta" title={`${t("library:driveDisconnected")} — ${t("library:driveHint")}`}>
                      {t("library:driveDisconnected")} <span className="sr-only">{t("library:driveHint")}</span>
                    </span>
                  ) : null}
                </span>
                {/* The row's selected fill already marks the current folder; a check
                    beside the count read as "4 verified". The count says what it is. */}
                {folder.current ? <span className="sr-only">{t("library:current")}</span> : null}
                <span className="vx-library-folder__count" aria-hidden={folder.count === undefined || undefined}
                  title={folder.count === undefined ? undefined : t("library:folderInstances", { count: folder.count })}>
                  {folder.count ?? "—"}
                </span>
              </button>
              <span className="vx-rail-list__actions vx-library-folder__actions">
                {folderMenu(folder, index)}
              </span>
            </div>
          );
          return dragEnabled ? (
            <motion.div
              key={folder.path}
              layout
              transition={{ duration: motionDuration(tier, "content"), ease: MOTION.ease }}
              className="vx-library-folder-motion"
            >
              {row}
            </motion.div>
          ) : row;
        })}
      </RailList>

      <div className="vx-library-rail__divider" role="separator" />

      <div className="vx-library-views" role="group" aria-label={t("library:views.label")}>
        {(["running", "attention", "recent"] as const).map((id) => {
          const label = id === "running" ? t("library:views.running")
            : id === "attention" ? t("library:views.attention")
              : t("library:views.recent");
          return (
            <button
              key={id}
              type="button"
              className="vx-library-rail__action vx-row-interactive"
              data-selected={filter === id || undefined}
              aria-pressed={filter === id}
              onClick={() => onFilter(filter === id ? "all" : id)}
            >
              <span className="vx-library-rail__action-icon" aria-hidden="true">{viewIcons[id]}</span>
              <span>{label}</span>
            </button>
          );
        })}
        <button type="button" className="vx-library-rail__action vx-row-interactive" onClick={onHidden}>
          <span className="vx-library-rail__action-icon" aria-hidden="true"><EyeOff size={ICON.sm} /></span>
          <span>{t("library:views.hidden")}</span>
        </button>
      </div>

      <div className="vx-library-rail__divider" role="separator" />
      <p className="vx-library-rail__label">{t("library:addOrImport.title")}</p>
      <div className="vx-library-add" role="group" aria-label={t("library:addOrImport.title")}>
        {/* One import for anything already on this PC: the dialog lists what it
            found, and a picked folder is used in place or copied as it needs. */}
        <button type="button" className="vx-library-rail__action vx-row-interactive" onClick={onImportLauncher}>
          <span className="vx-library-rail__action-icon" aria-hidden="true"><FolderInput size={ICON.sm} /></span>
          <span>{t("library:addOrImport.importGame")}</span>
        </button>
        <button type="button" className="vx-library-rail__action vx-row-interactive" onClick={onImportModpack}>
          <span className="vx-library-rail__action-icon" aria-hidden="true"><PackageOpen size={ICON.sm} /></span>
          <span>{t("library:addOrImport.importModpack")}</span>
        </button>
        <button type="button" className="vx-library-rail__action vx-row-interactive" onClick={() => onAddFolder("new")}>
          <span className="vx-library-rail__action-icon" aria-hidden="true"><FolderPlus size={ICON.sm} /></span>
          <span>{t("library:addOrImport.newFolder")}</span>
        </button>
      </div>
    </Rail>
  );
}
