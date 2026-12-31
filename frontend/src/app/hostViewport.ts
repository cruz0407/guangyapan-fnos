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

function collectMediaRules(): MediaSnapshot[] {
  const snapshots: MediaSnapshot[] = [];
  const seen = new Set<string>();
  for (const sheet of Array.from(document.styleSheets)) {
    let rules: CSSRuleList;
    try {
      rules = sheet.cssRules;
    } catch {
      continue;
    }
    for (const rule of Array.from(rules)) {
      if (typeof CSSMediaRule === "undefined") break;
      if (!(rule instanceof CSSMediaRule)) continue;
      const original = rule.media.mediaText;
      if (!/(?:width|height):/.test(original) || seen.has(original)) continue;
      seen.add(original);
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
  const rules = collectMediaRules();
  let previous = 1;
  const update = () => {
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
    if (scale === previous) return;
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
  update();
  window.addEventListener("resize", update);
  window.screen?.orientation?.addEventListener?.("change", update);
  coarse.addEventListener?.("change", update);
  noHover.addEventListener?.("change", update);
  return () => {
    window.removeEventListener("resize", update);
    window.screen?.orientation?.removeEventListener?.("change", update);
    coarse.removeEventListener?.("change", update);
    noHover.removeEventListener?.("change", update);
  };
}
