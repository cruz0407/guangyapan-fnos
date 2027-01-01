import { createRoot } from "react-dom/client";
import { Shell } from "./app/Shell";
import { SessionGate } from "./app/SessionGate";
import { ErrorBoundary } from "./shared/ui";
import "./shared/tokens.css";
import "./shared/app.css";
import { installHostViewportWatcher } from "./app/hostViewport";

// Apply the saved palette before the gate, not only after Shell mounts.
try {
  if (localStorage.getItem("gyp_theme") === "light")
    document.body.dataset.theme = "light";
} catch {
  /* storage may be unavailable in embedded frames */
}
installHostViewportWatcher();
const root = document.getElementById("root");
if (root)
  createRoot(root).render(
    <ErrorBoundary>
      <SessionGate>
        <Shell />
      </SessionGate>
    </ErrorBoundary>,
  );
