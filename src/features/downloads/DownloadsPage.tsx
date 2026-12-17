import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { AnimatePresence } from "motion/react";
import { Globe, Library, Pause, RefreshCw } from "lucide-react";
import { downloadKindRegistry } from "../../app/registry";
import { useViewState } from "../../app/viewState";
import { EmptyState } from "../../components/ui/Feedback";
import { PageHeader, PageShell } from "../../components/ui/PageShell";
import { LoadingStatus } from "../../components/ui/LoadingStatus";
import { LoadingSwap } from "../../components/ui/LoadingSwap";
import { Button, IconButton } from "../../components/ui/Button";
import { ErrorBanner } from "../../components/ui/ErrorSurface";
import { Notice } from "../../components/ui/Notice";
import { Collapse } from "../../components/ui/Collapse";
import { Fold } from "../../components/ui/Fold";
import { SectionHeading } from "../../components/ui/SectionHeading";
import { useConfirm } from "../../components/ui/ConfirmDialog";
import { Segmented } from "../../components/ui/Segmented";
import { SizeGlide } from "../../components/ui/SizeGlide";
import { ICON } from "../../design/icons";
import { MOTION } from "../../design/motion";
import { useMotionTier } from "../../design/useMotionTier";
import { formatBytes } from "../../i18n/format";
import { LumenHelpButton } from "../../components/LumenHelpButton";
import { CompletionFlight } from "../../visual/lattice/CompletionFlight";
import { LatticePlaceholder } from "../../visual/lattice/LatticePlaceholder";
import {
  TaskList,
  downloadTaskTitle,
  registeredLabel,
} from "./TaskList";
import {
  taskActions,
  visibleDownloadTasks,
  type DownloadTask,
  type DownloadTasksModel,
} from "./useDownloadTasks";
import { downloadErrorText, taskFailure } from "./taskText";
import "./downloads.css";

type HistoryFilter = "all" | "failed" | "completed";

export function DownloadsPage({ model, onNavigate, onFlightArrive }: {
  model: DownloadTasksModel;
  onNavigate?: (page: "discover" | "library") => void;
  onFlightArrive?: () => void;
}) {
  const { t, i18n } = useTranslation();
  const { tier } = useMotionTier();
  const confirm = useConfirm();
  const {
    active: modelActive, history: modelHistory, rates, busyTaskId, bulkBusy, loading, error,
    act, retryFailed, clearUnfinished, refresh,
  } = model;
  // Defense in depth: a snapshot from an older backend may still carry empty
  // character-preview rows. They never render, count, filter or clear.
  const active = visibleDownloadTasks(modelActive);
  const history = visibleDownloadTasks(modelHistory);
  const visibleTasks = visibleDownloadTasks(model.tasks);
  const totalTasks = visibleTasks.length;
  const attention = history.filter(task => task.status === "failed" || task.status === "interrupted");
  const [historyFilter, setHistoryFilter] = useViewState<HistoryFilter>("downloads.historyFilter", "all");
  const [historyLimit, setHistoryLimit] = useViewState("downloads.historyLimit", 30);
  const [notice, setNotice] = useState("");
  const [pausingAll, setPausingAll] = useState(false);
  const [reveal, setReveal] = useState<{ taskId: string; opens: boolean } | null>(null);
  // The tasks the history already had: only another one folds open in it.
  const listed = useRef(new Set(history.map(task => task.id)));
  useEffect(() => { listed.current = new Set(history.map(task => task.id)); });
  const historyPanel = useRef<HTMLElement | null>(null);
  const titleRef = useRef<HTMLHeadingElement>(null);
  const filteredHistory = historyFilter === "all" ? history : history.filter(task => task.status === historyFilter);
  const failedCount = history.filter(task => task.status === "failed").length;
  const retryableFailed = history.filter(task => task.status === "failed" && task.retryable).length;
  // Clearing the history removes every finished row; paused and interrupted rows can resume and stay.
  const clearable = history.filter(task => task.status === "completed" || task.status === "failed" || task.status === "cancelled").length;
  const runningTasks = active.filter(task => task.status === "running");
  const totalRate = runningTasks.reduce((sum, task) => {
    const rate = rates[task.id];
    return Number.isFinite(rate) && rate > 0 ? sum + rate : sum;
  }, 0);
  const busy = loading || busyTaskId !== null || bulkBusy;
  const errorText = error ? downloadErrorText(error, t, t("downloads:queueError")) : "";
  const summary = t("downloads:summary", { active: active.length, count: attention.length });

  useEffect(() => {
    if (!reveal) return;
    const show = () => {
      const rows = historyPanel.current?.querySelectorAll<HTMLElement>(".vx-task-row--history") ?? [];
      const row = Array.from(rows).find(candidate => candidate.dataset.taskId === reveal.taskId);
      row?.focus({ preventScroll: true });
      row?.scrollIntoView?.({ block: "center", behavior: tier === "full" ? "smooth" : "auto" });
      setReveal(null);
    };
    // While the history still opens to more rows, the page ends too early to scroll there.
    if (!reveal.opens || tier !== "full") return show();
    const timer = window.setTimeout(show, MOTION.glide.maxSeconds * 1000);
    return () => window.clearTimeout(timer);
  }, [reveal, tier]);

  async function pauseAllRunning() {
    if (pausingAll || busyTaskId !== null) return;
    setPausingAll(true);
    try {
      for (const task of runningTasks) await act(task, "pause");
    } finally {
      setPausingAll(false);
    }
  }

  async function retryAllFailed() {
    setNotice("");
    const result = await retryFailed();
    if (result) {
      setNotice(t("downloads:retryFailedNotice", {
        count: result.queued,
        skipped: result.skipped,
      }));
    }
  }

  async function clearHistory() {
    if (!await confirm(t("downloads:clearTitle", { count: clearable }), {
      tone: "danger",
      title: t("downloads:clearConfirmTitle"),
      confirmLabel: t("downloads:clearConfirmAction"),
    })) return;
    setNotice("");
    const result = await clearUnfinished();
    if (result) {
      setNotice(t("downloads:clearNotice", {
        count: result.tasks,
        bytes: formatBytes(result.bytes, i18n.language),
      }));
    }
  }

  /** Reveals the one history row that carries a task, whatever the current filter. */
  function showHistoryDetails(task: DownloadTask) {
    if (historyFilter !== "all") setHistoryFilter("all");
    const index = history.findIndex(item => item.id === task.id);
    if (index >= historyLimit) {
      setHistoryLimit(Math.max(30, Math.ceil((index + 1) / 30) * 30));
    }
    setReveal({ taskId: task.id, opens: historyFilter !== "all" || index >= historyLimit });
  }

  const listProps = {
    rates,
    busyTaskId,
    onAction: (
      task: Parameters<typeof act>[0],
      action: Parameters<typeof act>[1],
    ) => void act(task, action),
  };

  const hasTasks = totalTasks > 0;
  const showSkeleton = loading && totalTasks === 0;

  return (
    <PageShell className="vx-downloads-page">
      <PageHeader titleRef={titleRef} title={t("downloads:title")} description={summary}
        actions={hasTasks ? <>
          {runningTasks.length > 0 ? <Button variant="ghost" size="md" icon={<Pause size={ICON.md} />}
            loading={pausingAll} disabled={busyTaskId !== null || bulkBusy}
            onClick={() => void pauseAllRunning()}>{t("downloads:pauseAll")}</Button> : null}
          <IconButton label={t("downloads:refresh")} icon={<RefreshCw />}
            disabled={busy} onClick={() => void refresh()} />
        </> : undefined} />

      <Collapse open={Boolean(errorText)}>
        {errorText ? (
          <ErrorBanner className="vx-downloads-error" message={errorText} actions={
            <Button size="sm" variant="secondary" disabled={busy} onClick={() => void refresh()}>
              {t("common:actions.retry")}
            </Button>
          } />
        ) : null}
      </Collapse>
      <Collapse open={Boolean(notice)}>
        {notice ? (
          <Notice className="vx-downloads-notice" tone="success" live="status">{notice}</Notice>
        ) : null}
      </Collapse>
      <LoadingStatus active={showSkeleton} visuallyHidden>{t("common:status.loading")}</LoadingStatus>

      {/* The skeleton dissolves while the list or the empty state arrives under it. */}
      <LoadingSwap loading={showSkeleton} placeholder={
        <div className="vx-downloads-stack" aria-hidden="true">
          <div className="vx-panel vx-downloads-skeleton">
            <LatticePlaceholder active rows={3} variant="row" />
          </div>
          <div className="vx-panel vx-downloads-skeleton">
            <LatticePlaceholder active rows={5} variant="row" />
          </div>
        </div>
      }>
        {!loading && !hasTasks && !errorText ? (
          <div className="vx-panel vx-downloads-empty">
            <EmptyState
              variant="panel"
              graphic="tray"
              title={t("downloads:empty.title")}
              description={t("downloads:empty.description")}
              action={
                <div className="vx-action-row">
                  {/* The same icons as the Discover and Library entries in the navigation. */}
                  <Button variant="primary" icon={<Globe size={ICON.md} />} onClick={() => onNavigate?.("discover")}>
                    {t("downloads:empty.discover")}
                  </Button>
                  <Button variant="secondary" icon={<Library size={ICON.md} />} onClick={() => onNavigate?.("library")}>
                    {t("downloads:empty.installGame")}
                  </Button>
                </div>
              }
            />
          </div>
        ) : null}

        {hasTasks ? (
          <div className="vx-downloads-stack">
            <section
              className="vx-panel vx-task-section--active vx-downloads-active"
              aria-labelledby="downloads-active"
            >
              <SectionHeading
                id="downloads-active"
                title={t("downloads:active")}
                count={<span aria-label={t("downloads:activeCount", { count: active.length })}>{active.length}</span>}
                actions={totalRate > 0 ? <span className="vx-downloads-total-rate"
                  aria-label={t("downloads:totalSpeed", { rate: formatBytes(totalRate, i18n.language) })}>
                  {t("downloads:progress.rate", { rate: formatBytes(totalRate, i18n.language) })}
                </span> : undefined}
              />
              {/* The last card folds shut while the empty state opens under it, so the
                  panel goes straight to its new height. */}
              <div className="vx-downloads-active__body">
                <TaskList tasks={active} {...listProps} animateFirst />
                <AnimatePresence initial={false}>
                  {active.length ? null : (
                    <Fold key="empty">
                      <EmptyState
                        variant="inline"
                        title={t("downloads:empty.activeTitle")}
                        description={t("downloads:empty.activeDescription")}
                      />
                    </Fold>
                  )}
                </AnimatePresence>
              </div>
            </section>

            <AnimatePresence initial={false} onExitComplete={() => {
              // A retried task can leave the attention queue while its Retry
              // button owns focus; never strand focus on <body>.
              if (document.activeElement === document.body && titleRef.current?.isConnected) {
                titleRef.current.focus();
              }
            }}>
              {attention.length ? (
                <Fold key="downloads-attention" className="vx-downloads-attention-fold">
                  <section className="vx-downloads-attention" aria-labelledby="downloads-attention">
                    <SectionHeading
                      id="downloads-attention"
                      title={t("downloads:attention")}
                      count={<span aria-label={t("downloads:attentionCount", { count: attention.length })}>{attention.length}</span>}
                      actions={<>
                        {retryableFailed > 0 ? <Button size="sm" variant="secondary" disabled={busy}
                          onClick={() => void retryAllFailed()}>{t("downloads:retryFailed")}</Button> : null}
                        <LumenHelpButton
                          size="sm"
                          when={failedCount > 0}
                          label={t("shell:assistant.wake.askDownloads")}
                          reason={t("shell:assistant.wake.downloadsReason", { count: failedCount })}
                          prompt={t("shell:assistant.wake.downloadsPrompt", { count: failedCount })}
                        />
                      </>}
                    />
                    <div className="vx-downloads-attention__rows"><AnimatePresence initial={false}>
                      {attention.map(task => {
                        const kind = t(registeredLabel(downloadKindRegistry, task.kind), { ns: "downloads" });
                        const title = downloadTaskTitle(task, kind, t);
                        const canRetry = taskActions(task.status, task.retryable).includes("retry");
                        const cause = taskFailure(task, t, i18n.language);
                        return (
                          <Fold key={task.id}><Notice
                            className="vx-downloads-attention__row"
                            tone="danger"
                            live="off"
                            title={title}
                            data-attention-task-id={task.id}
                            actions={<>
                              {canRetry ? <Button size="sm" variant="secondary"
                                loading={busyTaskId === task.id} disabled={busyTaskId !== null || bulkBusy}
                                onClick={() => void act(task, "retry")}>{t("common:actions.retry")}</Button> : null}
                              <Button size="sm" variant="ghost"
                                aria-label={`${t("downloads:details")}: ${title}`}
                                onClick={() => showHistoryDetails(task)}>{t("downloads:details")}</Button>
                            </>}
                          >
                            <p className="vx-downloads-attention__cause">{cause}</p>
                          </Notice></Fold>
                        );
                      })}
                    </AnimatePresence></div>
                  </section>
                </Fold>
              ) : null}
            </AnimatePresence>

            <section
              ref={historyPanel}
              className="vx-panel vx-task-section--history vx-downloads-history"
              aria-labelledby="downloads-history"
            >
              <SectionHeading
                id="downloads-history"
                className="vx-downloads-history__heading"
                title={t("downloads:history")}
                count={<span aria-label={t("downloads:historyCount", { count: history.length })}>{history.length}</span>}
                actions={history.length ? <>
                  <Segmented semantic="toggle"
                    label={t("downloads:historyFilter")} value={historyFilter}
                    onChange={value => { setHistoryFilter(value); setHistoryLimit(30); }}
                    options={(["all", "completed", "failed"] as const).map(value => ({ value, label: t(`downloads:historyFilters.${value}`) }))} />
                  {clearable > 0 ? <Button size="sm" variant="ghost" tone="danger" disabled={busy}
                    onClick={() => void clearHistory()}>{t("downloads:clearUnfinished")}</Button> : null}
                </> : undefined}
              />
              <SizeGlide swapKey={historyFilter}>
                {filteredHistory.length ? (
                  <TaskList tasks={filteredHistory.slice(0, historyLimit)} {...listProps} isNew={task => !listed.current.has(task.id)} compact />
                ) : (
                  <div className="vx-downloads-history__empty">
                    <EmptyState
                      variant="inline"
                      title={t(history.length ? "downloads:empty.filteredTitle" : "downloads:empty.historyTitle")}
                      description={t(history.length ? "downloads:empty.filteredDescription" : "downloads:empty.historyDescription")}
                    />
                  </div>
                )}
                {filteredHistory.length > historyLimit ? (
                  <div className="vx-downloads-history__more">
                    <Button size="sm" variant="secondary"
                      onClick={() => setHistoryLimit(limit => limit + 30)}>{t("downloads:showMore")}</Button>
                  </div>
                ) : null}
              </SizeGlide>
            </section>
          </div>
        ) : null}
      </LoadingSwap>
      <CompletionFlight items={visibleTasks} enabled={tier === "full"} onArrive={onFlightArrive} />
    </PageShell>
  );
}
