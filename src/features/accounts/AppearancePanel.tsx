import { useCallback, useEffect, useRef, useState, type ChangeEvent, type DragEvent } from "react";
import { useTranslation } from "react-i18next";
import { pickLauncherPath } from "../../lib/nativePaths";
import { droppedFileName, useFileDrop } from "../../app/FileDropContext";
import { Ban, Check, Image, RefreshCw, Rotate3d, RotateCcw, Upload, UserRound } from "lucide-react";
import { command, type Account, type Config } from "../../lib/launcher";
import type { useAccountSkin } from "../../lib/accountSkin";
import { useDefaultSkin, type DefaultSkinId } from "../../lib/defaultSkin";
import { useAppearance } from "../../app/AppearanceProvider";
import type { PlayerProfile } from "../../lib/playerProfile";
import { CharacterCanvas, type CharacterAnimation } from "../../visual/character/CharacterCanvas";
import { SKIN_LIGHTING_ORDER, type SkinLightingPreset } from "../../visual/character/lightingPresets";
import type { SkinModel } from "../../components/skinTexture";
import { Badge } from "../../components/ui/Badge";
import { Button, IconButton } from "../../components/ui/Button";
import { Select } from "../../components/ui/Select";
import { Segmented } from "../../components/ui/Segmented";
import { SectionPanel } from "../../components/ui/SectionPanel";
import { LoadingStatus } from "../../components/ui/LoadingStatus";
import { Notice } from "../../components/ui/Notice";
import { SkinPedestal } from "../../components/ui/SkinPedestal";
import { StatusMark } from "../../components/ui/StatusMark";
import { LatticePlaceholder } from "../../visual/lattice/LatticePlaceholder";
import { ICON } from "../../design/icons";
import { MOTION } from "../../design/motion";
import { useMotionTier } from "../../design/useMotionTier";
import { accountErrorCodeText, accountErrorText } from "./utils";

const defaultChoices: DefaultSkinId[] = ["steve", "alex"];

/** The cape swatch shows the front face of a standard 64×32 cape texture. */
const CAPE_FRONT = {
  backgroundSize: "640% 200%",
  backgroundPosition: "1.852% 6.25%",
} as const;

export function AppearancePanel({
  account,
  appearance,
  config,
  versionId,
  hasAccounts,
  gameRunning = false,
  sessionUnverified = false,
  onSignInAgain,
  onChanged,
}: {
  account?: Account;
  appearance: ReturnType<typeof useAccountSkin>;
  config: Config;
  versionId?: string;
  /** The rail owns the empty-state primary only when there is no account at all. */
  hasAccounts: boolean;
  gameRunning?: boolean;
  /** The page owns the session warning: a failed refresh or a past Microsoft expiry. */
  sessionUnverified?: boolean;
  onSignInAgain: () => void;
  onChanged: () => Promise<void>;
}) {
  const { t } = useTranslation();
  const { effects, reducedMotion, highContrast } = useAppearance();
  const { tier } = useMotionTier();
  const lite = effects === "lite";
  const [resting, setResting] = useState(false);
  useEffect(() => {
    if (!gameRunning) { setResting(false); return; }
    let timer: number | undefined;
    const resume = () => {
      window.clearTimeout(timer);
      setResting(false);
    };
    const rest = () => {
      window.clearTimeout(timer);
      timer = window.setTimeout(() => setResting(true), MOTION.delay.characterIdleMs);
    };
    if (!document.hasFocus()) rest();
    window.addEventListener("blur", rest);
    window.addEventListener("focus", resume);
    return () => {
      window.clearTimeout(timer);
      window.removeEventListener("blur", rest);
      window.removeEventListener("focus", resume);
    };
  }, [gameRunning]);
  const online = account?.type === "microsoft" || account?.type === "authlib";
  const editable = account?.type === "microsoft";
  const [previewMode, setPreviewMode] = useState<"account" | "local">(online ? "account" : "local");
  // One object for what is shown and what can be uploaded: they can never be two skins.
  const [localSource, setLocalSource] = useState<{ url: string; label: string; path?: string } | null>(null);
  const [localModel, setLocalModel] = useState<SkinModel>("auto");
  const [uploadModel, setUploadModel] = useState<"classic" | "slim">(appearance.model === "slim" ? "slim" : "classic");
  const [animation, setAnimation] = useState<CharacterAnimation>("idle");
  const [lighting, setLighting] = useState<SkinLightingPreset>("celadon");
  const [rotating, setRotating] = useState(true);
  const [resetToken, setResetToken] = useState(0);
  const [urlInput, setUrlInput] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [defaultTouched, setDefaultTouched] = useState(false);
  const localUrl = useRef<string | null>(null);
  const localFile = useRef<HTMLInputElement>(null);
  const generation = useRef(0);
  const selection = useRef(0);

  const clearLocal = useCallback(() => {
    selection.current++;
    if (localUrl.current) {
      URL.revokeObjectURL(localUrl.current);
      localUrl.current = null;
    }
    setLocalSource(null);
  }, []);

  useEffect(() => () => {
    if (localUrl.current) URL.revokeObjectURL(localUrl.current);
  }, []);

  useEffect(() => {
    generation.current++;
    clearLocal();
    setPreviewMode(online ? "account" : "local");
    setUploadModel(account?.skinModel === "slim" ? "slim" : "classic");
    setDefaultTouched(false);
    setError("");
    setNotice("");
    setBusy(false);
  }, [account?.id, account?.skinModel, online, clearLocal]);

  const defaultActive = Boolean(account) || defaultTouched;
  const { skin: defaultSkin, loading: defaultLoading, error: defaultError, refresh: refreshDefault } = useDefaultSkin(
    config.defaultSkin,
    versionId,
    previewMode === "local" && !localSource && defaultActive,
  );
  const profile = appearance.profile;
  // Until the profile arrives we know neither the capes nor the upload model:
  // keep the wardrobe neutral instead of claiming absence. The first render
  // (before the hook's effect flips `loading`) counts as pending too, so the
  // stage never flashes a cached pose or an empty wardrobe for one frame.
  const profilePending = Boolean(online && !profile && !appearance.error);
  const accountMode = previewMode === "account";
  const stageSkin = accountMode ? appearance.skinUrl : localSource?.url ?? (defaultActive ? defaultSkin.dataUrl || undefined : undefined);
  const stageModel: SkinModel = accountMode
    ? appearance.model
    : localModel !== "auto"
      ? localModel
      : localSource
        ? "auto"
        : defaultSkin.model;
  const stageCape = accountMode ? appearance.capeUrl : null;
  const stageLoading = accountMode
    ? profilePending
    : Boolean(defaultActive && !localSource && (defaultLoading || (!defaultSkin.dataUrl && !defaultError)));
  const activeCape = profile?.capes.find((cape) => cape.state.toUpperCase() === "ACTIVE")?.id ?? "";
  const profileError = appearance.errorCode
    ? accountErrorCodeText(appearance.errorCode, t)
    : appearance.error
      ? accountErrorText(appearance.error, t)
      : "";
  const autoRotateAvailable = !lite && !reducedMotion && !highContrast;
  const stageSource = accountMode
    ? profilePending
      ? t("accounts:preview.account")
      : profile?.skins.some((skin) => skin.state.toUpperCase() === "ACTIVE")
        ? t("accounts:appearance.customSkin")
        : t("accounts:appearance.defaultSkin")
    : localSource?.label ?? (defaultActive ? defaultSkin.name : t("accounts:preview.local"));
  const stageNotice = accountMode ? t("accounts:preview.accountNotice") : t("accounts:preview.localNotice");
  const emptyAccount = !account;
  const accountsEmpty = !hasAccounts;

  function changeMode(mode: "account" | "local") {
    setPreviewMode(mode);
    setError("");
    setNotice("");
  }

  async function change(
    commandName: string,
    args: Record<string, unknown>,
    noticeKey: string,
  ) {
    if (!account || !editable) return;
    const current = generation.current;
    setBusy(true);
    setError("");
    setNotice("");
    try {
      const value = await command<PlayerProfile>(commandName, { accountId: account.id, ...args });
      if (generation.current !== current) return;
      appearance.setProfile(value);
      setNotice(t(`accounts:notice.${noticeKey}`));
      await onChanged();
    } catch (cause) {
      if (generation.current === current) setError(accountErrorText(cause, t));
    } finally {
      if (generation.current === current) setBusy(false);
    }
  }

  async function upload() {
    if (!editable || busy) return;
    const current = generation.current;
    setBusy(true);
    setError("");
    setNotice("");
    try {
      const path = await pickLauncherPath("skin");
      if (generation.current !== current || typeof path !== "string") return;
      await change("upload_account_skin", { path, model: uploadModel }, "skinUpdated");
    } catch (cause) {
      if (generation.current === current) setError(accountErrorText(cause, t));
    } finally {
      if (generation.current === current) setBusy(false);
    }
  }

  function chooseLocal(url: string, label: string, path?: string) {
    selection.current++;
    if (localUrl.current && localUrl.current !== url) URL.revokeObjectURL(localUrl.current);
    localUrl.current = url.startsWith("blob:") ? url : null;
    setLocalSource({ url, label, path });
    setPreviewMode("local");
    setDefaultTouched(true);
    setError("");
    setNotice("");
  }

  const previewDroppedSkin = useCallback(async (path: string) => {
    const current = ++selection.current;
    const name = droppedFileName(path);
    setError("");
    setNotice("");
    try {
      const dataUrl = await command<string>("read_skin_preview", { path });
      // Another skin chosen meanwhile stays.
      if (selection.current !== current) return;
      chooseLocal(dataUrl, name, editable ? path : undefined);
    } catch (cause) {
      if (selection.current === current) setError(accountErrorText(cause, t));
    }
  }, [editable, t]);

  function keepPreviewOnly() {
    setLocalSource((source) => source && { url: source.url, label: source.label });
  }

  async function uploadDroppedSkin() {
    const path = localSource?.path;
    if (!editable || busy || !path) return;
    keepPreviewOnly();
    await change("upload_account_skin", { path, model: uploadModel }, "skinUpdated");
  }

  useFileDrop((dropped) => {
    if (!dropped.skins.length) return false;
    void previewDroppedSkin(dropped.skins[0]);
    return true;
  }, { priority: 20, hintKey: "shell:drop.hintSkin" });

  function handleHtmlDrop(event: DragEvent<HTMLDivElement>) {
    const file = event.dataTransfer?.files?.[0];
    if (!file) return;
    event.preventDefault();
    if ((!/\.png$/i.test(file.name) && file.type !== "image/png") || file.size > 16 * 1024 * 1024) {
      setError(t("accounts:errors.preview.fileInvalid"));
      return;
    }
    chooseLocal(URL.createObjectURL(file), file.name);
  }

  function importFile(event: ChangeEvent<HTMLInputElement>) {
    const file = event.target.files?.[0];
    event.target.value = "";
    if (!file) return;
    if ((!/\.png$/i.test(file.name) && file.type !== "image/png") || file.size > 16 * 1024 * 1024) {
      setError(t("accounts:errors.preview.fileInvalid"));
      return;
    }
    chooseLocal(URL.createObjectURL(file), file.name);
  }

  function loadUrl() {
    try {
      const parsed = new URL(urlInput.trim());
      // The window may load skins only over https (img-src in the CSP), so an http address would stay blank.
      if (parsed.protocol !== "https:") throw new Error("invalid protocol");
      chooseLocal(parsed.href, t("accounts:preview.urlSource"));
    } catch {
      setError(t("accounts:errors.preview.urlInvalid"));
    }
  }

  async function changeDefault(id: DefaultSkinId) {
    setDefaultTouched(true);
    if (busy || id === config.defaultSkin) return;
    setBusy(true);
    setError("");
    setNotice("");
    try {
      await command<Config>("save_appearance_config", { patch: { defaultSkin: id } });
      clearLocal();
      setDefaultTouched(true);
      await onChanged();
      setNotice(t("accounts:notice.defaultSaved"));
    } catch (cause) {
      setError(accountErrorText(cause, t));
    } finally {
      setBusy(false);
    }
  }

  const placeholder = !accountMode && defaultError ? (
    <div className="vx-appearance-placeholder" data-kind="no-local">
      <UserRound size={ICON.xl} strokeWidth={1.3} aria-hidden="true" />
      <strong>{t("accounts:default.fallback")}</strong>
      <p>{t("accounts:previewLocally")}</p>
      <div className="vx-action-row">
        <Button variant="secondary" icon={<Image size={ICON.md} />} onClick={() => localFile.current?.click()}>
          {t("accounts:preview.import")}
        </Button>
        <Button variant="ghost" size="sm" onClick={refreshDefault}>{t("accounts:actions.retryDefault")}</Button>
      </div>
    </div>
  ) : emptyAccount ? (
    <div className="vx-appearance-placeholder" data-kind="no-account">
      <UserRound size={ICON.xl} strokeWidth={1.3} aria-hidden="true" />
      <strong>{t("accounts:noSelection")}</strong>
      <p>{t("accounts:previewLocally")}</p>
      <Button variant="secondary" icon={<Image size={ICON.md} />} onClick={() => localFile.current?.click()}>
        {t("accounts:preview.import")}
      </Button>
    </div>
  ) : accountMode ? (
    <div className="vx-appearance-placeholder" data-kind="no-skin">
      <UserRound size={ICON.xl} strokeWidth={1.3} aria-hidden="true" />
      <strong>{profileError ? t("accounts:preview.unavailable") : t("accounts:preview.noAccountSkin")}</strong>
      {profileError ? <p>{profileError}</p> : null}
      {profileError ? (
        <Button variant="secondary" size="sm" icon={<RefreshCw size={ICON.sm} />} onClick={appearance.refresh}>
          {t("accounts:actions.retryAppearance")}
        </Button>
      ) : null}
    </div>
  ) : (
    <div className="vx-appearance-placeholder" data-kind="no-local">
      <UserRound size={ICON.xl} strokeWidth={1.3} aria-hidden="true" />
      <strong>{t("accounts:noSelection")}</strong>
      <p>{t("accounts:previewLocally")}</p>
      <Button variant="secondary" icon={<Image size={ICON.md} />} onClick={() => localFile.current?.click()}>
        {t("accounts:preview.import")}
      </Button>
    </div>
  );

  const localPrimary: "primary" | "secondary" = accountsEmpty ? "secondary" : "primary";

  return (
    <div className="vx-accounts-main">
      {account ? (
        <SectionPanel selectionKey={account.id} className="vx-account-identity">
          <div className="vx-account-identity__main">
            <h2>{account.username}</h2>
            <Badge>
              {t(`accounts:type.${account.type}`, { defaultValue: t("accounts:type.unknown") })}
            </Badge>
            {sessionUnverified ? (
              <span className="vx-account-identity__warning">
                <StatusMark state="warn" size="sm" />
                <span>{t("accounts:status.sessionUnverified")}</span>
              </span>
            ) : null}
          </div>
          <div className="vx-account-identity__actions">
            <IconButton
              size="sm"
              label={t("accounts:appearance.refresh")}
              icon={<RefreshCw size={ICON.sm} />}
              disabled={busy || appearance.loading}
              onClick={appearance.refresh}
            />
            {sessionUnverified ? (
              <Button variant="secondary" size="sm" onClick={onSignInAgain}>{t("accounts:actions.signInAgain")}</Button>
            ) : null}
          </div>
        </SectionPanel>
      ) : null}

      {account ? (
        <Segmented<"account" | "local">
          className="vx-accounts-mode"
          semantic="toggle"
          label={t("accounts:preview.source")}
          value={previewMode}
          onChange={changeMode}
          options={[
            { value: "account", label: t("accounts:preview.account"), disabled: !online },
            { value: "local", label: t("accounts:preview.local") },
          ]}
        />
      ) : null}

      <SectionPanel
        selectionKey={`${account?.id ?? "none"}:${previewMode}`}
        className="vx-skin-workbench"
      >
        <div className="vx-skin-stage-column">
          <div
            className="vx-panel vx-appearance-preview"
            role="region"
            aria-label={t("accounts:appearance.title")}
            onDragOver={(event) => { event.preventDefault(); }}
            onDrop={handleHtmlDrop}
          >
            <div
              className="vx-appearance-preview__viewport"
              data-lighting={lighting}
              data-has-skin={!stageLoading && stageSkin ? "true" : "false"}
            >
              {stageLoading ? (
                <div className="vx-appearance-preview__loading">
                  <LatticePlaceholder active rows={2} variant="media" />
                  <p role="status">{t("accounts:preview.loading")}</p>
                </div>
              ) : stageSkin ? (
                <>
                  <SkinPedestal lighting={lighting} rotating={rotating && tier === "full"} />
                  <CharacterCanvas
                    deferMs={tier === "none" ? 0 : MOTION.delay.characterMs}
                    skinUrl={stageSkin}
                    capeUrl={stageCape}
                    model={stageModel}
                    interactive
                    paused={resting}
                    freeze={lite}
                    keepWarm
                    autoRotate={rotating && autoRotateAvailable}
                    animation={reducedMotion || highContrast ? "none" : animation}
                    lighting={lighting}
                    resetToken={resetToken}
                    label={t("accounts:preview.canvasLabel")}
                    retryLabel={t("accounts:actions.retryAppearance")}
                    errorLabel={t("accounts:preview.unavailable")}
                  />
                  <div className="vx-appearance-stage-tools">
                    <IconButton
                      size="sm"
                      variant="secondary"
                      label={t("accounts:preview.resetView")}
                      icon={<RotateCcw />}
                      disabled={lite}
                      onClick={() => setResetToken((value) => value + 1)}
                    />
                    <IconButton
                      size="sm"
                      variant="secondary"
                      label={t("accounts:preview.autoRotate")}
                      icon={<Rotate3d />}
                      aria-pressed={rotating && autoRotateAvailable}
                      disabled={!autoRotateAvailable}
                      onClick={() => setRotating((value) => !value)}
                    />
                  </div>
                </>
              ) : placeholder}
            </div>
          </div>

          <div className="vx-appearance-preview__foot">
            <div className="vx-appearance-preview__source">
              <strong title={stageSource}>{stageSource}</strong>
              <span title={stageNotice}>{stageNotice}</span>
            </div>
            <div className="vx-appearance-lighting">
              {/* A visible name: the three presets alone do not say they are lighting. */}
              <span className="vx-appearance-lighting__caption" aria-hidden="true">{t("accounts:preview.lighting")}</span>
              <Segmented
                className="vx-appearance-lighting-tabs"
                semantic="toggle"
                label={t("accounts:preview.lighting")}
                value={lighting}
                onChange={setLighting}
                options={SKIN_LIGHTING_ORDER.map((preset) => ({
                  value: preset,
                  label: (
                    <span
                      className="vx-appearance-lighting__label"
                      data-label={t(`accounts:lighting.${preset}`)}
                      title={t(`accounts:lighting.${preset}Long`)}
                    >
                      {t(`accounts:lighting.${preset}`)}
                    </span>
                  ),
                }))}
              />
            </div>
          </div>
        </div>

        <div className="vx-panel vx-skin-controls">
          {accountMode && online ? (
            <>
              {profileError && stageSkin ? (
                <Notice
                  tone="warning"
                  actions={
                    <Button size="sm" variant="secondary" onClick={appearance.refresh}>
                      {t("accounts:actions.retryAppearance")}
                    </Button>
                  }
                >
                  {profileError}
                </Notice>
              ) : null}

              {editable ? (
                <>
                  <fieldset className="vx-skin-field" disabled={busy || profilePending}>
                    <legend>{t("accounts:appearance.uploadModel")}</legend>
                    <Segmented<"classic" | "slim">
                      className="vx-skin-model"
                      semantic="toggle"
                      label={t("accounts:appearance.uploadModel")}
                      value={uploadModel}
                      onChange={(value) => setUploadModel(value)}
                      options={[
                        { value: "classic", label: t("accounts:model.classic") },
                        { value: "slim", label: t("accounts:model.slim") },
                      ]}
                    />
                  </fieldset>

                  <fieldset className="vx-skin-field vx-cape-field" disabled={busy || profilePending}>
                    <legend>{t("accounts:appearance.cape")}</legend>
                    {profilePending ? (
                      <LatticePlaceholder active rows={1} variant="row" />
                    ) : profile ? (
                      profile.capes.length ? (
                        <div className="vx-cape-grid">
                          <label className="vx-cape-choice">
                            <input
                              className="sr-only"
                              type="radio"
                              name="account-cape"
                              value=""
                              aria-label={t("accounts:appearance.noCape")}
                              checked={activeCape === ""}
                              onChange={() => void change("select_account_cape", { capeId: null }, "capeHidden")}
                            />
                            <span className="vx-cape-choice__tile" data-selected={activeCape === "" || undefined}>
                              <span className="vx-cape-choice__none" aria-hidden="true">
                                <Ban size={ICON.md} />
                                <span>{t("accounts:appearance.noCape")}</span>
                              </span>
                              {activeCape === "" ? <span className="vx-cape-choice__check" aria-hidden="true"><Check size={ICON.sm} /></span> : null}
                            </span>
                          </label>
                          {profile.capes.map((cape) => {
                            const name = cape.alias || cape.id;
                            const selected = activeCape === cape.id;
                            const capeId = cape.id;
                            return (
                              <label className="vx-cape-choice" key={cape.id}>
                                <input
                                  className="sr-only"
                                  type="radio"
                                  name="account-cape"
                                  value={cape.id}
                                  aria-label={name}
                                  checked={selected}
                                  onChange={() => void change("select_account_cape", { capeId }, "capeShown")}
                                />
                                <span className="vx-cape-choice__tile" data-selected={selected || undefined} title={name}>
                                  <span
                                    className="vx-cape-choice__texture"
                                    style={{
                                      backgroundImage: `url(${JSON.stringify(cape.url)})`,
                                      backgroundSize: CAPE_FRONT.backgroundSize,
                                      backgroundPosition: CAPE_FRONT.backgroundPosition,
                                    }}
                                    aria-hidden="true"
                                  />
                                  {selected ? <span className="vx-cape-choice__check" aria-hidden="true"><Check size={ICON.sm} /></span> : null}
                                </span>
                              </label>
                            );
                          })}
                        </div>
                      ) : <p className="vx-skin-hint">{t("accounts:appearance.noCapes")}</p>
                    ) : null}
                  </fieldset>

                  <div className="vx-skin-actions">
                    <Button
                      variant="primary"
                      icon={<Upload size={ICON.md} />}
                      loading={busy}
                      disabled={busy || profilePending}
                      onClick={() => void upload()}
                    >
                      {t("accounts:appearance.upload")}
                    </Button>
                    <Button
                      variant="secondary"
                      disabled={busy || profilePending || !profile}
                      onClick={() => void change("reset_account_skin", {}, "skinReset")}
                    >
                      {t("accounts:appearance.reset")}
                    </Button>
                  </div>
                </>
              ) : <p className="vx-skin-hint">{t("accounts:appearance.authlibReadonly")}</p>}
            </>
          ) : null}

          {!accountMode ? (
            <>
              <Button
                className="vx-skin-primary"
                variant={localPrimary}
                icon={<Image size={ICON.md} />}
                onClick={() => localFile.current?.click()}
              >
                {t("accounts:preview.import")}
              </Button>
              <input
                ref={localFile}
                id="local-skin-file"
                className="sr-only"
                tabIndex={-1}
                aria-label={t("accounts:fields.importLocalPng")}
                type="file"
                accept="image/png,.png"
                onChange={importFile}
              />

              <form
                className="vx-skin-url"
                onSubmit={(event) => {
                  event.preventDefault();
                  loadUrl();
                }}
              >
                <label className="vx-skin-field">
                  <span>{t("accounts:fields.onlineSkinUrl")}</span>
                  <input
                    aria-label={t("accounts:fields.onlineSkinUrl")}
                    type="url"
                    value={urlInput}
                    onChange={(event) => setUrlInput(event.target.value)}
                    placeholder="https://…/skin.png"
                  />
                </label>
                <Button variant="secondary" type="submit">{t("accounts:preview.loadUrl")}</Button>
              </form>

              <fieldset className="vx-skin-field">
                <legend>{t("accounts:preview.model")}</legend>
                <Segmented<SkinModel>
                  className="vx-skin-model"
                  semantic="toggle"
                  label={t("accounts:preview.model")}
                  value={localModel}
                  onChange={setLocalModel}
                  options={(["auto", "classic", "slim"] as const).map((value) => ({
                    value,
                    label: t(`accounts:model.${value}`),
                  }))}
                />
              </fieldset>

              <label className="vx-skin-field">
                <span>{t("accounts:preview.animation")}</span>
                <Select
                  aria-label={t("accounts:preview.animation")}
                  value={reducedMotion || highContrast ? "none" : animation}
                  disabled={reducedMotion || highContrast}
                  onChange={(value) => setAnimation(value as CharacterAnimation)}
                  options={["idle", "walk", "run", "none"].map((value) => ({
                    value,
                    label: t(`accounts:animation.${value}`),
                  }))}
                />
              </label>
              {reducedMotion || highContrast ? <p className="vx-skin-hint">{t("accounts:preview.reducedMotion")}</p> : null}

              <fieldset className="vx-default-skins" disabled={busy}>
                <legend>{t("accounts:default.title")}</legend>
                <p>{t("accounts:default.description")}</p>
                <div className="vx-default-skins__choices">
                  {defaultChoices.map((id) => (
                    <label key={id} data-selected={defaultActive && config.defaultSkin === id || undefined}>
                      <input
                        type="radio"
                        name="default-skin"
                        aria-label={t(`accounts:default.${id}.name`)}
                        checked={defaultActive && config.defaultSkin === id}
                        onChange={() => void changeDefault(id)}
                      />
                      <span>
                        <strong>{t(`accounts:default.${id}.name`)}</strong>
                        <small>{t(`accounts:default.${id}.description`)}</small>
                      </span>
                    </label>
                  ))}
                </div>
              </fieldset>
              <LoadingStatus active={defaultLoading}>{t("common:status.loading")}</LoadingStatus>
              {defaultError ? <Button variant="ghost" size="sm" onClick={refreshDefault}>{t("accounts:actions.retryDefault")}</Button> : null}
              {defaultSkin.sourceVersion ? <p className="vx-skin-hint">{t("accounts:default.sourceVersion", { version: defaultSkin.sourceVersion })}</p> : null}
              <Button
                variant="ghost"
                onClick={() => {
                  clearLocal();
                  setLocalModel("auto");
                  setDefaultTouched(true);
                }}
              >
                {t("accounts:preview.restoreDefault")}
              </Button>
            </>
          ) : null}

          {localSource?.path && editable ? (
            <div className="vx-skin-dropped" role="status">
              <strong>{t("accounts:appearance.droppedSkinReady", { name: localSource.label })}</strong>
              <div className="vx-action-row">
                <Button variant="secondary" size="sm" loading={busy} onClick={() => void uploadDroppedSkin()}>
                  {t("accounts:appearance.uploadDroppedSkin")}
                </Button>
                <Button variant="ghost" size="sm" disabled={busy} onClick={keepPreviewOnly}>
                  {t("common:actions.cancel")}
                </Button>
              </div>
            </div>
          ) : null}

          <div className="vx-skin-status">
            {error ? <Notice tone="danger">{error}</Notice> : null}
            {notice ? <p role="status">{notice}</p> : null}
          </div>
        </div>
      </SectionPanel>
    </div>
  );
}
