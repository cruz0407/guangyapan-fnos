import { useQueryClient } from "@tanstack/react-query";
import { AccountRightsCard } from "../account/AccountRightsCard";
import { WebPasswordCard } from "../account/WebPasswordCard";
import { IntegrationCard } from "../integrations/IntegrationCard";
import { UpdateCard } from "../updates/UpdateCard";
import { useSettingsQuery, SETTINGS_QUERY_KEY } from "./hooks";
import type { Settings } from "./model";
import { SettingsPanel } from "./SettingsPanel";

export { SettingsPanel } from "./SettingsPanel";

export interface SettingsPageProps {
  /** NAS directory picker supplied by the integrator (feature B dialog). */
  onPickFolder?: (
    currentPath: string,
  ) => Promise<string | null> | string | null;
  /** Lets the header Web lock button follow password enable/disable live. */
  onPasswordEnabledChange?: (enabled: boolean) => void;
}

export default function SettingsPage({
  onPickFolder,
  onPasswordEnabledChange,
}: SettingsPageProps = {}) {
  const query = useSettingsQuery();
  const client = useQueryClient();
  const settings = query.data ?? null;
  const loadError = query.error instanceof Error ? query.error.message : "";
  return (
    <div
      style={{
        display: "flex",
        flexDirection: "column",
        flex: 1,
        minHeight: 0,
        overflowY: "auto",
      }}
    >
      <h1 className="sr-only">设置</h1>
      <div className="settings-grid">
        <SettingsPanel
          settings={settings}
          loading={query.isPending}
          error={loadError}
          onRetry={() => void query.refetch()}
          onPickFolder={onPickFolder}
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
            onPasswordEnabledChange?.(enabled);
          }}
        />
        <IntegrationCard />
        <UpdateCard
          version={settings?.version}
          githubUrl={settings?.github_url}
        />
      </div>
    </div>
  );
}
