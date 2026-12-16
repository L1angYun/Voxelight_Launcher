import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Activity, Check, Copy, Info, ShieldAlert, ShieldCheck, Wifi } from "lucide-react";
import { Button } from "../../components/ui/Button";
import { EmptyState } from "../../components/ui/Feedback";
import { Notice } from "../../components/ui/Notice";
import { StatusMark, type StatusMarkState } from "../../components/ui/StatusMark";
import { useToast } from "../../components/ui/ToastProvider";
import { copyText } from "../../lib/clipboard";
import { ICON } from "../../design/icons";
import { formatDate } from "../../i18n/format";
import { LumenHelpButton } from "../../components/LumenHelpButton";
import { LatticePlaceholder } from "../../visual/lattice/LatticePlaceholder";
import type { useMultiplayer } from "./useMultiplayer";

function formatDirectAddress(ip: string, port: number, ipv6: boolean): string {
  return ipv6 ? `[${ip}]:${port}` : `${ip}:${port}`;
}

export function NetworkCheckPanel({ model }: { model: ReturnType<typeof useMultiplayer> }) {
  const { t, i18n } = useTranslation();
  const { notify } = useToast();
  const { networkReport: report, networkBusy, runNetworkCheck, currentManaged } = model;
  const managedPort = currentManaged ? currentManaged.launchPort ?? currentManaged.settings.port : undefined;
  const [portInput, setPortInput] = useState(() => String(managedPort ?? 25565));
  const [copiedTarget, setCopiedTarget] = useState<string>("");
  const needsNatHelp = Boolean(
    report &&
      (report.cgnatSuspected ||
        report.natType === "addressPortDependent" ||
        report.natType === "unreachable" ||
        report.natType === "proxied"),
  );

  useEffect(() => {
    if (managedPort != null) {
      setPortInput(String(managedPort));
      setCopiedTarget("");
    }
  }, [managedPort]);

  const parsedPort = Number(portInput.trim());
  const portValid = portInput.trim().length > 0 && Number.isInteger(parsedPort) && parsedPort >= 1 && parsedPort <= 65535;
  const effectivePort = portValid ? parsedPort : 25565;

  const directV6 = report?.directConnectIpv6 && report.ipv6.publicIp
    ? formatDirectAddress(report.ipv6.publicIp, effectivePort, true)
    : null;
  const directV4 = report?.directConnectIpv4 && report.ipv4.publicIp
    ? formatDirectAddress(report.ipv4.publicIp, effectivePort, false)
    : null;

  async function copyAddress(value: string) {
    const done = await copyText(value);
    setCopiedTarget(done ? value : "");
    if (!done) notify({ id: "clipboard", message: t("common:errorPanel.copyFailed"), kind: "error" });
  }

  const verdict = report ? verdictFor(report.natType) : null;
  const tunnel = Boolean(report?.advice.some((item) => item.code === "ipv4TunnelDetected"));
  // Measured on its own: a tunnel hides the mixed-egress advice, not the result.
  const consistent = report?.ipv4.publicIpConsistent ?? null;
  const mixed = consistent === false;
  const proxied = report?.natType === "proxied" || tunnel;
  const stunState: StatusMarkState = report && report.ipv4.probesSucceeded > 0 ? "good" : "offline";
  const mirrorState: StatusMarkState = mixed ? "slow" : consistent ? "good" : "unknown";
  const proxyState: StatusMarkState = proxied ? "slow" : report?.ipv4.available ? "good" : "unknown";
  const stunText = report
    ? report.ipv4.probesSucceeded > 0
      ? t("multiplayer:network.stunReplies", { count: report.ipv4.probesSucceeded, total: report.ipv4.probesAttempted ?? report.stunHostsQueried.length })
      : t("multiplayer:network.stunNone")
    : "";
  const mirrorText = mixed
    ? t("multiplayer:network.mirrorMixed")
    : consistent
      ? t("multiplayer:network.mirrorStable")
      : t("multiplayer:network.mirrorUnmeasured");
  const proxyText = proxied
    ? t("multiplayer:network.proxyDetected")
    : report?.ipv4.available
      ? t("multiplayer:network.proxyNone")
      : t("multiplayer:network.proxyUnmeasured");
  const mapping = report && report.ipv4.localPort != null && report.ipv4.mappedPort != null
    ? t("multiplayer:network.portMapping", { local: report.ipv4.localPort, mapped: report.ipv4.mappedPort })
    : report?.ipv4.mappedPort != null
      ? String(report.ipv4.mappedPort)
      : t("multiplayer:network.none");

  return (
    <div className="vx-network-check">
      {!report ? (
        <div className="vx-panel vx-network-empty" aria-busy={networkBusy || undefined}>
          <EmptyState
            variant="panel"
            icon={<Wifi size={ICON.xl} />}
            title={t("multiplayer:network.emptyTitle")}
            description={t("multiplayer:network.emptyDescription")}
            action={
              <Button
                variant="primary"
                icon={<Activity />}
                loading={networkBusy}
                disabled={networkBusy}
                onClick={() => void runNetworkCheck()}
              >
                {t("multiplayer:network.runCheck")}
              </Button>
            }
          />
          {networkBusy ? <LatticePlaceholder active rows={3} variant="row" /> : null}
          <p className="vx-network-privacy">{t("multiplayer:network.privacyNote")}</p>
        </div>
      ) : (
        <div className="vx-network-results">
          <Notice className="vx-network-verdict" tone={verdict?.tone ?? "info"} live="status" title={t("multiplayer:network.verdict")}>
            <div className="vx-network-verdict__row">
              <StatusMark size="md" state={verdict?.mark ?? "unknown"} />
              <span>{t(`multiplayer:network.natSummary.${report.natType}`)}</span>
            </div>
          </Notice>

          <div className="vx-panel vx-network-panel">
            <header className="vx-network-panel__head">
              <div className="vx-network-panel__titles">
                <h2>{t("multiplayer:network.resultsTitle")}</h2>
                <p>{t("multiplayer:network.description")}</p>
              </div>
              <div className="vx-action-row">
                <Button
                  variant="secondary"
                  icon={<Activity />}
                  loading={networkBusy}
                  disabled={networkBusy}
                  onClick={() => void runNetworkCheck()}
                >
                  {t("multiplayer:network.rerunCheck")}
                </Button>
                <LumenHelpButton
                  when={needsNatHelp}
                  label={t("shell:assistant.wake.askNetwork")}
                  reason={t("shell:assistant.wake.networkReason")}
                  prompt={t("shell:assistant.wake.networkPrompt", { natType: report.natType })}
                />
              </div>
            </header>

            {networkBusy ? <LatticePlaceholder active rows={2} variant="row" /> : null}

            <div className="vx-network-grid">
              <section className="vx-well vx-network-well" aria-labelledby="network-addresses-title">
                <h3 id="network-addresses-title">{t("multiplayer:network.publicIp")}</h3>
                <dl className="vx-network-kv">
                  <div>
                    <dt>{t("multiplayer:network.ipv4Title")}</dt>
                    <dd className="vx-mono">{report.ipv4.publicIp ?? t("multiplayer:network.none")}</dd>
                  </div>
                  <div>
                    <dt>{t("multiplayer:network.ipv6Title")}</dt>
                    <dd className="vx-mono">{report.ipv6.publicIp ?? t("multiplayer:network.none")}</dd>
                    <span className="vx-network-kv__note">{t(`multiplayer:network.ipv6Status.${report.ipv6.status}`)}</span>
                  </div>
                </dl>
                <label className="vx-network-port">
                  <span>{t("multiplayer:fields.port")}</span>
                  <input
                    type="number"
                    min={1}
                    max={65535}
                    aria-label={t("multiplayer:network.directPort")}
                    aria-invalid={!portValid}
                    value={portInput}
                    onChange={(event) => {
                      setPortInput(event.target.value);
                      setCopiedTarget("");
                    }}
                  />
                </label>
                {directV6 || directV4 ? (
                  <div className="vx-network-addresses">
                    <span className="vx-network-direct__title">{t("multiplayer:network.directTitle")}</span>
                    {directV6 ? (
                    <div className="vx-network-address-row">
                      <strong>{t("multiplayer:network.directIpv6Label")}</strong>
                      <div className="vx-network-address-row__value">
                        <code className="vx-mono">{directV6}</code>
                        <Button
                          size="sm"
                          variant="secondary"
                          disabled={!portValid}
                          icon={copiedTarget === directV6 ? <Check size={ICON.sm} /> : <Copy size={ICON.sm} />}
                          onClick={() => void copyAddress(directV6)}
                        >
                          {copiedTarget === directV6 ? t("multiplayer:network.copied") : t("multiplayer:network.copyAddress")}
                        </Button>
                      </div>
                    </div>
                  ) : null}
                  {directV4 ? (
                    <div className="vx-network-address-row">
                      <strong>{t("multiplayer:network.directIpv4Label")}</strong>
                      <div className="vx-network-address-row__value">
                        <code className="vx-mono">{directV4}</code>
                        <Button
                          size="sm"
                          variant="secondary"
                          disabled={!portValid}
                          icon={copiedTarget === directV4 ? <Check size={ICON.sm} /> : <Copy size={ICON.sm} />}
                          onClick={() => void copyAddress(directV4)}
                        >
                          {copiedTarget === directV4 ? t("multiplayer:network.copied") : t("multiplayer:network.copyAddress")}
                        </Button>
                      </div>
                    </div>
                  ) : null}
                  </div>
                ) : null}
              </section>

              <section className="vx-well vx-network-well" aria-labelledby="network-reachability-title">
                <h3 id="network-reachability-title">{t("multiplayer:network.reachabilityTitle")}</h3>
                <ul className="vx-network-reach">
                  <li>
                    <StatusMark size="md" state={stunState} />
                    <div><span className="vx-network-reach__label">{t("multiplayer:network.stunLabel")}</span><span className="vx-network-reach__value">{stunText}</span></div>
                  </li>
                  <li>
                    <StatusMark size="md" state={mirrorState} />
                    <div><span className="vx-network-reach__label">{t("multiplayer:network.mirrorLabel")}</span><span className="vx-network-reach__value">{mirrorText}</span></div>
                  </li>
                  <li>
                    <StatusMark size="md" state={proxyState} />
                    <div><span className="vx-network-reach__label">{t("multiplayer:network.proxyLabel")}</span><span className="vx-network-reach__value">{proxyText}</span></div>
                  </li>
                </ul>
              </section>

              <section className="vx-well vx-network-well" aria-labelledby="network-nat-title">
                <h3 id="network-nat-title">{t("multiplayer:network.natTitle")}</h3>
                <dl className="vx-network-kv">
                  <div>
                    <dt>{t("multiplayer:network.natTypeLabel")}</dt>
                    <dd>{t(`multiplayer:network.natType.${report.natType}`)}</dd>
                  </div>
                  <div>
                    <dt>{t("multiplayer:network.mappedPort")}</dt>
                    <dd className="vx-mono">{mapping}</dd>
                  </div>
                  <div>
                    <dt>{t("multiplayer:network.cgnatLabel")}</dt>
                    <dd>{report.cgnatSuspected ? t("multiplayer:network.cgnatBadge") : t("multiplayer:network.cgnatNone")}</dd>
                  </div>
                </dl>
                <div className="vx-network-advice-block">
                  <h4>{t("multiplayer:network.adviceTitle")}</h4>
                  <ul className="vx-network-advice">
                    {report.advice.map((item) => {
                      const Icon = item.severity === "good" ? ShieldCheck : item.severity === "warn" ? ShieldAlert : Info;
                      return (
                        <li key={item.code} data-severity={item.severity}>
                          <Icon size={ICON.md} aria-hidden="true" />
                          <span>{t(`multiplayer:network.advice.${item.code}`)}</span>
                        </li>
                      );
                    })}
                  </ul>
                </div>
              </section>
            </div>

            <footer className="vx-network-footer">
              {report.stunHostsQueried.length > 0
                ? <span>{t("multiplayer:network.stunHosts", { hosts: report.stunHostsQueried.join(", ") })}</span>
                : null}
              <span>{t("multiplayer:network.checkedAt", { time: formatDate(report.checkedAt, i18n.language, { dateStyle: "medium", timeStyle: "short", timeZone: undefined }) })}</span>
            </footer>
          </div>
        </div>
      )}
    </div>
  );
}

function verdictFor(natType: string): { tone: "success" | "warning" | "info"; mark: StatusMarkState } {
  switch (natType) {
    case "openInternet":
    case "endpointIndependent":
      return { tone: "success", mark: "good" };
    case "unreachable":
      return { tone: "warning", mark: "offline" };
    case "addressPortDependent":
    case "proxied":
      return { tone: "warning", mark: "slow" };
    default:
      return { tone: "info", mark: "warn" };
  }
}
