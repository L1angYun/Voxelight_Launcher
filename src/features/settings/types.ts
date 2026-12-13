import type { Config, Instance } from "../../lib/launcher";

export interface SettingsSectionProps {
  config: Config;
  /** Applies the edit to the shared draft; the page's auto-save controller keeps it. */
  onChange: (next: Config) => void;
  onPersisted: (next: Config) => Promise<void>;
  onPersistedPatch: (patch: Partial<Config>) => Promise<void>;
  onError: (cause: unknown) => void;
  onNotice: (code: string, params?: Record<string, unknown>) => void;
  /** Reload launcher data after an action that registers an instance. */
  onReload?: () => Promise<void>;
  /** Registered instances, used by Game's override list. */
  instances?: Instance[];
  /** Current instance name, when Settings was opened from an instance. */
  scopeName?: string;
  /** Opens Library's game-folder rail (PCL model). */
  onOpenLibrary?: () => void;
  /** Opens one instance's settings (drawer) from the override list. */
  onOpenInstance?: (instanceId: string, tab: "settings") => void;
}
