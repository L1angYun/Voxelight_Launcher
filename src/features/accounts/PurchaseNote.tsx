import { useTranslation } from "react-i18next";
import { ExternalLink } from "../../components/ui/ExternalLink";
import { Notice } from "../../components/ui/Notice";
import { desktop } from "../../lib/launcher";

/** minecraft.net sends the visitor on to the store page in their own language. */
const MINECRAFT_STORE_URL = "https://www.minecraft.net/store/minecraft-java-bedrock-edition-pc";

/** Shown wherever an offline player can be added, until a Microsoft account is in the list. */
export function PurchaseNote({ hasMicrosoftAccount }: { hasMicrosoftAccount: boolean }) {
  const { t } = useTranslation();
  return hasMicrosoftAccount ? null : <Notice live="off" className="vx-purchase-note">
    {t("accounts:offline.purchase")}{" "}
    <ExternalLink url={MINECRAFT_STORE_URL} desktop={desktop}>{t("accounts:offline.purchaseLink")}</ExternalLink>
  </Notice>;
}
