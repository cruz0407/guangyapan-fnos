export interface HostViewportMetrics {
  touch: boolean;
  screenWidth: number;
  screenHeight: number;
  innerWidth: number;
  devicePixelRatio: number;
  mobileUserAgent: boolean;
}

/**
 * Legacy `watchHostViewport` parity: embedded hosts may fit a desktop-width
 * layout viewport into a phone screen. Compute the compensating scale used to
 * rebase media queries and restore physical 44 px touch targets.
 */
export function computeHostScale(input: HostViewportMetrics): number {
  const short = Math.min(input.screenWidth, input.screenHeight);
  const long = Math.max(input.screenWidth, input.screenHeight);
  const physical =
    short >= 1024 &&
    long >= short * 1.9 &&
    input.devicePixelRatio >= 2 &&
    input.mobileUserAgent;
  const density = physical ? input.devicePixelRatio : 1;
  const width = Math.max(320, input.screenWidth / density);
  const shortCss = short / density;
  return input.touch &&
    shortCss > 0 &&
    shortCss <= 540 &&
    input.innerWidth >= 1.25 * width
    ? input.innerWidth / width
    : 1;
}

interface MediaSnapshot {
  media: { mediaText: string };
  original: string;
}

function collectMediaRules(seen: WeakSet<CSSMediaRule>): MediaSnapshot[] {
  const snapshots: MediaSnapshot[] = [];
  // Distinct @media blocks often share a breakpoint. Every block must be
  // rebased, not just the first occurrence of each media string.
  for (const sheet of Array.from(document.styleSheets)) {
    let rules: CSSRuleList;
    try {
      rules = sheet.cssRules;
    } catch {
      continue;
    }
    for (const rule of Array.from(rules)) {
      if (typeof CSSMediaRule === "undefined") break;
      if (!(rule instanceof CSSMediaRule) || seen.has(rule)) continue;
      seen.add(rule);
      const original = rule.media.mediaText;
      if (!/(?:width|height):/.test(original)) continue;
      snapshots.push({ media: rule.media, original });
    }
  }
  return snapshots;
}

/** Port of the legacy host viewport watcher (no reload, no pinch scale). */
export function installHostViewportWatcher(): () => void {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function")
    return () => {};
  const root = document.documentElement;
  const coarse = window.matchMedia("(pointer: coarse)");
  const noHover = window.matchMedia("(hover: none)");
  const seen = new WeakSet<CSSMediaRule>();
  const rules = collectMediaRules(seen);
  let previous = 1;
  const update = (force = false) => {
    const touch =
      coarse.matches ||
      ((navigator.maxTouchPoints ?? 0) > 0 && noHover.matches);
    const mobileUserAgent =
      Boolean(
        (navigator as Navigator & { userAgentData?: { mobile?: boolean } })
          .userAgentData?.mobile,
      ) || /Mobile|iPhone/i.test(navigator.userAgent);
    const scale = computeHostScale({
      touch,
      screenWidth: window.screen?.width || window.innerWidth,
      screenHeight: window.screen?.height || window.innerHeight,
      innerWidth: window.innerWidth,
      devicePixelRatio: window.devicePixelRatio || 1,
      mobileUserAgent,
    });
    if (!force && scale === previous) return;
    previous = scale;
    for (const item of rules) {
      item.media.mediaText =
        scale === 1
          ? item.original
          : item.original.replace(
              /(\d+)px/g,
              (_match, pixels: string) => `${Number(pixels) * scale}px`,
            );
    }
    root.style.setProperty("--host-scale", String(scale));
    root.classList.toggle("wide-phone", scale > 1);
  };
  // Vite loads route CSS after the first viewport pass. Capture load (it
  // doesn't bubble) and retain each rule's unscaled value exactly once.
  const loaded = (event: Event) => {
    if (
      !(event.target instanceof HTMLLinkElement) ||
      event.target.rel !== "stylesheet"
    )
      return;
    const added = collectMediaRules(seen);
    if (!added.length) return;
    rules.push(...added);
    update(true);
  };
  const resize = () => update();
  update();
  document.addEventListener("load", loaded, true);
  window.addEventListener("resize", resize);
  window.screen?.orientation?.addEventListener?.("change", resize);
  coarse.addEventListener?.("change", resize);
  noHover.addEventListener?.("change", resize);
  return () => {
    document.removeEventListener("load", loaded, true);
    window.removeEventListener("resize", resize);
    window.screen?.orientation?.removeEventListener?.("change", resize);
    coarse.removeEventListener?.("change", resize);
    noHover.removeEventListener?.("change", resize);
    for (const rule of rules) rule.media.mediaText = rule.original;
    root.style.removeProperty("--host-scale");
    root.classList.remove("wide-phone");
  };
}
