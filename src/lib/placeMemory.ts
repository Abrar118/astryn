import { placeForView, type NavPlaceId, type NavView } from "@/lib/modules";
import type { ViewKind } from "@/lib/paneModel";

/** Persisted map of sidebar place id -> last active view in that place. */
export const PLACE_LAST_VIEW_KEY = "astryn.placeLastView";

function readMap(): Partial<Record<NavPlaceId, NavView>> {
  try {
    const raw = localStorage.getItem(PLACE_LAST_VIEW_KEY);
    if (!raw) return {};
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return {};
    return parsed as Partial<Record<NavPlaceId, NavView>>;
  } catch {
    return {};
  }
}

/** Remember `view` as the last screen visited in its sidebar place. */
export function rememberPlaceView(view: ViewKind): void {
  const place = placeForView(view);
  if (!place || view === "issue") return;
  try {
    const map = readMap();
    if (map[place.id] === view) return;
    map[place.id] = view;
    localStorage.setItem(PLACE_LAST_VIEW_KEY, JSON.stringify(map));
  } catch {
    // Storage unavailable — skip persistence silently.
  }
}

/** Resolve which screen clicking `placeId` opens: last used if still active, else its first. */
export function resolvePlaceView(placeId: NavPlaceId, activeViews: readonly NavView[]): NavView {
  const remembered = readMap()[placeId];
  if (remembered && activeViews.includes(remembered)) return remembered;
  return activeViews[0];
}
