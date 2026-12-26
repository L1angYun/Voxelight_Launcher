import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { useLauncher } from "../../app/controller/LauncherProvider";
import { events } from "../../lib/launcher";
import { AccountList } from "./AccountList";
import { AppearancePanel } from "./AppearancePanel";
import { LoginDialog } from "./LoginDialog";
import { PageShell, PageHeader } from "../../components/ui/PageShell";
import { Workspace } from "../../components/ui/Workspace";
import { accountSessionUnverified } from "./utils";
import "./accounts.css";

export function AccountsPage() {
  const { t } = useTranslation();
  const {
    data,
    config,
    activeAccount,
    accountAppearance,
    selectedVersionId,
    running,
    reload,
  } = useLauncher();
  const [loginOpen, setLoginOpen] = useState(false);
  // Accounts whose last session refresh failed in this visit. The launcher does not persist a
  // session health flag, so a failed refresh is the signal; a later successful refresh, removal
  // or a new sign-in to the same account clears it.
  const [unverified, setUnverified] = useState<ReadonlySet<string>>(() => new Set());

  function markUnverified(accountId: string, failed: boolean) {
    setUnverified((current) => {
      if (current.has(accountId) === failed) return current;
      const next = new Set(current);
      if (failed) next.add(accountId);
      else next.delete(accountId);
      return next;
    });
  }

  useEffect(() => {
    const dispose = events<string>("launcher://accounts-changed", id => markUnverified(id, false));
    return () => { void dispose.then(stop => stop()); };
  }, []);

  const sessionUnverified = Boolean(activeAccount && accountSessionUnverified(activeAccount, unverified));

  return (
    <PageShell className="vx-accounts-page">
      <PageHeader title={t("accounts:title")} description={t("accounts:subtitle")} />
      <Workspace className="vx-accounts-workspace">
        <AccountList
          accounts={data.accounts}
          activeAccount={activeAccount}
          accountAppearance={accountAppearance}
          unverified={unverified}
          onSessionChecked={markUnverified}
          onChanged={reload}
          onAdd={() => setLoginOpen(true)}
        />
        <AppearancePanel
          gameRunning={running.length > 0}
          account={activeAccount}
          appearance={accountAppearance}
          config={config}
          versionId={selectedVersionId || undefined}
          hasAccounts={data.accounts.length > 0}
          sessionUnverified={sessionUnverified}
          onSignInAgain={() => setLoginOpen(true)}
          onChanged={reload}
        />
      </Workspace>
      <LoginDialog open={loginOpen} onOpenChange={setLoginOpen} config={config}
        builtinClientId={data.capabilities.microsoftBuiltinClientId === true} onChanged={reload}
        hasMicrosoftAccount={data.accounts.some((account) => account.type === "microsoft")}
        onSignedIn={(accountId) => markUnverified(accountId, false)} />
    </PageShell>
  );
}
