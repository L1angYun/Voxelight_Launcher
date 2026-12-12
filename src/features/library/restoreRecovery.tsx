import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";
import type { BackupRecoveryPaths } from "./types";
import { errorText } from "./utils";

/** A failed restore or recovery in words; a modpack update goes through the same steps but is not a restore. */
export function restoreFailureText(code: string, params: Record<string, unknown>, t: TFunction): string {
  if (params.kind === "packUpdate") {
    if (code === "backup.restoreRecoveryRequired") return t("library:modpackUpdate.recoveryRequired");
    if (code === "backup.restoreRolledBack") return t("library:modpackUpdate.rolledBack");
  }
  return errorText(code, t, params);
}

/** The folders a failed restore left, when it names them. */
export function recoveryPathsOf(
  code: string,
  params: Record<string, unknown>,
  currentDirectory?: string,
): BackupRecoveryPaths | undefined {
  if (code !== "backup.restoreRecoveryRequired" && code !== "backup.restoreRolledBack") return undefined;
  const path = (key: string) => typeof params[key] === "string" ? params[key] as string : undefined;
  const current = path("currentDirectory") ?? currentDirectory;
  return current === undefined ? undefined : {
    currentDirectory: current,
    previousDirectory: path("previousDirectory"),
    restoredDirectory: path("restoredDirectory"),
    previousBackupId: path("previousBackupId"),
  };
}

export function RecoveryPaths({ paths }: { paths: BackupRecoveryPaths }) {
  const { t } = useTranslation();
  return (
    <ul className="vx-detail-paths">
      <li>{t("library:backupTargetPath", { path: paths.currentDirectory })}</li>
      {paths.previousDirectory ? <li>{t("library:backupOriginalPath", { path: paths.previousDirectory })}</li> : null}
      {paths.restoredDirectory ? <li>{t("library:backupStagedPath", { path: paths.restoredDirectory })}</li> : null}
      {paths.previousBackupId ? <li>{t("library:backupPreviousId", { id: paths.previousBackupId })}</li> : null}
    </ul>
  );
}
