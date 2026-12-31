import { useId, type ReactNode } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useSession } from "../../app/SessionGate";
import { AccountControls } from "./AccountControls";
import { fetchAccountRights } from "./api";
import { useAccountProfile } from "./hooks";
import {
  ACCOUNT_RIGHTS_FIELDS,
  accountDescription,
  accountRightsStatusText,
  formatAccountRightsField,
  isLoggedInProfile,
} from "./model";

export interface AccountRightsFieldView {
  key: string;
  label: string;
  value: string;
}

export interface AccountRightsPanelProps {
  description: string;
  statusText: string;
  fields: AccountRightsFieldView[];
  rightsLoading: boolean;
  onRefresh: () => void;
  controls?: ReactNode;
  accountError?: string;
  onRetryAccount?: () => void;
}

export function AccountRightsPanel({
  description,
  statusText,
  fields,
  rightsLoading,
  onRefresh,
  controls,
  accountError,
  onRetryAccount,
}: AccountRightsPanelProps) {
  const titleId = useId();
  return (
    <section className="setting-card" aria-labelledby={titleId}>
      <h2 className="setting-card-title" id={titleId}>
        🦆 光鸭网盘账号状态
      </h2>
      <p>{description}</p>
      {accountError && (
        <div className="legacy-alert" role="alert">
          <span>{accountError}</span>
          {onRetryAccount && (
            <button
              type="button"
              className="btn-secondary btn-sm"
              onClick={onRetryAccount}
            >
              重试账号查询
            </button>
          )}
        </div>
      )}
      <p role="status" className="legacy-status-line">
        {statusText}
      </p>
      <dl className="legacy-rights-grid">
        {fields.map((field) => (
          <div key={field.key} className="legacy-rights-item">
            <dt>{field.label}</dt>
            <dd>{field.value}</dd>
          </div>
        ))}
      </dl>
      <div className="legacy-row">
        {controls}
        <button
          type="button"
          className="btn-secondary btn-sm"
          disabled={rightsLoading}
          onClick={onRefresh}
        >
          {rightsLoading ? "正在刷新权益…" : "🔄 刷新权益"}
        </button>
      </div>
    </section>
  );
}

export function AccountRightsCard() {
  const profileQuery = useAccountProfile();
  const session = useSession();
  const client = useQueryClient();
  const rightsQuery = useQuery({
    queryKey: ["account", "rights"],
    queryFn: ({ signal }) => fetchAccountRights(signal),
    enabled: false,
    staleTime: Infinity,
  });
  const profile = profileQuery.data ?? null;
  const rights = rightsQuery.data ?? profile?.rights ?? null;
  const rightsLoading = rightsQuery.isFetching;

  function refreshRights() {
    if (rightsQuery.isFetching) return;
    void rightsQuery.refetch({ cancelRefetch: false });
  }

  function handleAccountChanged() {
    void client.removeQueries({ queryKey: ["account", "rights"], exact: true });
    void client.invalidateQueries({ queryKey: ["account"] });
    session.resetAccount();
  }

  const fields = ACCOUNT_RIGHTS_FIELDS.map((field) => ({
    key: field.key,
    label: field.label,
    value: formatAccountRightsField(rights, field),
  }));

  return (
    <AccountRightsPanel
      description={
        profileQuery.isPending ? "正在读取账号…" : accountDescription(profile)
      }
      statusText={accountRightsStatusText(rights, rightsLoading)}
      fields={fields}
      rightsLoading={rightsLoading}
      onRefresh={refreshRights}
      accountError={profileQuery.error ? "读取账号失败" : undefined}
      onRetryAccount={
        profileQuery.error ? () => void profileQuery.refetch() : undefined
      }
      controls={
        profileQuery.data ? (
          <AccountControls
            loggedIn={isLoggedInProfile(profile)}
            loginLabel="📱 扫码登录账号"
            logoutLabel="🚪 退出当前账号"
            onChanged={handleAccountChanged}
          />
        ) : undefined
      }
    />
  );
}
