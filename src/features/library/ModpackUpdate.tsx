import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Info } from "lucide-react";
import { ICON } from "../../design/icons";
import { command, type Instance } from "../../lib/launcher";
import { normalizeError } from "../../lib/errors";
import { Button } from "../../components/ui/Button";
import { useConfirm } from "../../components/ui/ConfirmDialog";
import { ExternalLink } from "../../components/ui/ExternalLink";
import { Notice } from "../../components/ui/Notice";
import { SectionHeading } from "../../components/ui/SectionHeading";
import { Select } from "../../components/ui/Select";
import type { ModpackUpdateCheck, PackConflictReason, PackUpdatePlan, PackUpdateResult } from "./types";
import { errorText, sizeText } from "./utils";
import { formatDate } from "../../i18n/format";

const unmanagedReasonKey: Record<NonNullable<ModpackUpdateCheck["reason"]>, string> = {
  noLock: "library:modpackUpdate.unmanaged.noLock",
  legacyLock: "library:modpackUpdate.unmanaged.legacyLock",
  noSource: "library:modpackUpdate.unmanaged.noSource",
  invalidLock: "library:modpackUpdate.unmanaged.invalidLock",
};

const conflictReasonKey: Record<PackConflictReason, string> = {
  userModified: "library:modpackUpdate.plan.conflictReason.userModified",
  userDeleted: "library:modpackUpdate.plan.conflictReason.userDeleted",
  userAdded: "library:modpackUpdate.plan.conflictReason.userAdded",
  userModifiedRemovedUpstream: "library:modpackUpdate.plan.conflictReason.userModifiedRemovedUpstream",
};

export function ModpackUpdate({
  instance,
  onChanged,
  onBackupsChanged,
  onRecoveryFault,
}: {
  instance: Instance;
  onChanged: () => Promise<void>;
  onBackupsChanged: () => Promise<void>;
  onRecoveryFault?: (instanceId: string, message: string) => void;
}) {
  const { t, i18n } = useTranslation();
  const confirm = useConfirm();
  const [check, setCheck] = useState<ModpackUpdateCheck | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [selectedVersionId, setSelectedVersionId] = useState("");
  const [includeOptional, setIncludeOptional] = useState(false);
  const [basePlan, setPlan] = useState<PackUpdatePlan | null>(null);
  const [choices, setChoices] = useState<Record<string, boolean>>({});
  const [regenerated, setRegenerated] = useState(false);
  const [appliedVersion, setAppliedVersion] = useState("");
  const [keptDirectory, setKeptDirectory] = useState("");

  const checkForUpdate = async (preserveApplied = false) => {
    setBusy(true);
    setError("");
    if (!preserveApplied) setAppliedVersion("");
    setPlan(null);
    setChoices({});
    setRegenerated(false);
    try {
      const result = await command<ModpackUpdateCheck>("check_modpack_update", { instanceId: instance.id });
      setCheck(result);
      setSelectedVersionId(result?.newer?.[0]?.id ?? "");
      setIncludeOptional(Boolean(result?.includeOptional));
    } catch (fault) {
      setCheck(null);
      const failure = normalizeError(fault);
      setError(errorText(failure.code, t, failure.params));
    } finally {
      setBusy(false);
    }
  };

  // The overview keys this component by instance id, so one check per instance
  // tells us whether a managed lock exists before the card is offered.
  useEffect(() => {
    void checkForUpdate();
  }, []);

  const updateFailureText = (failure: ReturnType<typeof normalizeError>) => {
    if (failure.params.kind === "packUpdate") {
      if (failure.code === "backup.restoreRecoveryRequired") return t("library:modpackUpdate.recoveryRequired");
      if (failure.code === "backup.restoreRolledBack") return t("library:modpackUpdate.rolledBack");
    }
    return errorText(failure.code, t, failure.params);
  };

  const loadPlan = async (versionId: string, optional: boolean, again: boolean) => {
    if (!versionId) return;
    setBusy(true);
    setError("");
    setAppliedVersion("");
    try {
      const result = await command<PackUpdatePlan>("plan_modpack_update", {
        instanceId: instance.id,
        newVersionId: versionId,
        includeOptional: optional,
      });
      setPlan(result);
      setChoices(Object.fromEntries(result.conflicts.map((conflict) => [conflict.path, false])));
      setRegenerated(again);
      setSelectedVersionId(versionId);
      setIncludeOptional(result.includeOptional);
    } catch (fault) {
      setPlan(null);
      setRegenerated(false);
      const failure = normalizeError(fault);
      setError(errorText(failure.code, t, failure.params));
    } finally {
      setBusy(false);
    }
  };

  const plan = basePlan && { ...basePlan };
  if (plan) {
    for (const conflict of plan.conflicts) {
      if (choices[conflict.path] !== true) continue;
      plan[conflict.action] += 1;
      plan.downloadBytes += conflict.downloadBytes;
    }
  }
  const manual = plan?.manual ?? [];
  const manualBlocksApply = manual.some((entry) => entry.conflict === false
    || (entry.conflict && choices[entry.path] === true));

  const applyUpdate = async () => {
    if (!plan || busy || manualBlocksApply
      || !await confirm(t("library:modpackUpdate.plan.confirm"), { tone: "danger" })) return;
    const approved = plan;
    void (async () => {
      setBusy(true);
      setError("");
      setAppliedVersion("");
      setKeptDirectory("");
      try {
        const result = await command<PackUpdateResult>("apply_modpack_update", {
          instanceId: instance.id,
          newVersionId: approved.to.versionId,
          includeOptional: approved.includeOptional,
          fingerprint: approved.fingerprint,
          choices: approved.conflicts.map((conflict) => ({
            path: conflict.path,
            useUpstream: choices[conflict.path] === true,
          })),
        });
        setPlan(null);
        setChoices({});
        setRegenerated(false);
        setAppliedVersion(approved.to.versionNumber);
        setKeptDirectory(result.previousDirectory ?? "");
        await onBackupsChanged();
        await onChanged();
        await checkForUpdate(true);
      } catch (fault) {
        const failure = normalizeError(fault);
        if (failure.code === "modpack.planChanged") {
          // The backup can be written before the final plan check.
          await onBackupsChanged();
          await loadPlan(approved.to.versionId, approved.includeOptional, true);
        } else {
          const message = updateFailureText(failure);
          setError(message);
          // The recovery action is part of the backup list, so read it before its dialog opens.
          await onBackupsChanged();
          if (failure.code === "backup.restoreRecoveryRequired" || failure.code === "backup.restoreRolledBack") {
            onRecoveryFault?.(instance.id, message);
          }
        }
      } finally {
        setBusy(false);
      }
    })();
  };

  const currentVersion = check?.current?.versionNumber ?? check?.current?.versionId ?? "—";
  const dependencyChange = plan?.dependencyChange;
  const dependencyEntries = dependencyChange
    ? [...new Set([...Object.keys(dependencyChange.from), ...Object.keys(dependencyChange.to)])]
        .filter((key) => dependencyChange.from[key] !== dependencyChange.to[key])
        .sort()
        .map((key) => ({ key, from: dependencyChange.from[key], to: dependencyChange.to[key] }))
    : [];

  return (
    <section className="vx-detail-section vx-modpack" aria-label={t("library:modpackUpdate.title")}>
      {check?.managed ? (
        <SectionHeading
          title={t("library:modpackUpdate.title")}
          actions={<Button variant="secondary" onClick={() => void checkForUpdate()} disabled={busy}>{t("library:checkUpdates")}</Button>}
        />
      ) : null}
      {!check && !error ? (
        <div className="vx-modpack__line">
          <p className="vx-modpack__hint">{t("library:workspace.modpackUnknown")}</p>
          <Button variant="ghost" size="sm" onClick={() => void checkForUpdate()} disabled={busy}>
            {t("library:checkUpdates")}
          </Button>
        </div>
      ) : null}
      {error ? (
        <Notice
          tone="danger"
          actions={<Button variant="secondary" size="sm" onClick={() => void checkForUpdate()}>{t("common:actions.retry")}</Button>}
        >
          {error}
        </Notice>
      ) : null}
      {appliedVersion ? (
        <Notice tone="success" live="status">
          {t("library:modpackUpdate.applied", { version: appliedVersion })}
        </Notice>
      ) : null}
      {appliedVersion && keptDirectory ? (
        <p className="vx-modpack__hint">{t("library:modpackUpdate.previousKept")} <span className="vx-path">{keptDirectory}</span></p>
      ) : null}
      {check && !check.managed ? (
        <p className="vx-modpack__line vx-modpack__hint" title={check.reason ? t(unmanagedReasonKey[check.reason]) : undefined}>
          <Info size={ICON.sm} aria-hidden="true" />
          <span>{t("library:workspace.modpackNotManaged")}</span>
        </p>
      ) : null}
      {check?.managed ? (
        <div className="vx-card vx-modpack__card">
          <div className="vx-modpack__head">
            <div>
              <strong>{t("library:workspace.modpackVersion", { version: currentVersion })}</strong>
              <small>{t("library:modpackUpdate.title")}</small>
            </div>
            {check.newer.length ? (
              <span className="vx-modpack__badge">{t("library:workspace.updateAvailable", { count: check.newer.length })}</span>
            ) : null}
          </div>
          {check.newer.length === 0 ? (
            <p>{t("library:modpackUpdate.upToDate", { version: currentVersion })}</p>
          ) : (
            <div className="vx-modpack__update">
              {check.currentMissing ? <p className="vx-modpack__hint">{t("library:modpackUpdate.currentMissingChoose")}</p> : null}
              <div className="vx-action-row">
                <Select
                  aria-label={t("library:modpackUpdate.versionToInstall")}
                  value={selectedVersionId}
                  onChange={(value) => {
                    setSelectedVersionId(value);
                    setPlan(null);
                    setChoices({});
                    setRegenerated(false);
                  }}
                  disabled={busy}
                  options={check.newer.map((version) => ({
                    value: version.id,
                    label: version.versionNumber,
                    metadata: formatDate(version.datePublished, i18n.language),
                  }))}
                />
                <Button
                  variant="secondary"
                  disabled={busy || !selectedVersionId}
                  onClick={() => void loadPlan(selectedVersionId, includeOptional, false)}
                >
                  {t("library:modpackUpdate.showPlan")}
                </Button>
              </div>
              <div className="vx-check-grid">
                <label>
                  <input
                    type="checkbox"
                    checked={includeOptional}
                    disabled={busy}
                    onChange={(event) => {
                      setIncludeOptional(event.target.checked);
                      setPlan(null);
                      setChoices({});
                      setRegenerated(false);
                    }}
                  />
                  {t("library:modpackUpdate.includeOptional")}
                </label>
              </div>
              {plan ? (
                <div className="vx-modpack__plan" data-update-plan>
                  <h3>{t("library:modpackUpdate.plan.title")}</h3>
                  {regenerated ? <Notice tone="info" live="status">{t("library:modpackUpdate.plan.regenerated")}</Notice> : null}
                  <p>{t("library:modpackUpdate.plan.fromTo", { from: plan.from.versionNumber, to: plan.to.versionNumber })}</p>
                  <p>
                    {t("library:modpackUpdate.plan.counts", {
                      added: plan.add,
                      replaced: plan.replace,
                      removed: plan.remove,
                      unchanged: plan.unchanged,
                    })}
                  </p>
                  <p>{t("library:modpackUpdate.plan.downloadSize", { size: sizeText(plan.downloadBytes, i18n.language) })}</p>
                  {manual.length ? (
                    <Notice tone="warning" live="off">
                      <p>{t("library:modpackUpdate.plan.manual")}</p>
                      <ul>
                        {manual.map((entry) => (
                          <li className="vx-path" key={entry.path}>
                            <span>{entry.target}</span>
                            <ExternalLink url={entry.projectUrl}>{t("library:manualDownload")}</ExternalLink>
                            {entry.conflict ? <span>{t("library:modpackUpdate.plan.manualIfChosen")}</span> : null}
                          </li>
                        ))}
                      </ul>
                    </Notice>
                  ) : null}
                  {dependencyChange ? (
                    <div>
                      <p>{t("library:modpackUpdate.plan.dependencyChange")}</p>
                      <ul>
                        {dependencyEntries.map((entry) => (
                          <li key={entry.key}>
                            {t("library:modpackUpdate.plan.dependencyEntry", {
                              key: entry.key,
                              from: entry.from ?? "—",
                              to: entry.to ?? "—",
                            })}
                          </li>
                        ))}
                      </ul>
                    </div>
                  ) : null}
                  {plan.droppedIntents.length ? (
                    <div>
                      <p>{t("library:modpackUpdate.plan.droppedIntents")}</p>
                      <ul>{plan.droppedIntents.map((path) => <li className="vx-path" key={path}>{path}</li>)}</ul>
                    </div>
                  ) : null}
                  {plan.kept.length ? (
                    <div>
                      <p>{t("library:modpackUpdate.plan.kept")}</p>
                      <ul>{plan.kept.map((path) => <li className="vx-path" key={path}>{path}</li>)}</ul>
                    </div>
                  ) : null}
                  {plan.optionalRemoved.length ? (
                    <div>
                      <p>{t("library:modpackUpdate.plan.optionalRemoved")}</p>
                      <ul>{plan.optionalRemoved.map((path) => <li className="vx-path" key={path}>{path}</li>)}</ul>
                    </div>
                  ) : null}
                  <p>{t("library:modpackUpdate.plan.skipped", { count: plan.skipped.length })}</p>
                  {plan.conflicts.length ? (
                    <div>
                      <p>{t("library:modpackUpdate.plan.conflicts")}</p>
                      <p>{t("library:modpackUpdate.plan.conflictHint")}</p>
                      <ul>
                        {plan.conflicts.map((conflict) => (
                          <li className="vx-path" key={conflict.path}>
                            <span>{conflict.path}</span>
                            <span>{t(conflictReasonKey[conflict.reason])}</span>
                            <label>
                              <input
                                type="checkbox"
                                data-conflict-path={conflict.path}
                                checked={choices[conflict.path] === true}
                                disabled={busy}
                                onChange={(event) => setChoices((previous) => ({
                                  ...previous,
                                  [conflict.path]: event.target.checked,
                                }))}
                              />
                              {t("library:modpackUpdate.plan.useUpstream")}
                            </label>
                          </li>
                        ))}
                      </ul>
                    </div>
                  ) : null}
                  <Button variant="primary" disabled={busy || manualBlocksApply} onClick={applyUpdate}>
                    {t("library:modpackUpdate.plan.apply")}
                  </Button>
                </div>
              ) : null}
            </div>
          )}
        </div>
      ) : null}
    </section>
  );
}
