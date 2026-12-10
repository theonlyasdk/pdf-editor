const listeners = new Set<() => void>();

// WebView2 can update its pixel ratio without delivering a resize or resolution event.
export function watchDevicePixelRatio(onChange: () => void): void {
  listeners.add(onChange);
  if (listeners.size > 1) return;

  let ratio = window.devicePixelRatio;
  let resolution = window.matchMedia(`(resolution: ${ratio}dppx)`);
  const check = () => {
    const next = window.devicePixelRatio;
    if (next === ratio) return;
    ratio = next;
    resolution.removeEventListener("change", check);
    resolution = window.matchMedia(`(resolution: ${ratio}dppx)`);
    resolution.addEventListener("change", check);
    for (const listener of listeners) listener();
  };

  resolution.addEventListener("change", check);
  window.addEventListener("resize", check, { passive: true });
  window.setInterval(() => {
    if (document.visibilityState === "visible") check();
  }, 250);
}
