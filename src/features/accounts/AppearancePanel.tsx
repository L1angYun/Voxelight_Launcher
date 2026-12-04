import { useCallback, useEffect, useId, useRef, useState, type ChangeEvent, type DragEvent } from "react";
import { useTranslation } from "react-i18next";
import { pickLauncherPath } from "../../lib/nativePaths";
import { droppedFileName, useFileDrop } from "../../app/FileDropContext";
import { Image, RefreshCw, RotateCcw, RotateCw, Upload, UserRound } from "lucide-react";
import { command, type Account, type Config } from "../../lib/launcher";
import type { useAccountSkin } from "../../lib/accountSkin";
import { useDefaultSkin, type DefaultSkinId } from "../../lib/defaultSkin";
import { useAppearance } from "../../app/AppearanceProvider";
import type { PlayerProfile } from "../../lib/playerProfile";
import { CharacterCanvas, type CharacterAnimation } from "../../visual/character/CharacterCanvas";
import { SKIN_LIGHTING_ORDER, type SkinLightingPreset } from "../../visual/character/lightingPresets";
import type { SkinModel } from "../../components/skinTexture";
import { Button, IconButton } from "../../components/ui/Button";
import { Select } from "../../components/ui/Select";
import { Segmented } from "../../components/ui/Segmented";
import { SectionPanel } from "../../components/ui/SectionPanel";
import { LoadingStatus } from "../../components/ui/LoadingStatus";
import { SkinPedestal } from "../../components/ui/SkinPedestal";
import { LatticePlaceholder } from "../../visual/lattice/LatticePlaceholder";
import { accountErrorCodeText, accountErrorText } from "./utils";
import { MOTION } from "../../design/motion";
import { useMotionTier } from "../../design/useMotionTier";

const defaultChoices: DefaultSkinId[] = ["steve", "alex"];

export function AppearancePanel({
  account,
  appearance,
  config,
  versionId,
  onChanged,
}: {
  account?: Account;
  appearance: ReturnType<typeof useAccountSkin>;
  config: Config;
  versionId?: string;
  onChanged: () => Promise<void>;
}) {
  const { t } = useTranslation();
  const sourceId = useId();
  const { reducedMotion } = useAppearance();
  const { tier } = useMotionTier();
  const online = account?.type === "microsoft" || account?.type === "authlib";
  const editable = account?.type === "microsoft";
  const [previewMode, setPreviewMode] = useState<"account" | "local">(online ? "account" : "local");
  const [localSource, setLocalSource] = useState<{ url: string; label: string } | null>(null);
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
  const [droppedSkin, setDroppedSkin] = useState<{ path: string; name: string } | null>(null);
  const localUrl = useRef<string | null>(null);
  const localFile = useRef<HTMLInputElement>(null);
  const generation = useRef(0);

  const clearLocal = useCallback(() => {
    if (localUrl.current) {
      URL.revokeObjectURL(localUrl.current);
      localUrl.current = null;
    }
    setLocalSource(null);
    setDroppedSkin(null);
  }, []);

  useEffect(() => () => {
    if (localUrl.current) URL.revokeObjectURL(localUrl.current);
  }, []);

  useEffect(() => {
    generation.current++;
    clearLocal();
    setPreviewMode(online ? "account" : "local");
    setUploadModel(account?.skinModel === "slim" ? "slim" : "classic");
    setError("");
    setNotice("");
    setBusy(false);
  }, [account?.id, account?.skinModel, online, clearLocal]);

  const { skin: defaultSkin, loading: defaultLoading, error: defaultError, refresh: refreshDefault } = useDefaultSkin(
    config.defaultSkin,
    versionId,
    previewMode === "local" && !localSource,
  );
  const currentSkin = previewMode === "account"
    ? appearance.skinUrl
    : localSource?.url ?? defaultSkin.dataUrl;
  const currentModel = previewMode === "account"
    ? appearance.model
    : localModel !== "auto"
      ? localModel
      : localSource
        ? "auto"
        : defaultSkin.model;
  const sourceName = previewMode === "account"
    ? account?.username ?? t("accounts:preview.account")
    : localSource?.label ?? defaultSkin.name;
  const profile = appearance.profile;
  // Until the profile arrives we know neither the capes nor the upload model:
  // keep the wardrobe in a neutral pending state instead of claiming absence.
  const profilePending = appearance.loading && !profile;
  const activeCape = profile?.capes.find((cape) => cape.state.toUpperCase() === "ACTIVE")?.id ?? "";
  const profileError = appearance.errorCode
    ? accountErrorCodeText(appearance.errorCode, t)
    : appearance.error
      ? accountErrorText(appearance.error, t)
      : "";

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

  function chooseLocal(url: string, label: string) {
    if (localUrl.current && localUrl.current !== url) URL.revokeObjectURL(localUrl.current);
    localUrl.current = url.startsWith("blob:") ? url : null;
    setLocalSource({ url, label });
    setPreviewMode("local");
    setError("");
    setNotice("");
  }

  const previewDroppedSkin = useCallback(async (path: string) => {
    const current = generation.current;
    const name = droppedFileName(path);
    setError("");
    setNotice("");
    try {
      const dataUrl = await command<string>("read_skin_preview", { path });
      if (generation.current !== current) return;
      chooseLocal(dataUrl, name);
      setDroppedSkin(editable ? { path, name } : null);
    } catch (cause) {
      if (generation.current === current) setError(accountErrorText(cause, t));
    }
  }, [editable, t]);

  async function uploadDroppedSkin() {
    if (!editable || busy || !droppedSkin) return;
    const path = droppedSkin.path;
    setDroppedSkin(null);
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
    setDroppedSkin(null);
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
      if (!["https:", "http:"].includes(parsed.protocol)) throw new Error("invalid protocol");
      chooseLocal(parsed.href, t("accounts:preview.urlSource"));
    } catch {
      setError(t("accounts:errors.preview.urlInvalid"));
    }
  }

  async function changeDefault(id: DefaultSkinId) {
    if (busy || id === config.defaultSkin) return;
    setBusy(true);
    setError("");
    setNotice("");
    try {
      await command<Config>("save_appearance_config", { patch: { defaultSkin: id } });
      clearLocal();
      await onChanged();
      setNotice(t("accounts:notice.defaultSaved"));
    } catch (cause) {
      setError(accountErrorText(cause, t));
    } finally {
      setBusy(false);
    }
  }

  const modeError = error || (previewMode === "account" ? profileError : defaultError ? accountErrorText(defaultError, t) : "");
  const errorBelowPreview = previewMode === "account" && !currentSkin ? error : modeError;

  return (
    <section className="vx-appearance-panel" aria-labelledby="appearance-panel-title">
      <header className="vx-account-section-heading">
        <h2 id="appearance-panel-title">{t("accounts:appearance.title")}</h2>
        <Segmented semantic="tabs" label={t("accounts:preview.source")} value={previewMode} onChange={changeMode}
          idPrefix={`${sourceId}-source-tab`} panelId={`${sourceId}-workspace`}
          options={[
            { value: "account", label: t("accounts:preview.account"), disabled: !online },
            { value: "local", label: t("accounts:preview.local") },
          ]} />
      </header>
      <SectionPanel selectionKey={previewMode} className="vx-appearance-workspace" id={`${sourceId}-workspace`} role="tabpanel" aria-labelledby={`${sourceId}-source-tab-${previewMode}`} data-preview-mode={previewMode}>
      <div className="vx-appearance-stage">
      <div
        className="vx-appearance-preview vx-card"
        role="region"
        aria-label={t(previewMode === "local" ? "accounts:preview.localNotice" : "accounts:preview.accountNotice")}
        onDragOver={(event) => { event.preventDefault(); }}
        onDrop={handleHtmlDrop}
      >
        <div className="vx-appearance-preview__viewport" data-lighting={lighting} data-has-skin={Boolean(currentSkin)}>
          {currentSkin ? (
            <>
              <SkinPedestal lighting={lighting} rotating={rotating && tier === "full"} />
              <CharacterCanvas
                deferMs={tier === "none" ? 0 : MOTION.delay.characterMs}
                skinUrl={currentSkin}
                capeUrl={previewMode === "account" ? appearance.capeUrl : null}
                model={currentModel}
                interactive
                autoRotate={rotating && !reducedMotion}
                animation={reducedMotion ? "none" : animation}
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
                  onClick={() => setResetToken((value) => value + 1)}
                />
                <IconButton
                  size="sm"
                  variant="secondary"
                  label={t("accounts:preview.autoRotate")}
                  icon={<RotateCw />}
                  aria-pressed={rotating && !reducedMotion}
                  disabled={reducedMotion}
                  onClick={() => setRotating((value) => !value)}
                />
              </div>
            </>
          ) : (
            <div className="vx-appearance-placeholder" role="status">
              <UserRound size={42} strokeWidth={1.3} />
              <strong>{appearance.loading ? t("accounts:preview.loading") : t("accounts:preview.noAccountSkin")}</strong>
              {previewMode === "account" && profileError ? <p>{profileError}</p> : null}
              {previewMode === "account" && profileError ? (
                <Button variant="ghost" onClick={appearance.refresh}>{t("accounts:actions.retryAppearance")}</Button>
              ) : null}
            </div>
          )}
        </div>
        <div className="vx-appearance-preview__lighting">
          <span className="vx-appearance-preview__lighting-label">{t("accounts:preview.lighting")}</span>
          <Segmented
            className="vx-appearance-lighting-tabs"
            semantic="toggle"
            label={t("accounts:preview.lighting")}
            value={lighting}
            onChange={setLighting}
            options={SKIN_LIGHTING_ORDER.map((preset) => ({
              value: preset,
              label: t(`accounts:lighting.${preset}`),
            }))}
          />
        </div>
        <div className="vx-appearance-preview__source">
          <strong>{sourceName}</strong>
          <span>{previewMode === "local" ? t("accounts:preview.localNotice") : t("accounts:preview.accountNotice")}</span>
        </div>
      </div>

      {errorBelowPreview ? <p className="vx-appearance-error" role="alert">{errorBelowPreview}</p> : null}
      {notice ? <p className="vx-appearance-notice" role="status">{notice}</p> : null}
      {droppedSkin && editable ? (
        <div className="vx-dropped-file-banner" role="status">
          <strong>{t("accounts:appearance.droppedSkinReady", { name: droppedSkin.name })}</strong>
          <div className="vx-action-row">
            <Button variant="primary" size="sm" loading={busy} onClick={() => void uploadDroppedSkin()}>
              {t("accounts:appearance.uploadDroppedSkin")}
            </Button>
            <Button variant="ghost" size="sm" disabled={busy} onClick={() => setDroppedSkin(null)}>
              {t("common:actions.cancel")}
            </Button>
          </div>
        </div>
      ) : null}
      </div>
      <div className="vx-appearance-wardrobe">
      {previewMode === "account" && online ? (
        <div className="vx-appearance-controls">
          <div className="vx-appearance-current">
            <div className="vx-appearance-current__identity">
              <strong>{profile?.name ?? account?.username}</strong>
              {profile ? (
                <span>{profile.skins.some((skin) => skin.state.toUpperCase() === "ACTIVE") ? t("accounts:appearance.customSkin") : t("accounts:appearance.defaultSkin")}</span>
              ) : null}
            </div>
            <IconButton
              size="sm"
              label={t("accounts:appearance.refresh")}
              icon={<RefreshCw size={14} />}
              disabled={busy || appearance.loading}
              onClick={appearance.refresh}
            />
          </div>
          {editable ? (
            <>
              <label>
                {t("accounts:appearance.uploadModel")}
                <Select aria-label={t("accounts:appearance.uploadModel")} value={uploadModel} disabled={busy || profilePending}
                  onChange={(value) => setUploadModel(value as "classic" | "slim")}
                  options={["classic", "slim"].map((value) => ({ value, label: t(`accounts:model.${value}`) }))} />
              </label>
              <div className="vx-action-row">
                <Button variant="primary" icon={<Upload size={15} />} loading={busy} disabled={busy || profilePending} onClick={() => void upload()}>{t("accounts:appearance.upload")}</Button>
                <Button variant="secondary" disabled={busy || profilePending || !profile} onClick={() => void change("reset_account_skin", {}, "skinReset")}>{t("accounts:appearance.reset")}</Button>
              </div>
              {profilePending ? (
                <LatticePlaceholder active rows={1} variant="row" />
              ) : profile?.capes.length ? (
                <label>
                  {t("accounts:appearance.cape")}
                  <Select
                    aria-label={t("accounts:appearance.cape")}
                    disabled={busy}
                    value={activeCape}
                    onChange={(value) => void change("select_account_cape", { capeId: value || null }, value ? "capeShown" : "capeHidden")}
                    options={[{ value: "", label: t("accounts:appearance.noCape") },
                      ...profile.capes.map((cape) => ({ value: cape.id, label: cape.alias || cape.id }))]} />
                </label>
              ) : profile ? (
                <p className="vx-appearance-muted">{t("accounts:appearance.noCapes")}</p>
              ) : null}
            </>
          ) : <p className="vx-appearance-muted">{t("accounts:appearance.authlibReadonly")}</p>}
        </div>
      ) : null}

      {previewMode === "local" ? (
        <div className="vx-appearance-controls">
          <div className="vx-action-row">
            <Button variant="primary" icon={<Image size={15} />} onClick={() => localFile.current?.click()}>{t("accounts:preview.import")}</Button>
            <input ref={localFile} id="local-skin-file" className="sr-only" tabIndex={-1} aria-label={t("accounts:fields.importLocalPng")} type="file" accept="image/png,.png" onChange={importFile} />
            <Button variant="ghost" onClick={() => { clearLocal(); setLocalModel("auto"); }}>{t("accounts:preview.restoreDefault")}</Button>
          </div>
          <form
            className="vx-preview-url"
            onSubmit={(event) => {
              event.preventDefault();
              loadUrl();
            }}
          >
            <input aria-label={t("accounts:fields.onlineSkinUrl")} type="url" value={urlInput} onChange={(event) => setUrlInput(event.target.value)} placeholder="https://…/skin.png" />
            <Button variant="secondary" type="submit">{t("accounts:preview.loadUrl")}</Button>
          </form>
          <div className="vx-preview-control-grid">
            <label>
              {t("accounts:preview.model")}
              <Select aria-label={t("accounts:preview.model")} value={localModel} onChange={(value) => setLocalModel(value as SkinModel)}
                options={["auto", "classic", "slim"].map((value) => ({ value, label: t(`accounts:model.${value}`) }))} />
            </label>
            <label>
              {t("accounts:preview.animation")}
              <Select aria-label={t("accounts:preview.animation")} value={reducedMotion ? "none" : animation} disabled={reducedMotion}
                onChange={(value) => setAnimation(value as CharacterAnimation)}
                options={["idle", "walk", "run", "none"].map((value) => ({ value, label: t(`accounts:animation.${value}`) }))} />
            </label>
          </div>
          {reducedMotion ? <p className="vx-appearance-muted">{t("accounts:preview.reducedMotion")}</p> : null}

          <fieldset className="vx-default-skins" disabled={busy}>
            <legend>{t("accounts:default.title")}</legend>
            <p>{t("accounts:default.description")}</p>
            <div className="vx-default-skins__choices">
              {defaultChoices.map((id) => (
                <label key={id} data-selected={config.defaultSkin === id || undefined}>
                  <input type="radio" name="default-skin" aria-label={t(`accounts:default.${id}.name`)} checked={config.defaultSkin === id} onChange={() => void changeDefault(id)} />
                  <span><strong>{t(`accounts:default.${id}.name`)}</strong><small>{t(`accounts:default.${id}.description`)}</small></span>
                </label>
              ))}
            </div>
          </fieldset>
          <LoadingStatus active={defaultLoading}>{t("common:status.loading")}</LoadingStatus>
          {defaultError ? <Button variant="ghost" onClick={refreshDefault}>{t("accounts:actions.retryDefault")}</Button> : null}
          {defaultSkin.sourceVersion ? <p className="vx-appearance-muted">{t("accounts:default.sourceVersion", { version: defaultSkin.sourceVersion })}</p> : null}
          {defaultSkin.isFallback ? <p className="vx-appearance-muted">{t("accounts:default.fallback")}</p> : null}
        </div>
      ) : null}
      </div>
      </SectionPanel>
    </section>
  );
}
