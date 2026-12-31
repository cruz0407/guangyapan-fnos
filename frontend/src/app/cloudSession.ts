const CHANNEL_NAME = "guangya:cloud-account";
const STORAGE_KEY = "gyp_cloud_account_generation";

type Listener = () => void;
const listeners = new Set<Listener>();
let channel: BroadcastChannel | null = null;
let listening = false;

function emitExternalChange() {
  for (const listener of [...listeners]) {
    try {
      listener();
    } catch {
      /* keep notifying other windows */
    }
  }
}

function ensureListening() {
  if (listening || typeof window === "undefined") return;
  listening = true;
  if (typeof BroadcastChannel !== "undefined") {
    try {
      const bus = new BroadcastChannel(CHANNEL_NAME);
      bus.addEventListener("message", (event: MessageEvent) => {
        const data: unknown = event.data;
        if (
          typeof data === "object" &&
          data !== null &&
          (data as { type?: unknown }).type === "cloud-account-changed"
        )
          emitExternalChange();
      });
      channel = bus;
    } catch {
      channel = null;
    }
  }
  window.addEventListener("storage", (event) => {
    if (event.key === STORAGE_KEY && event.newValue) emitExternalChange();
  });
}

/**
 * Announces a cloud account login/logout/switch to other tabs of the same
 * origin. Only a random generation marker is broadcast — never tokens, names,
 * file rows or any account data. Each window re-validates `/api/user` before
 * restoring private UI.
 */
export function announceCloudAccountChanged(): void {
  ensureListening();
  const marker = `${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
  try {
    channel?.postMessage({ type: "cloud-account-changed", marker });
  } catch {
    /* BroadcastChannel unavailable: storage event still fires other tabs */
  }
  try {
    localStorage.setItem(STORAGE_KEY, marker);
  } catch {
    /* storage blocked by host */
  }
}

export function subscribeCloudAccountChanges(listener: Listener): () => void {
  ensureListening();
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

/** Test seam: drops registered listeners without closing the channel. */
export function resetCloudAccountSyncForTests(): void {
  listeners.clear();
}
