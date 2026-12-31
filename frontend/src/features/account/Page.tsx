import { AccountRightsCard } from "./AccountRightsCard";
import { WebPasswordCard } from "./WebPasswordCard";
import styles from "./account.module.css";

export default function AccountPage() {
  return (
    <div className={styles.page}>
      <h1>账号</h1>
      <AccountRightsCard />
      <WebPasswordCard />
    </div>
  );
}
