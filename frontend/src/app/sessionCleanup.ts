import { resetUploadJobs } from "../features/uploads/controller";
import { resetTransferSettings } from "../features/transfers/settingsStore";
import { closeDownloadPrompt } from "../features/transfers/downloadLauncher";

/**
 * Drops module-level feature state that lives above the per-session
 * QueryClient: pending upload controllers, cached transfer settings and any
 * open NAS download confirmation. Called on Web lock, session expiry and
 * cloud account switch from `SessionGate`.
 */
export function resetFeatureSessionState(): void {
  closeDownloadPrompt();
  resetUploadJobs();
  resetTransferSettings();
}
