import { useEffect } from "react";

/** The keyboard is still sliding in or out at these times after focus moves. */
const SETTLE_MS = [100, 350, 700];

export function computeKeyboardInset(
  layoutHeight: number,
  visualHeight: number,
  offsetTop: number,
): number {
  return Math.max(0, Math.round(layoutHeight - visualHeight - offsetTop));
}

export function attachKeyboardInset(
  win: Window = window,
  root: HTMLElement = win.document.documentElement,
): () => void {
  const vv = win.visualViewport;
  if (!vv) {
    root.style.removeProperty("--kb");
    return () => {
      root.style.removeProperty("--kb");
    };
  }

  const update = () => {
    // On the iPhone home screen the app is taller than `innerHeight` (see
    // `.app-shell`), and the keyboard covers it from its real bottom edge.
    const shell = root.querySelector<HTMLElement>(".app-shell")?.clientHeight ?? 0;
    const height = Math.max(win.innerHeight, shell);
    const inset = computeKeyboardInset(height, vv.height, vv.offsetTop);
    // With no keyboard, that extra strip alone is not an inset.
    root.style.setProperty("--kb", `${inset > height - win.innerHeight ? inset : 0}px`);
  };

  // iOS can report the height before the keyboard's tick-mark bar is up, and
  // then say nothing more, so measure again once it has settled.
  let timers: number[] = [];
  const settle = () => {
    timers.forEach((t) => win.clearTimeout(t));
    timers = SETTLE_MS.map((ms) => win.setTimeout(update, ms));
  };

  update();
  win.addEventListener("focusin", settle);
  win.addEventListener("focusout", settle);
  vv.addEventListener("resize", update);
  vv.addEventListener("scroll", update);
  win.addEventListener("resize", update);

  return () => {
    timers.forEach((t) => win.clearTimeout(t));
    win.removeEventListener("focusin", settle);
    win.removeEventListener("focusout", settle);
    vv.removeEventListener("resize", update);
    vv.removeEventListener("scroll", update);
    win.removeEventListener("resize", update);
    root.style.removeProperty("--kb");
  };
}

export function useKeyboardInset(): void {
  useEffect(() => attachKeyboardInset(), []);
}
