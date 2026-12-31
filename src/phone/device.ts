import { useEffect, useState } from "react";

export const WIDE_QUERY = "(min-width: 900px)";
export const RIGHT_COLLAPSIBLE_QUERY = "(min-width: 900px) and (max-width: 1180px)";

export type DeviceKind = "iphone" | "mac" | "linux" | "computer";
export type BrowserKind = "safari" | "chromium" | "other";

export function matchesMedia(query: string, win: Window = window): boolean {
  if (typeof win.matchMedia !== "function") {
    return false;
  }
  return win.matchMedia(query)?.matches ?? false;
}

export function useMedia(query: string): boolean {
  const [matches, setMatches] = useState(() => matchesMedia(query));

  useEffect(() => {
    if (typeof window.matchMedia !== "function") {
      setMatches(false);
      return;
    }
    const mql = window.matchMedia(query);
    if (!mql) {
      setMatches(false);
      return;
    }
    setMatches(mql.matches);
    const onChange = (event: MediaQueryListEvent) => {
      setMatches(event.matches);
    };
    if (typeof mql.addEventListener === "function") {
      mql.addEventListener("change", onChange);
      return () => {
        mql.removeEventListener("change", onChange);
      };
    }
    if (typeof mql.addListener === "function") {
      mql.addListener(onChange);
      return () => {
        mql.removeListener(onChange);
      };
    }
    return undefined;
  }, [query]);

  return matches;
}

export function useWide(): boolean {
  return useMedia(WIDE_QUERY);
}

export function useRightCollapsible(): boolean {
  return useMedia(RIGHT_COLLAPSIBLE_QUERY);
}

export function isStandalone(win: Window = window): boolean {
  const nav = win.navigator as Navigator & { standalone?: boolean };
  if (nav.standalone === true) {
    return true;
  }
  if (typeof win.matchMedia === "function") {
    return win.matchMedia("(display-mode: standalone)")?.matches ?? false;
  }
  return false;
}

export function detectDevice(nav: Navigator = navigator): DeviceKind {
  const ua = nav.userAgent || "";
  const uaDataPlatform =
    (nav as Navigator & { userAgentData?: { platform?: string } }).userAgentData?.platform || "";
  const platform = uaDataPlatform || nav.platform || "";

  if (/iPhone/i.test(ua) || /iPhone/i.test(platform)) {
    return "iphone";
  }
  const isIpad =
    /iPad/i.test(ua) ||
    (/Mac/i.test(platform) && typeof nav.maxTouchPoints === "number" && nav.maxTouchPoints > 1);
  if (isIpad || /Android/i.test(ua)) {
    return "computer";
  }
  if (/Mac/i.test(platform) || /Macintosh|Mac OS X/i.test(ua)) {
    return "mac";
  }
  if (/Linux|X11/i.test(platform) || /Linux|X11/i.test(ua)) {
    return "linux";
  }
  return "computer";
}

export function detectBrowser(nav: Navigator = navigator): BrowserKind {
  const ua = nav.userAgent || "";
  if (/\b(Chrome|Chromium|CriOS|Edg|EdgiOS|OPR)\b/i.test(ua)) {
    return "chromium";
  }
  if (/\bSafari\b/i.test(ua)) {
    return "safari";
  }
  return "other";
}

export function deviceLabel(kind: DeviceKind): string {
  return kind === "iphone" ? "this iPhone" : "this device";
}

export function suggestedDeviceName(kind: DeviceKind): string {
  switch (kind) {
    case "iphone":
      return "iPhone";
    case "mac":
      return "Mac";
    case "linux":
      return "Linux PC";
    case "computer":
      return "Computer";
  }
}
