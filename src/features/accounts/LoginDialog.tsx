import { useEffect, useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { openUrl } from "@tauri-apps/plugin-opener";
import { command, desktop, type Account, type Config } from "../../lib/launcher";
import { LauncherError } from "../../lib/errors";
import {
  cancelled,
  waitForMicrosoftLogin,
  type AuthlibLogin,
  type AuthlibProfile,
  type DeviceLogin,
  type DevicePoll,
} from "../../components/accountLogin";
import { Dialog } from "../../components/ui/Dialog";
import { Button } from "../../components/ui/Button";
import { Collapse } from "../../components/ui/Collapse";
import { Notice } from "../../components/ui/Notice";
import { ExternalLink } from "../../components/ui/ExternalLink";
import { SectionPanel } from "../../components/ui/SectionPanel";
import { Segmented } from "../../components/ui/Segmented";
import { StatusMark } from "../../components/ui/StatusMark";
import { accountErrorText } from "./utils";

type LoginTab = "microsoft" | "offline" | "authlib";
interface ActiveLogin {
  controller: AbortController;
  /** What cancels this attempt natively: its session, or the attempt itself while its first request runs. */
  sessionId?: string;
}

/** minecraft.net sends the visitor on to the store page in their own language. */
const MINECRAFT_STORE_URL = "https://www.minecraft.net/store/minecraft-java-bedrock-edition-pc";

export function LoginDialog({
  open,
  onOpenChange,
  config,
  builtinClientId,
  hasMicrosoftAccount,
  onChanged,
  onSignedIn,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  config: Config;
  builtinClientId: boolean;
  /** Until one is added, the offline method points to where the game is sold. */
  hasMicrosoftAccount: boolean;
  onChanged: () => Promise<void>;
  /** Called once a sign-in has been saved, with the id of the account it produced or replaced. */
  onSignedIn?: (accountId: string) => void;
}) {
  const { t } = useTranslation();
  const [tab, setTab] = useState<LoginTab>("microsoft");
  const [clientId, setClientId] = useState(config.microsoftClientId || "");
  const [savedClientId, setSavedClientId] = useState(config.microsoftClientId || "");
  const [offlineName, setOfflineName] = useState("");
  const [server, setServer] = useState("");
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [device, setDevice] = useState<DeviceLogin | null>(null);
  const [profiles, setProfiles] = useState<AuthlibProfile[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [remaining, setRemaining] = useState(0);
  const [retryAfter, setRetryAfter] = useState(0);
  const active = useRef<ActiveLogin | null>(null);
  const mounted = useRef(true);
  // Accounts and the account menu each keep a dialog of their own in the page.
  const ids = useId();
  const deadline = useRef(0);
  const callbacks = useRef({ onChanged, onOpenChange, onSignedIn });
  callbacks.current = { onChanged, onOpenChange, onSignedIn };

  function cancelActive() {
    const previous = active.current;
    active.current = null;
    previous?.controller.abort();
    if (previous?.sessionId) {
      void command("cancel_auth_login", { sessionId: previous.sessionId }).catch(() => {});
    }
  }

  function resetAttempt() {
    cancelActive();
    setBusy(false);
    setDevice(null);
    setProfiles([]);
    setError("");
    setNotice("");
    setPassword("");
  }

  function close() {
    resetAttempt();
    callbacks.current.onOpenChange(false);
  }

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      cancelActive();
    };
  }, []);

  useEffect(() => {
    setClientId(config.microsoftClientId || "");
    setSavedClientId(config.microsoftClientId || "");
  }, [config.microsoftClientId]);
  useEffect(() => {
    if (open) return;
    resetAttempt();
    // The name can be an email address, and its account may be removed later.
    setUsername("");
  }, [open]);

  useEffect(() => {
    if (!device) return;
    const tick = () => setRemaining(Math.max(0, Math.ceil((deadline.current - Date.now()) / 1000)));
    tick();
    const timer = setInterval(tick, 1000);
    return () => clearInterval(timer);
  }, [device]);

  function report(cause: unknown) {
    if (mounted.current) setError(accountErrorText(cause, t));
  }

  function newAttempt(): ActiveLogin {
    resetAttempt();
    const attempt = { controller: new AbortController() };
    active.current = attempt;
    setBusy(true);
    return attempt;
  }

  function isCurrent(attempt: ActiveLogin) {
    return mounted.current && active.current === attempt && !attempt.controller.signal.aborted;
  }

  /** The launcher has saved the account by now, whether or not this attempt still owns the dialog. */
  async function finished(attempt: ActiveLogin, accountId?: string) {
    if (accountId) callbacks.current.onSignedIn?.(accountId);
    if (!isCurrent(attempt)) {
      await callbacks.current.onChanged().catch(() => {});
      return;
    }
    // There is nothing left to cancel natively. The attempt keeps the dialog
    // until the new list is read, so no other one can start under it.
    attempt.sessionId = undefined;
    setDevice(null);
    setProfiles([]);
    setBusy(true);
    try {
      await callbacks.current.onChanged();
      if (isCurrent(attempt)) close();
    } catch (cause) {
      fail(attempt, cause);
    }
  }

  function fail(attempt: ActiveLogin, cause: unknown) {
    if (!isCurrent(attempt)) return;
    cancelActive();
    setBusy(false);
    setDevice(null);
    setProfiles([]);
    if (!(cause instanceof DOMException && cause.name === "AbortError")) report(cause);
  }

  function changeTab(next: LoginTab) {
    if (next === tab) return;
    resetAttempt();
    setTab(next);
  }

  async function saveClientId() {
    if (!clientId.trim()) {
      report(new LauncherError("auth.clientIdRequired"));
      return;
    }
    setBusy(true);
    setError("");
    setNotice("");
    try {
      await command("save_config", { preserveAppearance: true, config: { ...config, microsoftClientId: clientId.trim() } });
      if (mounted.current) setSavedClientId(clientId.trim());
      await callbacks.current.onChanged();
      if (mounted.current) setNotice(t("accounts:notice.clientIdSaved"));
    } catch (cause) {
      report(cause);
    } finally {
      if (mounted.current) setBusy(false);
    }
  }

  async function restoreBuiltin() {
    if (!builtinClientId || busy) return;
    setBusy(true);
    setError("");
    setNotice("");
    try {
      await command("save_config", { preserveAppearance: true, config: { ...config, microsoftClientId: "" } });
      if (mounted.current) {
        setClientId("");
        setSavedClientId("");
      }
      await callbacks.current.onChanged();
      if (mounted.current) setNotice(t("accounts:notice.builtinRestored"));
    } catch (cause) {
      report(cause);
    } finally {
      if (mounted.current) setBusy(false);
    }
  }

  async function startMicrosoft() {
    if (!clientId.trim() && !builtinClientId) {
      report(new LauncherError("auth.clientIdRequired"));
      return;
    }
    const attempt = newAttempt();
    try {
      if (clientId.trim() !== savedClientId.trim()) {
        await command("save_config", { preserveAppearance: true, config: { ...config, microsoftClientId: clientId.trim() } });
        if (!isCurrent(attempt)) throw cancelled();
        setSavedClientId(clientId.trim());
        await callbacks.current.onChanged();
      }
      const result = await command<DeviceLogin>("begin_microsoft_login");
      attempt.sessionId = result.sessionId;
      if (!isCurrent(attempt)) {
        void command("cancel_auth_login", { sessionId: result.sessionId }).catch(() => {});
        return;
      }
      deadline.current = Date.now() + result.expiresIn * 1000;
      setDevice(result);
      const account = await waitForMicrosoftLogin(
        result,
        async (sessionId) => {
          const answer = await command<DevicePoll>("poll_microsoft_login", { sessionId });
          // A sign-in approved while it was being cancelled is saved all the same.
          if (answer.status === "complete" && !isCurrent(attempt)) await finished(attempt, answer.account?.id);
          return answer;
        },
        attempt.controller.signal,
        {
          deadline: deadline.current,
          onBackoff: (seconds) => {
            if (isCurrent(attempt)) setRetryAfter(seconds);
          },
        },
      );
      await finished(attempt, account.id);
    } catch (cause) {
      fail(attempt, cause);
    }
  }

  async function addOffline() {
    if (!/^[A-Za-z0-9_]{3,16}$/.test(offlineName.trim())) {
      report(new LauncherError("auth.offlineNameInvalid"));
      return;
    }
    const attempt = newAttempt();
    try {
      await command("add_offline_account", { username: offlineName.trim() });
      await finished(attempt);
    } catch (cause) {
      fail(attempt, cause);
    }
  }

  async function loginAuthlib() {
    const attempt = newAttempt();
    const enteredPassword = password;
    setPassword("");
    // A server with one player answers with a finished sign-in and no session,
    // so closing the dialog has to be able to name the request itself.
    const attemptId = crypto.randomUUID();
    attempt.sessionId = attemptId;
    try {
      const result = await command<AuthlibLogin>("login_authlib", {
        server: server.trim(),
        username: username.trim(),
        password: enteredPassword,
        profileId: null,
        attemptId,
      });
      attempt.sessionId = result.sessionId ?? undefined;
      if (!isCurrent(attempt)) {
        if (result.status === "complete") await finished(attempt, result.account?.id);
        else if (result.sessionId) void command("cancel_auth_login", { sessionId: result.sessionId }).catch(() => {});
        return;
      }
      if (result.status === "complete" && result.account) {
        await finished(attempt, result.account.id);
      } else if (result.status === "selectProfile" && result.sessionId && result.profiles.length) {
        setProfiles(result.profiles);
        setBusy(false);
      } else {
        throw new LauncherError("auth.invalidResponse");
      }
    } catch (cause) {
      if (attempt.sessionId === attemptId) attempt.sessionId = undefined;
      fail(attempt, cause);
    }
  }

  async function chooseProfile(profileId: string) {
    const attempt = active.current;
    if (!attempt?.sessionId || !isCurrent(attempt)) return;
    setBusy(true);
    setError("");
    try {
      const account = await command<Pick<Account, "id"> | null>("select_authlib_profile", { sessionId: attempt.sessionId, profileId });
      await finished(attempt, account?.id);
    } catch (cause) {
      fail(attempt, cause);
    }
  }

  function cancelDevice() {
    cancelActive();
    setDevice(null);
    setBusy(false);
    setNotice(t("accounts:notice.loginCancelled"));
  }

  async function copyCode() {
    if (!device) return;
    try {
      if (!navigator.clipboard) throw new Error("clipboard unavailable");
      await navigator.clipboard.writeText(device.userCode);
      setError("");
      setNotice(t("accounts:notice.codeCopied"));
    } catch {
      setNotice("");
      setError(t("shell:external.copyFailed"));
    }
  }

  async function openVerification() {
    if (!device) return;
    try {
      if (!desktop) {
        const parsed = new URL(device.verificationUri);
        if (parsed.protocol !== "https:") throw new Error("HTTPS required");
        window.open(device.verificationUri, "_blank", "noopener,noreferrer");
      } else {
        await openUrl(device.verificationUri);
      }
    } catch {
      setError(t("shell:external.openFailed"));
    }
  }

  const hasOverride = Boolean(savedClientId.trim());
  const showSave = !builtinClientId || hasOverride || clientId.trim() !== savedClientId.trim();
  const offlineValid = /^[A-Za-z0-9_]{3,16}$/.test(offlineName.trim());
  const authlibValid = Boolean(server.trim() && username.trim() && password);
  const clientIdField = (
    <label className="vx-account-login__field">
      <span>{t(builtinClientId ? "accounts:microsoft.clientIdOptional" : "accounts:microsoft.clientId")}</span>
      <input
        aria-label={t(builtinClientId ? "accounts:microsoft.clientIdOptional" : "accounts:microsoft.clientId")}
        value={clientId}
        onChange={(event) => setClientId(event.target.value)}
        placeholder="xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx"
        autoComplete="off"
        disabled={busy}
      />
    </label>
  );

  const footer = tab === "microsoft" ? (device ? (
    <>
      <Button variant="ghost" onClick={cancelDevice}>{t("accounts:microsoft.cancel")}</Button>
      <Button variant="secondary" onClick={() => void copyCode()}>{t("accounts:microsoft.copyCode")}</Button>
      <Button variant="primary" onClick={() => void openVerification()}>{t("accounts:microsoft.openVerification")}</Button>
    </>
  ) : (
    <>
      {showSave ? (
        <Button variant="secondary" disabled={busy || !clientId.trim()} onClick={() => void saveClientId()}>
          {t("accounts:microsoft.saveClientId")}
        </Button>
      ) : null}
      {builtinClientId && hasOverride ? (
        <Button variant="ghost" disabled={busy} onClick={() => void restoreBuiltin()}>{t("accounts:microsoft.useBuiltin")}</Button>
      ) : null}
      <Button variant="ghost" disabled={busy} onClick={close}>{t("common:actions.cancel")}</Button>
      <Button variant="primary" loading={busy} disabled={!builtinClientId && !clientId.trim()} onClick={() => void startMicrosoft()}>
        {t("accounts:microsoft.start")}
      </Button>
    </>
  )) : tab === "offline" ? (
    <>
      <Button variant="ghost" disabled={busy} onClick={close}>{t("common:actions.cancel")}</Button>
      <Button
        variant="primary"
        loading={busy}
        type="button"
        disabled={busy || !offlineValid}
        onClick={() => void addOffline()}
      >
        {t("accounts:offline.submit")}
      </Button>
    </>
  ) : profiles.length ? (
    <Button variant="ghost" disabled={busy} onClick={resetAttempt}>{t("accounts:authlib.cancelProfile")}</Button>
  ) : (
    <>
      <Button variant="ghost" disabled={busy} onClick={close}>{t("common:actions.cancel")}</Button>
      <Button
        variant="primary"
        loading={busy}
        type="button"
        disabled={busy || !authlibValid}
        onClick={() => void loginAuthlib()}
      >
        {t("accounts:authlib.submit")}
      </Button>
    </>
  );

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => { if (!next) close(); }}
      title={t("accounts:loginTitle")}
      description={t("accounts:loginDescription")}
      closeLabel={t("common:actions.close")}
      className="vx-login-dialog"
      footer={footer}
    >
      <Segmented<LoginTab>
        semantic="tabs"
        fill
        label={t("accounts:loginMethods")}
        value={tab}
        onChange={changeTab}
        className="vx-account-login-tabs"
        idPrefix={`${ids}-method`}
        panelId={(id) => `${ids}-panel-${id}`}
        activation={device ? "manual" : "automatic"}
        options={(["microsoft", "offline", "authlib"] as const).map(value => ({
          value,
          label: t(`accounts:method.${value}`),
        }))}
      />
      <Collapse open={Boolean(error)}>
        {error ? <Notice tone="danger" className="vx-account-login__error">{error}</Notice> : null}
      </Collapse>
      <Collapse open={Boolean(notice)}>
        {notice ? <p className="vx-account-login__notice" role="status">{notice}</p> : null}
      </Collapse>

      <SectionPanel
        selectionKey={`${tab}:${device ? "device" : profiles.length ? "profiles" : "form"}`}
        role="tabpanel"
        id={`${ids}-panel-${tab}`}
        aria-labelledby={`${ids}-method-${tab}`}
        className="vx-account-login__panel"
      >
        {tab === "microsoft" ? (
          <>
            <ol className="vx-account-login-steps">
              <li className="vx-account-login-step" data-state={device ? "done" : "current"}>
                <span className="vx-account-login-step__index" aria-hidden="true">1</span>
                <div className="vx-account-login-step__body">
                  <h3>{t("accounts:microsoft.steps.app")}</h3>
                  {!device ? (
                    <div className="vx-account-login__app">
                      {builtinClientId ? (
                        <>
                          <p className="vx-account-login__help" role="status">
                            {t(hasOverride ? "accounts:microsoft.customActive" : "accounts:microsoft.builtinActive")}
                          </p>
                          <details open={hasOverride} className="vx-account-client-override">
                            <summary>{t("accounts:microsoft.customOverride")}</summary>
                            {clientIdField}
                          </details>
                        </>
                      ) : clientIdField}
                      {!builtinClientId ? (
                        <p className="vx-account-login__help">{t("accounts:microsoft.clientIdHelp")}</p>
                      ) : null}
                    </div>
                  ) : null}
                </div>
              </li>
              <li className="vx-account-login-step" data-state={device ? "current" : "next"}>
                <span className="vx-account-login-step__index" aria-hidden="true">2</span>
                <div className="vx-account-login-step__body">
                  <h3>{t("accounts:microsoft.steps.code")}</h3>
                  {device ? (
                    <div className="vx-account-device">
                      <p>{t("accounts:microsoft.deviceInstruction")}</p>
                      <strong className="vx-well vx-account-device__code">{device.userCode}</strong>
                      <code className="vx-account-device__uri">{device.verificationUri}</code>
                      <p className="sr-only" role="status">
                        {t(remaining > 0 && remaining <= 60 ? "accounts:microsoft.expiresSoon" : "accounts:microsoft.waitingStatus")}
                      </p>
                      <p className="vx-account-device__waiting" role="timer" aria-live="off">
                        <StatusMark state="busy" size="sm" />
                        <span>{t("accounts:microsoft.waiting", {
                          minutes: Math.floor(remaining / 60),
                          seconds: String(remaining % 60).padStart(2, "0"),
                          interval: retryAfter || device.interval,
                        })}</span>
                      </p>
                    </div>
                  ) : null}
                </div>
              </li>
              <li className="vx-account-login-step" data-state="next">
                <span className="vx-account-login-step__index" aria-hidden="true">3</span>
                <div className="vx-account-login-step__body">
                  <h3>{t("accounts:microsoft.steps.approve")}</h3>
                </div>
              </li>
            </ol>
            <p className="vx-account-login__help">{t("accounts:microsoft.description")}</p>
          </>
        ) : null}

        {tab === "offline" ? (
          <form
            className="vx-account-login__form"
            onSubmit={(event) => {
              event.preventDefault();
              void addOffline();
            }}
          >
            <p className="vx-account-login__help">{t("accounts:offline.description")}</p>
            {!hasMicrosoftAccount ? <Notice live="off" className="vx-account-login__purchase">
              {t("accounts:offline.purchase")}{" "}
              <ExternalLink url={MINECRAFT_STORE_URL} desktop={desktop}>{t("accounts:offline.purchaseLink")}</ExternalLink>
            </Notice> : null}
            <label className="vx-account-login__field">
              <span>{t("accounts:offline.name")}</span>
              <input
                aria-label={t("accounts:fields.playerName")}
                value={offlineName}
                onChange={(event) => setOfflineName(event.target.value)}
                placeholder={t("accounts:offline.namePlaceholder")}
                minLength={3}
                maxLength={16}
                pattern="[A-Za-z0-9_]{3,16}"
                required
                disabled={busy}
              />
            </label>
            <button type="submit" className="sr-only" tabIndex={-1} aria-hidden="true" />
          </form>
        ) : null}

        {tab === "authlib" ? profiles.length ? (
          <>
            <p className="vx-account-login__help">{t("accounts:authlib.chooseProfile")}</p>
            <div className="vx-account-profiles">
              {profiles.map((profile) => (
                <button key={profile.id} className="vx-account-profile-choice" type="button" disabled={busy} onClick={() => void chooseProfile(profile.id)}>
                  <span><strong>{profile.name}</strong><small>{profile.id}</small></span>
                </button>
              ))}
            </div>
          </>
        ) : (
          <form
            className="vx-account-login__form"
            onSubmit={(event) => {
              event.preventDefault();
              void loginAuthlib();
            }}
          >
            <p className="vx-account-login__help">{t("accounts:authlib.description")}</p>
            <label className="vx-account-login__field">
              <span>{t("accounts:authlib.server")}</span>
              <input aria-label={t("accounts:fields.authlibApiUrl")} type="url" required value={server} onChange={(event) => setServer(event.target.value)} placeholder="https://example.com/api/yggdrasil/" autoComplete="url" disabled={busy} />
            </label>
            <label className="vx-account-login__field">
              <span>{t("accounts:authlib.username")}</span>
              <input aria-label={t("accounts:fields.usernameOrEmail")} required value={username} onChange={(event) => setUsername(event.target.value)} autoComplete="username" disabled={busy} />
            </label>
            <label className="vx-account-login__field">
              <span>{t("accounts:authlib.password")}</span>
              <input aria-label={t("accounts:fields.password")} type="password" required value={password} onChange={(event) => setPassword(event.target.value)} autoComplete="current-password" disabled={busy} />
            </label>
            <button type="submit" className="sr-only" tabIndex={-1} aria-hidden="true" />
          </form>
        ) : null}
      </SectionPanel>
      <p className="vx-account-login__footnote">{t("accounts:credentialNotice")}</p>
    </Dialog>
  );
}
