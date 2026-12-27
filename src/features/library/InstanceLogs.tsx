import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { assistantTarget } from "../../lib/assistantTarget";
import { pickLauncherPath } from "../../lib/nativePaths";
import { copyText } from "../../lib/clipboard";
import { command } from "../../lib/launcher";
import { useLauncher } from "../../app/controller/LauncherProvider";
import { normalizeError } from "../../lib/errors";
import { Copy, ExternalLink, RefreshCw } from "lucide-react";
import { Button, IconButton } from "../../components/ui/Button";
import { Dialog } from "../../components/ui/Dialog";
import { EmptyState } from "../../components/ui/Feedback";
import { LogMinimap } from "../../components/ui/LogMinimap";
import { Notice } from "../../components/ui/Notice";
import { Collapse } from "../../components/ui/Collapse";
import { LumenHelpButton } from "../../components/LumenHelpButton";
import { PageToolbar } from "../../components/ui/PageToolbar";
import { SearchField } from "../../components/ui/SearchField";
import { Segmented } from "../../components/ui/Segmented";
import { ICON } from "../../design/icons";
import { PatchedLwjglLearnMore } from "../lwjgl/PatchedLwjgl";
import { diagnosisText } from "./diagnosis";
import { errorText } from "./utils";
import type { Diagnosis, GameLog, GameLogLine } from "./types";
import "./game-log.css";

type LogLevelFilter = "all" | "warn" | "error";
const GAME_LOG_REFRESH_MS = 3000;

const GameLogRows = memo(function GameLogRows({ lines }: { lines: readonly GameLogLine[] }) {
  const { t } = useTranslation();
  return lines.map((line, index) => (
    <div className="vx-game-log__line" data-level={line.level} key={`${line.time ?? ""}-${index}`}>
      <span className="vx-game-log__time">{line.time ?? ""}</span>
      <span className="vx-game-log__level" data-level={line.level}>{t(`library:gameLogLevel.${line.level}`)}</span>
      {line.thread ? <span className="vx-game-log__thread">{line.thread}</span> : null}
      <span className="vx-game-log__message">{line.message}</span>
    </div>
  ));
});

export function InstanceLogs({ versionId, instanceId, report = 0, onReportTaken }: {
  versionId: string;
  instanceId?: string;
  /** Set when someone came here for a crash report: it opens by itself, once per number. */
  report?: number;
  /** Called with that number once its answer is here. */
  onReportTaken?: (report: number) => void;
}) {
  const { t } = useTranslation();
  const { data, running = [], lastGameId, run } = useLauncher();
  const [gameLog, setGameLog] = useState<GameLog | null>(null);
  const [logLoading, setLogLoading] = useState(true);
  const [logError, setLogError] = useState("");
  const [notice, setNotice] = useState<{ tone: "success" | "danger"; text: string } | null>(null);
  const [search, setSearch] = useState("");
  const [level, setLevel] = useState<LogLevelFilter>("all");
  const [scrollState, setScrollState] = useState({ top: 0, span: 1 });
  const [result, setResult] = useState<{ gameId: string | undefined; answer: Diagnosis | null } | null>(null);
  const [diagnosisOpen, setDiagnosisOpen] = useState(false);
  const [analyzing, setAnalyzing] = useState(false);
  const [analysisError, setAnalysisError] = useState("");
  const [exported, setExported] = useState<{ tone: "success" | "danger"; text: string } | null>(null);
  const rootRef = useRef<HTMLDivElement>(null);
  const linesRef = useRef<HTMLDivElement>(null);
  const scrollFrame = useRef<number | null>(null);
  const pendingJump = useRef<number | null>(null);
  const logRequest = useRef(0);
  const refreshLog = useRef<() => void>(() => {});
  const analysis = useRef(0);
  const mounted = useRef(false);

  const gameId = running.find((game) => instanceId
    ? game.instanceId === instanceId
    : game.instanceId == null && game.versionId === versionId)?.gameId;
  const sessionId = lastGameId?.(versionId, instanceId);

  const loadGameLog = useCallback(async () => {
    const request = ++logRequest.current;
    setLogLoading(true);
    try {
      const next = await command<GameLog | null>("read_game_log", { versionId, instanceId });
      if (request !== logRequest.current) return;
      setGameLog(next);
      setLogError("");
    } catch (cause) {
      if (request !== logRequest.current) return;
      setLogError(normalizeError(cause).code);
    } finally {
      if (request === logRequest.current) setLogLoading(false);
    }
  }, [instanceId, versionId]);

  useEffect(() => {
    setSearch("");
    setLevel("all");
    setNotice(null);
  }, [loadGameLog]);

  useEffect(() => {
    setGameLog(null);
    setLogError("");
    let timer: number | undefined;
    let reading = false;
    let disposed = false;
    const read = async () => {
      if (disposed || reading) return;
      window.clearTimeout(timer);
      reading = true;
      await loadGameLog();
      reading = false;
      if (!disposed && gameId && !document.hidden) {
        timer = window.setTimeout(read, GAME_LOG_REFRESH_MS);
      }
    };
    const visibility = () => {
      window.clearTimeout(timer);
      if (!document.hidden) void read();
    };
    refreshLog.current = read;
    if (gameId) document.addEventListener("visibilitychange", visibility);
    if (!gameId || !document.hidden) void read();
    else setLogLoading(false);
    return () => {
      disposed = true;
      logRequest.current += 1;
      document.removeEventListener("visibilitychange", visibility);
      window.clearTimeout(timer);
    };
  }, [loadGameLog, gameId, sessionId]);

  useEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; logRequest.current += 1; analysis.current += 1; };
  }, []);

  // A new start makes the diagnosis of the last one stale, also one still on its way.
  // The same start can also gain final Java evidence when it ends.
  const latestGame = gameId ?? sessionId;
  // A restart and an old reply can share a render, before the effect invalidates the request.
  const currentResult = result?.gameId === latestGame ? result : null;
  const diagnosis = currentResult?.answer;
  useEffect(() => {
    if (!latestGame) return;
    analysis.current += 1;
    setAnalyzing(false);
    setAnalysisError("");
    setResult(null);
    setDiagnosisOpen(false);
  }, [latestGame]);

  const searchedLines = useMemo(() => {
    const query = search.trim().toLocaleLowerCase();
    return (gameLog?.lines ?? []).filter((line) => !query
      || line.message.toLocaleLowerCase().includes(query)
      || (line.thread ?? "").toLocaleLowerCase().includes(query));
  }, [gameLog, search]);

  const counts = useMemo(() => ({
    all: searchedLines.length,
    warn: searchedLines.filter((line) => line.level === "warn").length,
    error: searchedLines.filter((line) => line.level === "error").length,
  }), [searchedLines]);

  const visibleLines = useMemo(
    () => level === "all" ? searchedLines : searchedLines.filter((line) => line.level === level),
    [level, searchedLines],
  );
  const visibleLevels = useMemo(() => visibleLines.map((line) => line.level), [visibleLines]);
  // Before latest.log exists, the only line the launcher can supply is the patched LWJGL disclosure.
  const hasLaunchDisclosure = gameLog?.path === null && gameLog.lines[0]?.level === "info";
  const hasError = useMemo(() => (gameLog?.lines ?? []).some((line) => line.level === "error"), [gameLog]);

  const syncScrollState = useCallback(() => {
    const node = linesRef.current;
    if (!node) return;
    const maxScroll = Math.max(0, node.scrollHeight - node.clientHeight);
    const span = node.scrollHeight > 0 ? Math.min(1, node.clientHeight / node.scrollHeight) : 1;
    const top = maxScroll > 0 ? node.scrollTop / maxScroll : 0;
    setScrollState((current) =>
      Math.abs(current.top - top) < 0.005 && Math.abs(current.span - span) < 0.005
        ? current
        : { top, span },
    );
  }, []);

  useEffect(() => {
    syncScrollState();
  }, [syncScrollState, visibleLines.length]);

  useEffect(() => () => {
    if (scrollFrame.current !== null) window.cancelAnimationFrame(scrollFrame.current);
  }, []);

  function scheduleScrollSync() {
    if (scrollFrame.current !== null) return;
    scrollFrame.current = window.requestAnimationFrame(() => {
      scrollFrame.current = null;
      const jump = pendingJump.current;
      pendingJump.current = null;
      const node = linesRef.current;
      if (node && jump !== null) {
        const maxScroll = Math.max(0, node.scrollHeight - node.clientHeight);
        node.scrollTop = jump * maxScroll;
      }
      syncScrollState();
    });
  }

  function jumpToFraction(fraction: number) {
    pendingJump.current = fraction;
    scheduleScrollSync();
  }

  const copyLog = async () => {
    const text = (gameLog?.lines ?? []).map((line) => [line.time, line.level, line.thread, line.message].filter(Boolean).join(" ")).join("\n");
    if (!text) return;
    const copied = await copyText(text);
    setNotice({ tone: copied ? "success" : "danger", text: t(copied ? "common:errorPanel.copied" : "common:errorPanel.copyFailed") });
  };

  // The game's own logs, not the launcher's: they sit in this instance's folder.
  const openLogs = () => void run("folder.open", () => command("open_folder", { kind: "gameLogs", versionId, instanceId }));

  const analyze = async (arriving = 0) => {
    const request = ++analysis.current;
    setAnalyzing(true);
    setAnalysisError("");
    setExported(null);
    // An earlier answer must not stand in for this one when it fails.
    setResult(null);
    try {
      const answer = await command<Diagnosis | null>("diagnose_instance", { versionId, instanceId });
      if (request !== analysis.current) return;
      setResult({ gameId: latestGame, answer });
      // Nobody pressed Analyse here, so a window with nothing in it would only cover the log.
      if (arriving && (!answer || answer.topic === "empty")) return;
      // A drawer or tab on its way out is only a picture of itself: a window would cover what comes next.
      if (rootRef.current?.closest(".vx-section-panel[inert], .vx-detail-drawer-layer[data-state='closing']")) return;
      setDiagnosisOpen(true);
    } catch (cause) {
      if (request === analysis.current) setAnalysisError(normalizeError(cause).code);
    } finally {
      if (request === analysis.current) setAnalyzing(false);
      // The full page can take the drawer's place before the answer is here. Then its own logs ask again.
      if (arriving && mounted.current) onReportTaken?.(arriving);
    }
  };

  const previousRunning = useRef(gameId);
  const analyzeRef = useRef(analyze);
  analyzeRef.current = analyze;
  useEffect(() => {
    const ended = previousRunning.current;
    previousRunning.current = gameId;
    // Native exit follows the last Java write. Replace any still-visible or
    // pending analysis from this run, including a reply that arrives later.
    if (ended && !gameId && sessionId === ended && (analyzing || diagnosisOpen) && !report) {
      void analyzeRef.current();
    }
  }, [gameId, sessionId, analyzing, diagnosisOpen, report]);
  useEffect(() => {
    if (report) void analyzeRef.current(report);
  }, [report]);

  const exportReport = async () => {
    if (!diagnosis) return;
    setExported(null);
    try {
      const outputPath = await pickLauncherPath("diagnostics", `minecraft-${versionId}-diagnostics.txt`);
      if (!outputPath) return;
      await command("export_diagnostics", { versionId, instanceId, reviewHash: diagnosis.reviewHash, outputPath });
      setExported({ tone: "success", text: t("library:notice.diagnosticsExported") });
    } catch (cause) {
      setExported({ tone: "danger", text: errorText(normalizeError(cause).code, t) });
    }
  };

  const filters = [
    { value: "all" as const, label: t("library:gameLogFilterAll", { count: counts.all }) },
    { value: "warn" as const, label: t("library:gameLogFilterWarnings", { count: counts.warn }) },
    { value: "error" as const, label: t("library:gameLogFilterErrors", { count: counts.error }) },
  ];
  const finding = diagnosis?.finding;
  // The other texts name the file themselves.
  const file = finding?.file !== finding?.subject && diagnosis?.topic !== "brokenConfig" ? finding?.file : undefined;
  const loaderLines = finding?.items?.length ? (
    <section className="vx-logs__quote">
      <h3>{t("library:diagnosisLoaderLines")}</h3>
      <ul>{finding.items.map((line, index) => <li key={index}>{line}</li>)}</ul>
    </section>
  ) : null;

  return (
    <div className="vx-logs" ref={rootRef}>
      <PageToolbar
        className="vx-logs__toolbar"
        label={t("library:gameLog")}
        search={<SearchField
          label={t("library:gameLogSearch")}
          placeholder={t("library:gameLogSearchPlaceholder")}
          value={search}
          onChange={setSearch}
          registerCtrlF
          shortcutPriority={4}
        />}
        filters={<Segmented semantic="toggle" label={t("library:gameLogLevelFilter")} value={level} options={filters} onChange={setLevel} className="vx-logs__levels" />}
        secondary={<>
          <Button variant="secondary" size="sm" icon={<Copy size={ICON.sm} />} disabled={!gameLog?.lines.length} onClick={() => void copyLog()}>{t("library:workspace.copyLog")}</Button>
          <Button variant="ghost" size="sm" onClick={openLogs}>{t("library:openLogs")}</Button>
          <Button variant="ghost" size="sm" disabled={analyzing} loading={analyzing} onClick={() => void analyze()}>{t("library:workspace.analyzeLastError")}</Button>
          <LumenHelpButton
            instanceId={instanceId}
            instanceName={data?.instances.find(item => item.id === instanceId)?.name}
            when={Boolean(diagnosis && diagnosis.kind !== "empty") || hasLaunchDisclosure || hasError}
            label={t("shell:assistant.wake.askLogs")}
            reason={t("shell:assistant.wake.logReason", { target: instanceId ?? versionId })}
            prompt={t("shell:assistant.wake.logPrompt", { target: assistantTarget(instanceId) })}
          />
          <IconButton label={t("library:refresh")} icon={<RefreshCw />} disabled={logLoading} onClick={() => refreshLog.current()} />
        </>}
      />
      <Collapse open={Boolean(logError)}>
        {logError ? (
          <Notice tone="danger" actions={<Button variant="secondary" size="sm" onClick={() => refreshLog.current()}>{t("common:actions.retry")}</Button>}>
            {errorText(logError, t)}
          </Notice>
        ) : null}
      </Collapse>
      <Collapse open={Boolean(notice)}>
        {notice ? <Notice tone={notice.tone} live="status">{notice.text}</Notice> : null}
      </Collapse>
      <Collapse open={Boolean(analysisError)}>
        {analysisError ? (
          <Notice tone="danger" actions={<Button variant="secondary" size="sm" loading={analyzing} onClick={() => void analyze()}>{t("common:actions.retry")}</Button>}>
            {errorText(analysisError, t)}
          </Notice>
        ) : null}
      </Collapse>

      {/* Lines without a file: the launcher's own header before Minecraft opened its log. */}
      {gameLog?.lines.length ? (
        <div className="vx-game-log__viewport">
          <div ref={linesRef} className="vx-game-log__lines" role="log" tabIndex={0} data-focus-mode="inset" aria-label={t("library:gameLog")} onScroll={scheduleScrollSync}>
            <GameLogRows lines={visibleLines} />
          </div>
          {visibleLines.length >= 12 ? (
            <LogMinimap
              levels={visibleLevels}
              scrollFraction={scrollState.top}
              viewportFraction={scrollState.span}
              onJump={jumpToFraction}
            />
          ) : null}
        </div>
      ) : gameLog?.path ? (
        <div className="vx-panel">
          <EmptyState title={t("library:workspace.noLog")} description={t("library:gameLogEmptyDescription")}
            action={<Button variant="ghost" onClick={openLogs}>{t("library:openLogs")}</Button>} />
        </div>
      ) : logLoading ? (
        <p className="sr-only" role="status">{t("common:status.loading")}</p>
      ) : !logError ? (
        <div className="vx-panel">
          <EmptyState title={t("library:workspace.noLog")} description={t("library:gameLogEmptyDescription")}
            action={<Button variant="ghost" onClick={openLogs}>{t("library:openLogs")}</Button>} />
        </div>
      ) : null}

      {visibleLines.length === 0 && gameLog?.lines.length ? (
        <p className="vx-logs__no-match">{t("library:gameLogNoMatch")}</p>
      ) : null}

      <Dialog
        open={diagnosisOpen && currentResult !== null}
        onOpenChange={(open) => { if (!open) setDiagnosisOpen(false); }}
        title={diagnosis ? diagnosisText(diagnosis, "title", t) : t("library:noDiagnosisYet")}
        description={diagnosis ? diagnosisText(diagnosis, "reason", t) : t("library:noDiagnosisDescription")}
        footer={<>
          <Button variant="ghost" onClick={() => setDiagnosisOpen(false)}>{t("common:actions.close")}</Button>
          {diagnosis ? <Button variant="secondary" icon={<ExternalLink size={ICON.md} />} onClick={() => void exportReport()}>{t("library:exportDiagnostics")}</Button> : null}
        </>}
      >
        {diagnosis ? (
          <div className="vx-logs__diagnosis">
            {file ? <p className="vx-logs__file">{t("library:diagnosisFile", { file })}</p> : null}
            {/* Here the loader's lines are the answer. Elsewhere they are the evidence. */}
            {diagnosis.topic === "loaderAdvice" ? loaderLines : null}
            <ul className="vx-logs__advice">
              <li>{diagnosisText(diagnosis, "firstSuggestion", t)}</li>
              {diagnosis.topic !== "empty" ? <li>{diagnosisText(diagnosis, "secondSuggestion", t)}</li> : null}
            </ul>
            {diagnosis.topic !== "loaderAdvice" ? loaderLines : null}
            {diagnosis.patchedLwjgl ? (
              <div className="vx-logs__lwjgl">
                <p>{t("settings:patchedLwjgl.diagnosis", { version: diagnosis.patchedLwjgl.version })} <PatchedLwjglLearnMore /></p>
                <p className="vx-logs__lwjgl-hash">{t("settings:patchedLwjgl.sha256", { sha256: diagnosis.patchedLwjgl.sha256 })}</p>
              </div>
            ) : null}
            {diagnosis.excerpt ? (
              <details>
                <summary>{t("library:logExcerpt")}</summary>
                <pre>{diagnosis.excerpt}</pre>
              </details>
            ) : null}
            {exported ? <Notice tone={exported.tone} live={exported.tone === "danger" ? "alert" : "status"}>{exported.text}</Notice> : null}
          </div>
        ) : null}
      </Dialog>
    </div>
  );
}
