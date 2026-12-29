import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties } from "react";
import { useTranslation } from "react-i18next";
import { Check } from "lucide-react";
import { Button } from "../../components/ui/Button";
import { Dialog } from "../../components/ui/Dialog";
import { ErrorBanner } from "../../components/ui/ErrorSurface";
import { LoadingStatus } from "../../components/ui/LoadingStatus";
import { SearchField } from "../../components/ui/SearchField";
import { Select } from "../../components/ui/Select";
import { ICON } from "../../design/icons";
import { formatNumber } from "../../i18n/format";
import { errorText, loaderDisplayName } from "../../lib/formatters";
import type { ResourceProject } from "../../lib/launcher";
import { filterSupportRows } from "./modSupport";
import type { ModSupportRow, ResourceSource } from "./types";
import type { DiscoverLoaderFilter } from "./useDiscover";
import { useModSupport } from "./useModSupport";
import { instancesFitting, MOD_LOADERS, type FittableInstance } from "./versionFits";
import "./modSupport.css";

export function ModSupportDialog({ source, project, instances, onApply, onClose }: {
  source: ResourceSource;
  project?: ResourceProject;
  instances: readonly FittableInstance[];
  onApply?: (version: string, loader: DiscoverLoaderFilter, rows: readonly ModSupportRow[]) => void;
  onClose: () => void;
}) {
  const { t, i18n } = useTranslation();
  const [query, setQuery] = useState("");
  const [loader, setLoader] = useState<DiscoverLoaderFilter>("");
  const support = useModSupport(source, project?.project_id);
  const list = useRef<HTMLUListElement>(null);
  useLayoutEffect(() => {
    if (list.current && project) list.current.scrollTop = 0;
  }, [query, loader, project]);
  // Retain a snapshot for the exit transition while invalidating pending requests.
  const snapshot = useRef<{ project: ResourceProject; support: typeof support; query: string; loader: DiscoverLoaderFilter } | undefined>(undefined);
  if (project) snapshot.current = { project, support, query, loader };
  useEffect(() => { setQuery(""); setLoader(""); }, [source, project?.project_id]);
  const view = snapshot.current;
  if (!view) return null;
  const { rows, loading, error, retry, hasMore, limited, loadMore, loadingMore, moreError } = view.support;
  const visible = filterSupportRows(rows, view.query, view.loader);
  const options = [
    { value: "", label: t("discover:anyLoader") },
    ...MOD_LOADERS.map(value => ({ value, label: loaderDisplayName(value, t) })),
  ];
  const separator = /^(?:zh|ja)/i.test(i18n.language) ? "、" : ", ";
  const title = t("discover:support.title", { name: view.project.title });
  return (
    <Dialog className="vx-mod-support" open={Boolean(project)} onOpenChange={open => { if (!open) onClose(); }}
      title={title} description={t("discover:support.hint")} glide={false}>
      <div className="vx-mod-support__filters">
        <SearchField label={t("discover:support.search")} placeholder={t("discover:support.placeholder")}
          value={view.query} onChange={setQuery} shortcutPriority={1} />
        <Select aria-label={t("library:loader")} value={view.loader} options={options}
          onChange={value => setLoader(value as DiscoverLoaderFilter)} />
      </div>
      <LoadingStatus active={loading}>{t("common:status.loading")}</LoadingStatus>
      {error ? <ErrorBanner message={errorText(error, t)}
        actions={<Button size="sm" onClick={retry}>{t("common:actions.retry")}</Button>} /> : null}
      {!loading && !error ? <>
        <div className="vx-mod-support__status" role="status">
          {rows.length ? <span>{t("discover:support.count", {
            shown: formatNumber(visible.length, i18n.language), total: formatNumber(rows.length, i18n.language),
          })}</span> : null}
          {hasMore ? <span>{t("discover:support.partial")}</span> : limited ? <span>{t("discover:support.limited")}</span> : null}
          {!rows.length && !hasMore && !limited ? <span>{t("discover:support.unavailable")}</span> : null}
        </div>
        {rows.length ? <ul className="vx-mod-support__list" aria-label={title} ref={list}
          style={{ "--vx-support-rows": Math.min(rows.length, 10) } as CSSProperties}>
          {!visible.length ? <li className="vx-mod-support__empty">{t("discover:support.noMatch")}</li> : null}
          {visible.map(({ gameVersion, loaders }) => {
            // A Fabric instance is not a match when the user is looking at Quilt.
            const fits = instancesFitting({ gameVersions: [gameVersion], loaders: view.loader ? [view.loader] : loaders }, instances, "mod");
            const filterLabel = [gameVersion, view.loader && loaderDisplayName(view.loader, t)].filter(Boolean).join(" + ");
            return <li className="vx-mod-support__row" key={gameVersion} data-game-version={gameVersion}>
              <strong>{gameVersion}</strong>
              <div className="vx-mod-support__metadata">
                <div className="vx-mod-support__loaders">
                  {loaders.length ? loaders.map(value => <span data-loader={value} key={value}
                    className={value === view.loader ? "is-selected" : undefined}>{loaderDisplayName(value, t)}</span>)
                    : <span>{t("discover:support.unspecified")}</span>}
                </div>
                {fits.length ? <span className="vx-mod-support__local"
                  title={t("discover:support.localNames", { names: fits.map(item => item.name).join(separator) })}>
                  <Check size={ICON.sm} aria-hidden="true" />{t("discover:support.local")}
                </span> : null}
              </div>
              {onApply ? <Button variant="secondary" size="sm" data-apply-version={gameVersion}
                aria-label={t("discover:support.applyNamed", { version: filterLabel })}
                onClick={() => onApply(gameVersion, view.loader, rows)}>{t("discover:support.apply")}</Button> : null}
            </li>;
          })}
        </ul> : null}
        {moreError ? <ErrorBanner message={errorText(moreError, t)}
          actions={<Button size="sm" data-support-more onClick={loadMore}>{t("common:actions.retry")}</Button>} />
          : hasMore ? <Button size="sm" data-support-more disabled={loadingMore} onClick={loadMore}>
            {loadingMore ? t("common:status.loading") : t("discover:support.more")}
          </Button> : null}
      </> : null}
    </Dialog>
  );
}
