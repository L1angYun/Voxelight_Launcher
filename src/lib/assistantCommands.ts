/**
 * listProfiles returns config.profiles and statuses joined by id. Use the
 * selected profile's revision for edits and tests. Replace both lists from
 * the mutation result. Only offer status.allowed and label Auto with
 * status.defaultLabel. Pass a route and model together to test a draft.
 * No reply includes a key. A duplicate always starts without one.
 */
import { command } from "./launcher";
import type {
  AssistantConnectionReport, AssistantModelList, Effort, ModelProfile, ProfileList,
  ProfileRef, ProfileTarget, Route,
} from "./assistantTypes";

type Change =
  | { kind: "create"; name: string }
  | { kind: "clearLegacy" }
  | (ProfileRef & (
    | { kind: "duplicate" | "rename"; name: string }
    | { kind: "delete"; replacement?: string }
    | { kind: "setDefault" | "clearKey" }
    | { kind: "update"; route: Route; model: string; thinking: Effort; reuseKey: boolean }
    | { kind: "saveKey"; secret: string; expectedOrigin: string; route?: Route; model?: string }
    | { kind: "confirmLegacy"; expectedOrigin: string }
  ));

const ref = ({ id, revision }: ProfileRef) => ({ id, revision });
const edit = (change: Change) => command<ProfileList>("edit_assistant_profile", { change });

export const listProfiles = () => command<ProfileList>("list_assistant_profiles");
export const createProfile = (name: string) => edit({ kind: "create", name });
export const renameProfile = (p: ProfileRef, name: string) => edit({ kind: "rename", ...ref(p), name });
export const duplicateProfile = (p: ProfileRef, name: string) => edit({ kind: "duplicate", ...ref(p), name });
export const deleteProfile = (p: ProfileRef, replacement?: string) => edit({ kind: "delete", ...ref(p), replacement });
export const setDefaultProfile = (p: ProfileRef) => edit({ kind: "setDefault", ...ref(p) });
export const updateProfile = (p: Omit<ModelProfile, "name">, reuseKey = false) =>
  edit({ kind: "update", ...ref(p), route: p.route, model: p.model, thinking: p.thinking, reuseKey });
export const saveProfileKey = (p: ProfileTarget, expectedOrigin: string, secret: string) =>
  edit({ kind: "saveKey", ...ref(p), route: p.route, model: p.model, expectedOrigin, secret });
export const clearProfileKey = (p: ProfileRef) => edit({ kind: "clearKey", ...ref(p) });
export const confirmLegacyKey = (p: ProfileRef, expectedOrigin: string) =>
  edit({ kind: "confirmLegacy", ...ref(p), expectedOrigin });
export const clearLegacyKey = () => edit({ kind: "clearLegacy" });
const draft = (p: ProfileTarget) => ({ ...ref(p), route: p.route, model: p.model });
export const listProfileModels = (p: ProfileTarget) =>
  command<AssistantModelList>("list_assistant_models", { target: draft(p) });
export const testProfileConnection = (p: ProfileTarget) =>
  command<AssistantConnectionReport>("test_assistant_connection", { target: draft(p) });
