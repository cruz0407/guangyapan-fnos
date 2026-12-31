import { useQueryClient } from "@tanstack/react-query";
import { AccountRightsCard } from "../account/AccountRightsCard";
import { WebPasswordCard } from "../account/WebPasswordCard";
import { IntegrationCard } from "../integrations/IntegrationCard";
import { UpdateCard } from "../updates/UpdateCard";
import { useSettingsQuery, SETTINGS_QUERY_KEY } from "./hooks";
import type { Settings } from "./model";
import { SettingsPanel } from "./SettingsPanel";
import styles from "./settings.module.css";

export { SettingsPanel } from "./SettingsPanel";

export default function SettingsPage() {
  const query = useSettingsQuery();
  const client = useQueryClient();
  const settings = query.data ?? null;
  const loadError = query.error instanceof Error ? query.error.message : "";
  return (
    <div className={styles.stack}>
      <h1>设置</h1>
      <SettingsPanel
        settings={settings}
        loading={query.isPending}
        error={loadError}
        onRetry={() => void query.refetch()}
      />
      <AccountRightsCard />
      <WebPasswordCard
        enabled={settings?.web_password_enabled}
        onEnabledChange={(enabled) => {
          client.setQueryData<Settings>(SETTINGS_QUERY_KEY, (previous) =>
            previous
              ? { ...previous, web_password_enabled: enabled }
              : previous,
          );
        }}
      />
      <IntegrationCard />
      <UpdateCard
        version={settings?.version}
        githubUrl={settings?.github_url}
      />
    </div>
  );
}
