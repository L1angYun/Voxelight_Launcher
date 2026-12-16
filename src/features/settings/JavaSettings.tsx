import { useEffect, useId, useRef, useState, type FocusEvent, type KeyboardEvent } from "react";
import { useTranslation } from "react-i18next";
import { Check, Search } from "lucide-react";
import { command, type JavaRuntime } from "../../lib/launcher";
import { Button } from "../../components/ui/Button";
import { Segmented } from "../../components/ui/Segmented";
import { ICON } from "../../design/icons";
import { MemoryOverviewHint } from "./MemoryOverviewHint";
import { PatchedLwjglLearnMore } from "../lwjgl/PatchedLwjgl";
import { SettingsFieldError } from "./FieldFeedback";
import type { SettingsSectionProps } from "./types";

export function JavaSettings({ config, onChange, onError, onNotice }: SettingsSectionProps) {
  const { t } = useTranslation();
  const javaPathId = useId();
  const javaResultsId = useId();
  const lwjglId = useId();
  const lwjglHintId = useId();
  const javaPathInput = useRef<HTMLInputElement>(null);
  const detectButton = useRef<HTMLButtonElement>(null);
  const optionButtons = useRef<Array<HTMLButtonElement | null>>([]);
  const closeTimer = useRef<number | undefined>(undefined);
  const [found, setFound] = useState<JavaRuntime[]>([]);
  const [busy, setBusy] = useState(false);
  const [resultsOpen, setResultsOpen] = useState(false);
  const [activeIndex, setActiveIndex] = useState(0);

  // The listbox is non-modal; opening it moves focus to the active runtime so
  // arrow keys, Home and End work without leaving the field.
  useEffect(() => {
    if (!resultsOpen) return;
    optionButtons.current[activeIndex]?.focus();
  }, [activeIndex, resultsOpen]);

  useEffect(() => () => window.clearTimeout(closeTimer.current), []);

  function closeResults(returnFocus: boolean) {
    setResultsOpen(false);
    if (returnFocus) detectButton.current?.focus();
  }

  function selectRuntime(java: JavaRuntime) {
    onChange({ ...config, javaPath: java.path });
    setResultsOpen(false);
    javaPathInput.current?.focus();
  }

  async function detect() {
    setBusy(true);
    try {
      const result = await command<JavaRuntime[]>("detect_java");
      setFound(result);
      onNotice(result.length ? "javaDetected" : "javaNotFound", { count: result.length });
      // Disabling Detect while it runs can leave focus on the document.
      const focus = document.activeElement;
      if (!result.length || (focus !== document.body && focus !== detectButton.current)) {
        setResultsOpen(false);
        return;
      }
      const selected = result.findIndex((entry) => entry.path === config.javaPath);
      setActiveIndex(selected >= 0 ? selected : 0);
      setResultsOpen(true);
    } catch (cause) {
      setResultsOpen(false);
      onError(cause);
    } finally {
      setBusy(false);
    }
  }

  function onPickerBlur(event: FocusEvent<HTMLDivElement>) {
    const picker = event.currentTarget;
    // Let Tab move focus before the options unmount; a removed option would
    // otherwise drop focus on <body>.
    window.clearTimeout(closeTimer.current);
    closeTimer.current = window.setTimeout(() => {
      if (!picker.contains(document.activeElement)) setResultsOpen(false);
    }, 0);
  }

  function onPathKeyDown(event: KeyboardEvent<HTMLInputElement>) {
    if (event.key === "Escape" && resultsOpen) {
      event.preventDefault();
      closeResults(false);
    }
  }

  function onOptionKeyDown(event: KeyboardEvent<HTMLButtonElement>, index: number) {
    if (event.key === "Escape") {
      event.preventDefault();
      closeResults(true);
      return;
    }
    let next: number | undefined;
    if (event.key === "ArrowDown") next = (index + 1) % found.length;
    else if (event.key === "ArrowUp") next = (index - 1 + found.length) % found.length;
    else if (event.key === "Home") next = 0;
    else if (event.key === "End") next = found.length - 1;
    else if (event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      selectRuntime(found[index]);
      return;
    }
    if (next === undefined) return;
    event.preventDefault();
    setActiveIndex(next);
    optionButtons.current[next]?.focus();
  }

  return (
    <div className="vx-settings-section">
      <header><h2>{t("settings:section.java")}</h2><p>{t("settings:javaDescription")}</p></header>
      <section className="vx-settings-group">
        <h3>{t("settings:javaGroup.runtime")}</h3>
        <div className="vx-settings-labelled" data-settings-target="java-executable">
          <label htmlFor={javaPathId}>{t("settings:fields.javaPath")}</label>
          <div className="vx-settings-java-picker" onBlur={onPickerBlur}>
            <span className="vx-settings-input-action">
              <input
                ref={javaPathInput}
                id={javaPathId}
                aria-label={t("settings:fields.javaPath")}
                value={config.javaPath}
                placeholder={t("settings:java.auto")}
                onChange={(event) => {
                  setResultsOpen(false);
                  onChange({ ...config, javaPath: event.target.value });
                }}
                onKeyDown={onPathKeyDown}
              />
              <Button
                ref={detectButton}
                variant="secondary"
                data-settings-target="java-detect"
                icon={<Search size={15} />}
                loading={busy}
                aria-haspopup="listbox"
                aria-expanded={resultsOpen}
                aria-controls={resultsOpen ? javaResultsId : undefined}
                onClick={() => void detect()}
              >
                {t("settings:java.detect")}
              </Button>
            </span>
            {resultsOpen && found.length ? (
              <div
                id={javaResultsId}
                className="vx-settings-java-results"
                role="listbox"
                aria-label={t("settings:java.results")}
              >
                {found.map((java, index) => {
                  const selected = config.javaPath === java.path;
                  return (
                    <button
                      key={java.path}
                      ref={(node) => { optionButtons.current[index] = node; }}
                      type="button"
                      role="option"
                      aria-selected={selected}
                      tabIndex={index === activeIndex ? 0 : -1}
                      className="vx-settings-java-option"
                      title={java.path}
                      onClick={() => selectRuntime(java)}
                      onKeyDown={(event) => onOptionKeyDown(event, index)}
                    >
                      <span className="vx-settings-java-option__name">Java {java.major}</span>
                      <small className="vx-settings-java-option__path">{java.path}</small>
                      {selected ? <Check size={ICON.sm} aria-hidden="true" /> : null}
                    </button>
                  );
                })}
              </div>
            ) : null}
          </div>
        </div>
        <label data-settings-target="java-jvm-arguments">
          {t("settings:fields.jvmArguments")}
          <input className="vx-mono" aria-label={t("settings:fields.jvmArguments")} value={config.jvmArguments} onChange={(event) => onChange({ ...config, jvmArguments: event.target.value })} />
        </label>
        <label className="vx-settings-check" data-settings-target="java-auto-download">
          <input type="checkbox" aria-label={t("settings:fields.javaAutoDownload")} checked={config.javaAutoDownload} onChange={(event) => onChange({ ...config, javaAutoDownload: event.target.checked })} />
          <span>{t("settings:fields.javaAutoDownload")}<small>{t("settings:java.autoDescription")}</small></span>
        </label>
        {/* Not one label: the link inside it opens the explanation, not the switch. */}
        <div className="vx-settings-check" data-settings-target="java-patched-lwjgl">
          <input id={lwjglId} type="checkbox" aria-label={t("settings:fields.usePatchedLwjgl")} aria-describedby={lwjglHintId}
            checked={config.usePatchedLwjgl} onChange={(event) => onChange({ ...config, usePatchedLwjgl: event.target.checked })} />
          <span>
            <label htmlFor={lwjglId}>{t("settings:fields.usePatchedLwjgl")}</label>
            <small><span id={lwjglHintId}>{t("settings:patchedLwjgl.hint")}</span> <PatchedLwjglLearnMore /></small>
          </span>
        </div>
      </section>
      <section className="vx-settings-group">
        <h3>{t("settings:javaGroup.memory")}</h3>
        <div className="vx-settings-labelled" data-settings-target="java-memory-mode">
          <span>{t("settings:memory.mode")}</span>
          <Segmented semantic="toggle" label={t("settings:memory.mode")} value={config.memoryMode ?? "manual"}
            options={[{ value: "auto", label: t("settings:memory.auto") }, { value: "manual", label: t("settings:memory.manual") }]}
            onChange={(memoryMode) => onChange({ ...config, memoryMode })} />
        </div>
        <MemoryOverviewHint />
        <div className="vx-settings-fields">
          <label data-settings-target="java-max-memory">
            {t("settings:fields.maxMemory")}
            <input aria-label={t("settings:fields.maxMemory")} type="number" min={512} max={65536} step={512} disabled={config.memoryMode === "auto"} value={config.maxMemoryMb} onChange={(event) => onChange({ ...config, maxMemoryMb: Number(event.target.value) })} />
            <SettingsFieldError target="java-max-memory" />
          </label>
          <label data-settings-target="java-initial-memory">
            {t("settings:memory.initial")}
            <input aria-label={t("settings:memory.initial")} type="number" min={256} max={65536}
              value={config.minMemoryMb ?? ""} onChange={(event) => onChange({ ...config,
                minMemoryMb: event.target.value === "" ? null : Number(event.target.value),
              })} />
            <SettingsFieldError target="java-initial-memory" />
            <small>{t("settings:memory.initialHint")}</small>
          </label>
        </div>
      </section>
    </div>
  );
}
