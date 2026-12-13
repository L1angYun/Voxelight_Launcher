import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { History } from "lucide-react";
import { AnimatePresence, motion } from "motion/react";
import { Button } from "../../components/ui/Button";
import { useConfirm } from "../../components/ui/ConfirmDialog";
import { Notice } from "../../components/ui/Notice";
import { useToast } from "../../components/ui/ToastProvider";
import { ICON } from "../../design/icons";
import { MOTION, motionDuration } from "../../design/motion";
import { useMotionTier } from "../../design/useMotionTier";
import { normalizeError } from "../../lib/errors";
import { command, type Instance } from "../../lib/launcher";
import { RecoveryPaths, recoveryPathsOf, restoreFailureText } from "./restoreRecovery";
import type { BackupRecoveryPaths, RecoverInstanceRestoreResult } from "./types";

interface InterruptedInstance {
  instanceId: string;
  name: string;
  kind: "backup" | "packUpdate";
  /** Its folder is parked, so the library does not list it. */
  missing: boolean;
}

/**
 * Instances whose backup restore or modpack update was cut off. Such an
 * instance can be missing from the library, so its own page cannot be the only
 * place that offers the recovery.
 */
export function InterruptedInstances({ instances, onRecovered }: {
  /** The shown list: every refresh of it reads the interrupted ones again. */
  instances: readonly Instance[];
  onRecovered: () => Promise<unknown>;
}) {
  const { t } = useTranslation();
  const confirm = useConfirm();
  const { notify } = useToast();
  const { tier } = useMotionTier();
  const [loadFailed, setLoadFailed] = useState(false);
  const [items, setItems] = useState<InterruptedInstance[]>([]);
  const [pending, setPending] = useState<string | null>(null);
  const [failures, setFailures] = useState<Record<string, { text: string; paths?: BackupRecoveryPaths }>>({});
  const busy = useRef(false);
  const generation = useRef(0);

  const load = useCallback(async () => {
    const run = ++generation.current;
    try {
      const next = await command<InterruptedInstance[]>("list_interrupted_instances");
      if (run !== generation.current) return;
      setLoadFailed(false);
      setItems(Array.isArray(next) ? next : []);
    } catch {
      if (run === generation.current) setLoadFailed(true);
    }
  }, []);

  useEffect(() => {
    void load();
    return () => { generation.current += 1; };
  }, [instances, load]);

  async function recover(item: InterruptedInstance) {
    if (busy.current) return;
    busy.current = true;
    const packUpdate = item.kind === "packUpdate";
    try {
      if (!await confirm(t(packUpdate ? "library:modpackUpdate.recoverConfirm" : "library:backupRecoverConfirm", { name: item.name }))) return;
      setPending(item.instanceId);
      setFailures(({ [item.instanceId]: _, ...rest }) => rest);
      try {
        await command<RecoverInstanceRestoreResult>("recover_instance_restore", { instanceId: item.instanceId });
      } catch (cause) {
        const { code, params } = normalizeError(cause);
        setFailures((current) => ({
          ...current,
          [item.instanceId]: { text: restoreFailureText(code, params, t), paths: recoveryPathsOf(code, params) },
        }));
        return;
      }
      notify({
        id: "instance-recovered",
        message: t(packUpdate ? "library:modpackUpdate.recovered" : "library:backupRecovered"),
        kind: "success",
      });
      setItems((current) => current.filter((row) => row.instanceId !== item.instanceId));
      await Promise.all([onRecovered(), load()]);
    } finally {
      busy.current = false;
      setPending(null);
    }
  }

  const exit = {
    ...(tier === "full" ? { height: 0, paddingBottom: 0 } : {}),
    opacity: 0,
    transition: { duration: motionDuration(tier, "enter"), ease: MOTION.easeExit },
  };
  const rows = items.map((item) => {
    const failure = failures[item.instanceId];
    return (
      <motion.div
        key={item.instanceId}
        className="vx-library-interrupted__item"
        exit={exit}
      >
        <Notice
          tone="warning"
          title={t(item.kind === "packUpdate" ? "library:interruptedPackUpdate" : "library:interruptedBackup", { name: item.name })}
          actions={
            <Button
              variant="secondary"
              size="sm"
              icon={<History size={ICON.sm} />}
              loading={pending === item.instanceId}
              disabled={pending !== null}
              onClick={() => void recover(item)}
            >
              {t("library:interruptedRecover")}
            </Button>
          }
        >
          {item.missing ? <p>{t("library:interruptedMissing")}</p> : null}
        </Notice>
        {failure ? (
          <Notice tone="danger">
            <p>{failure.text}</p>
            {failure.paths ? <RecoveryPaths paths={failure.paths} /> : null}
          </Notice>
        ) : null}
      </motion.div>
    );
  });

  if (loadFailed) rows.unshift(
    <motion.div
      key="load-error"
      className="vx-library-interrupted__item"
      exit={exit}
    >
      <Notice tone="danger" actions={
        <Button variant="secondary" size="sm" onClick={() => void load()}>{t("common:actions.retry")}</Button>
      }>{t("library:interruptedReadFailed")}</Notice>
    </motion.div>,
  );

  // A recovered instance folds its notice away; without motion it is gone in the same render.
  return (
    <div className="vx-library-interrupted">
      {tier === "none" ? rows : <AnimatePresence initial={false}>{rows}</AnimatePresence>}
    </div>
  );
}
