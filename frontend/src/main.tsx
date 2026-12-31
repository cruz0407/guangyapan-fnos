import { createRoot } from "react-dom/client";
import { Shell } from "./app/Shell";
import { SessionGate } from "./app/SessionGate";
import { ErrorBoundary } from "./shared/ui";
import "./shared/tokens.css";
import "./shared/app.css";
import { installHostViewportWatcher } from "./app/hostViewport";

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
