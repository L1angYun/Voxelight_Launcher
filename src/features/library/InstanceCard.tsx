import { memo, useId, useState, type FocusEvent, type MouseEvent, type Ref } from "react";
import { motion, useIsPresent } from "motion/react";
import { useTranslation } from "react-i18next";
import { Clock3, Play, ScrollText, Square, Timer } from "lucide-react";
import type { Instance } from "../../lib/launcher";
import { Button, IconButton } from "../../components/ui/Button";
import { CardGlow } from "../../components/ui/CardGlow";
import { MenuButton, MenuItem } from "../../components/ui/Menu";
import { StatusMark } from "../../components/ui/StatusMark";
import { PlayWeeks } from "../../components/ui/PlayWeeks";
import { LatticeFrame } from "../../visual/lattice/LatticeFrame";
import { ExitTransformProbe, listGlide, useExitTransform } from "./LibraryGroup";
import { ICON } from "../../design/icons";
import { formatDate } from "../../i18n/format";
import { cn } from "../../lib/utils";
import { instanceIssueBlocksLaunch } from "../../lib/gameFolders";
import { useDisplayGameVersion } from "../../lib/useInstanceGameVersion";
import { InstanceIdentity } from "./InstanceIdentity";
import { formatPlaytime, loaderDisplayName } from "./utils";
import {
  formatElapsed,
  pclVersionKind,
  pclVersionLine,
  type LibraryView,
} from "./useLibraryInstances";

export const InstanceCard = memo(function InstanceCard({
  instance,
  view = "grid",
  current = false,
  running = false,
  preparing = false,
  runningStartedAt,
  now = Date.now(),
  checked = false,
  selectionMode = false,
  crystallizing = false,
  layoutOrder,
  ref,
  onOpen,
  onLaunch,
  onStop,
  onCancel,
  onLogs,
  onOpenFolder,
  onHide,
  onRecycle,
  onActivate,
  onToggle,
}: {
  instance: Instance;
  view?: LibraryView;
  current?: boolean;
  running?: boolean;
  preparing?: boolean;
  runningStartedAt?: string;
  now?: number;
  checked?: boolean;
  selectionMode?: boolean;
  crystallizing?: boolean;
  layoutOrder?: string;
  ref?: Ref<HTMLElement>;
  onOpen: () => void;
  onLaunch: () => void;
  onStop: () => void;
  onCancel: () => void;
  onLogs: () => void;
  onOpenFolder: () => void;
  onHide: () => void;
  onRecycle: () => void;
  onActivate: (event: MouseEvent<HTMLButtonElement>) => void;
  onToggle: () => void;
}) {
  const { t, i18n } = useTranslation();
  const [hovered, setHovered] = useState(false);
  const [focused, setFocused] = useState(false);
  const weeksId = useId();
  // A card that a search dropped, or that was removed, only fades: it takes no
  // input and nobody finds it by its id any more.
  const present = useIsPresent();
  const exit = useExitTransform(ref);
  const blocked = instanceIssueBlocksLaunch(instance.issue);
  const issueText = instance.issue ? t(`library:instanceIssue.${instance.issue}`) : "";
  const playedDate = instance.lastPlayed ?? instance.createdAt;
  const playtime = instance.totalPlayTime > 0 ? formatPlaytime(instance.totalPlayTime, t) : null;
  const versionKind = pclVersionKind(instance.versionId);
  const versionType = t(`library:pclVersion.${versionKind}`);
  const gameVersion = useDisplayGameVersion(instance);
  const loaderName = loaderDisplayName(instance.loader, t);
  const loader = instance.loaderVersion ? `${loaderName} ${instance.loaderVersion}` : loaderName;
  const elapsed = running ? formatElapsed(runningStartedAt, now) : "";
  const status = running ? (
    <span className="vx-instance-card__status">
      <StatusMark state="running" />
      <span className="vx-instance-card__status-label">{t("library:running")}</span>
      {elapsed ? <span className="vx-instance-card__elapsed">{elapsed}</span> : null}
    </span>
  ) : preparing ? (
    <span className="vx-instance-card__status">
      <StatusMark state="starting" />
      <span className="vx-instance-card__status-label">{t("library:preparing")}</span>
    </span>
  ) : blocked ? (
    <span className="vx-instance-card__status vx-instance-card__status--problem" title={issueText}>
      <StatusMark state="error" />
      <span className="vx-instance-card__status-label">{t("library:launchBlocked")}</span>
    </span>
  ) : null;

  const actions = running ? (
    <>
      <Button
        variant="ghost"
        size="sm"
        tone="danger"
        icon={<Square size={ICON.sm} />}
        data-stop
        onClick={onStop}
      >
        {t("library:stop")}
      </Button>
      <IconButton
        size="sm"
        label={t("library:logs")}
        icon={<ScrollText size={ICON.sm} />}
        onClick={onLogs}
      />
    </>
  ) : preparing ? (
    <Button variant="secondary" size="sm" data-cancel onClick={onCancel}>
      {t("common:actions.cancel")}
    </Button>
  ) : (
    <Button
      className="vx-instance-card__launch"
      variant="secondary"
      size="sm"
      data-launch
      disabled={blocked}
      title={blocked ? issueText : undefined}
      icon={<Play size={ICON.sm} />}
      onClick={onLaunch}
    >
      {t("library:play")}
    </Button>
  );

  const menu = (
    <MenuButton
      className="vx-instance-card__more"
      label={t("library:moreActions")}
      size="sm"
      minimumWidth={192}
    >
      <MenuItem onSelect={onOpen}>{t("library:openDetails")}</MenuItem>
      {running ? (
        <MenuItem onSelect={onStop}>{t("library:stop")}</MenuItem>
      ) : (
        <MenuItem onSelect={onLaunch} disabled={blocked || preparing}>{t("library:play")}</MenuItem>
      )}
      <MenuItem onSelect={onOpenFolder}>{t("library:openFolder")}</MenuItem>
      {/* Only a version folder's record can be shown again; another one is removed for good. */}
      <MenuItem onSelect={onHide}>{t("library:hide")}</MenuItem>
      <MenuItem onSelect={onRecycle} tone="danger">{t("library:recycle")}</MenuItem>
    </MenuButton>
  );

  const check = selectionMode ? (
    <span className="vx-instance-card__check">
      <input
        type="checkbox"
        aria-label={t("library:selectInstance", { name: instance.name })}
        checked={checked}
        onChange={onToggle}
      />
    </span>
  ) : null;

  const frame = (
    <LatticeFrame hovered={hovered} focused={focused} selected={current || checked} signature={instance.id} />
  );
  const common = {
    className: cn(
      "vx-instance-card",
      view === "list" && "vx-instance-card--list",
      (current || checked) && "is-selected",
      running && "is-running",
    ),
    "data-instance-id": present ? instance.id : undefined,
    inert: !present || undefined,
    "data-view": view,
    "data-visual-owner": "lattice",
    "data-card-glow-host": "",
    "data-running": running || undefined,
    "data-preparing": preparing || undefined,
    "data-selecting": selectionMode || undefined,
    onMouseEnter: () => setHovered(true),
    onMouseLeave: () => setHovered(false),
    onFocus: (event: FocusEvent<HTMLElement>) => {
      if (event.target.matches(":focus-visible")) setFocused(true);
    },
    onBlur: (event: FocusEvent<HTMLElement>) => {
      if (!event.currentTarget.contains(event.relatedTarget)) setFocused(false);
    },
  };

  const identity = (
    <span className="vx-instance-card__identity">
      <InstanceIdentity instance={instance} crystallize={crystallizing} />
    </span>
  );
  const versionLine = (
    <>
      <span className="vx-instance-card__version">{versionType} {gameVersion}</span>
      <span className="vx-instance-card__loader">{loader}</span>
    </>
  );
  // This year's dates drop the year, so the date fits beside the playtime
  // instead of being cut to "2026年1…"; the full date is its title.
  // formatDate reads dates in UTC and defaults to dateStyle, which cannot mix with fields.
  const playedYear = new Date(playedDate).getUTCFullYear();
  const shortDate = formatDate(playedDate, i18n.language, playedYear === new Date().getUTCFullYear()
    ? { dateStyle: undefined, month: "short", day: "numeric" }
    : { dateStyle: undefined, year: "numeric", month: "short", day: "numeric" });
  const date = (
    <span className="vx-instance-card__date" title={t("library:lastPlayed")}>
      <Clock3 size={ICON.xs} aria-hidden="true" />
      <time dateTime={playedDate} title={formatDate(playedDate, i18n.language)}>{shortDate}</time>
    </span>
  );
  const playtimeNode = playtime ? (
    <span className="vx-instance-card__playtime" title={t("library:playtime")}>
      <Timer size={ICON.xs} aria-hidden="true" />
      <span>{playtime}</span>
    </span>
  ) : null;
  const weeks = (
    <span className="vx-instance-card__weeks" id={weeksId}>
      <PlayWeeks playDays={instance.playDays} />
    </span>
  );

  const body = view === "list" ? (
    <button
      type="button"
      className="vx-instance-card__select"
      aria-current={current ? "true" : undefined}
      aria-label={t("library:openInstance", { name: instance.name })}
      onClick={onActivate}
    >
      {identity}
      <span className="vx-instance-card__name" title={instance.name}>{instance.name}</span>
      <span className="vx-instance-card__loader">{loader}</span>
      <span className="vx-instance-card__version" title={versionTitle(instance, pclVersionLine(instance, t))}>{versionType} {gameVersion}</span>
      {playtimeNode}
      {date}
    </button>
  ) : (
    <button
      type="button"
      className="vx-instance-card__select"
      aria-current={current ? "true" : undefined}
      aria-label={t("library:openInstance", { name: instance.name })}
      aria-describedby={weeksId}
      onClick={onActivate}
    >
      {identity}
      {weeks}
      <span className="vx-instance-card__name" title={instance.name}>{instance.name}</span>
      <span className="vx-instance-card__versionline" title={versionTitle(instance, pclVersionLine(instance, t))}>
        {versionLine}
      </span>
      <span className="vx-instance-card__meta">
        {date}
        {playtimeNode}
      </span>
    </button>
  );

  return (
    <>
      <ExitTransformProbe
        present={present}
        target={exit.target}
        snapshot={exit.snapshot}
        leave={exit.leave}
        glideKey={layoutOrder}
      />
      <motion.article
        ref={exit.mergedRef}
        {...common}
        {...listGlide(layoutOrder, exit.leave)}
      >
        {frame}
        <CardGlow />
        {check}
        {body}
        {view === "list" ? (
          <span
            className="vx-instance-card__status-cell"
            aria-label={running ? t("library:running")
              : preparing ? t("library:preparing")
                : blocked ? issueText : undefined}
          >
            {status}
          </span>
        ) : null}
        {menu}
        {view === "grid" ? (
          <div className="vx-instance-card__footer">
            <span className="vx-instance-card__status-cell">{status}</span>
            <span className="vx-instance-card__actions">{actions}</span>
          </div>
        ) : (
          <div className="vx-instance-card__actions vx-instance-card__actions--list">{actions}</div>
        )}
      </motion.article>
    </>
  );
});

/** The whole PCL version line, then the raw version directory id when it adds anything. */
function versionTitle(instance: Pick<Instance, "versionId">, line: string): string {
  const id = instance.versionId.trim();
  return id && !line.includes(id) ? `${line} (${id})` : line;
}
