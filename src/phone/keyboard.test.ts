// @vitest-environment jsdom
import { renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { attachKeyboardInset, computeKeyboardInset, useKeyboardInset } from "./keyboard";

class FakeViewport extends EventTarget {
  height: number;
  offsetTop: number;

  constructor(height: number, offsetTop: number) {
    super();
    this.height = height;
    this.offsetTop = offsetTop;
  }

  set(height: number, offsetTop: number): void {
    this.height = height;
    this.offsetTop = offsetTop;
    this.dispatchEvent(new Event("resize"));
  }
}

describe("keyboard inset", () => {
  const originalVisualViewport = window.visualViewport;
  const originalInnerHeight = window.innerHeight;

  afterEach(() => {
    document.documentElement.style.removeProperty("--kb");
    Object.defineProperty(window, "visualViewport", {
      configurable: true,
      value: originalVisualViewport,
    });
    Object.defineProperty(window, "innerHeight", {
      configurable: true,
      value: originalInnerHeight,
    });
  });

  it("computes layout minus visual height minus offsetTop and clamps at 0", () => {
    expect(computeKeyboardInset(844, 526, 0)).toBe(318);
    expect(computeKeyboardInset(844, 526, 18)).toBe(300);
    expect(computeKeyboardInset(844, 900, 0)).toBe(0);
    expect(computeKeyboardInset(844, 526, 400)).toBe(0);
  });

  it("updates --kb on visualViewport events and removes it on unmount", () => {
    const vv = new FakeViewport(844, 0);
    Object.defineProperty(window, "innerHeight", { configurable: true, value: 844 });
    Object.defineProperty(window, "visualViewport", { configurable: true, value: vv });

    const { unmount } = renderHook(() => useKeyboardInset());
    expect(document.documentElement.style.getPropertyValue("--kb")).toBe("0px");

    vv.set(500, 24);
    expect(document.documentElement.style.getPropertyValue("--kb")).toBe("320px");

    vv.offsetTop = 10;
    vv.dispatchEvent(new Event("scroll"));
    expect(document.documentElement.style.getPropertyValue("--kb")).toBe("334px");

    unmount();
    expect(document.documentElement.style.getPropertyValue("--kb")).toBe("");
  });

  it("measures again after focus moves, when the viewport sent no event", () => {
    vi.useFakeTimers();
    const vv = new FakeViewport(844, 0);
    Object.defineProperty(window, "innerHeight", { configurable: true, value: 844 });
    Object.defineProperty(window, "visualViewport", { configurable: true, value: vv });
    const detach = attachKeyboardInset();

    window.dispatchEvent(new FocusEvent("focusin"));
    vv.height = 464; // changed quietly, as the tick-mark bar does
    vi.advanceTimersByTime(700);
    expect(document.documentElement.style.getPropertyValue("--kb")).toBe("380px");

    detach();
    vi.useRealTimers();
  });

  it("measures from the bottom of a shell taller than innerHeight", () => {
    const vv = new FakeViewport(785, 0);
    Object.defineProperty(window, "innerHeight", { configurable: true, value: 785 });
    Object.defineProperty(window, "visualViewport", { configurable: true, value: vv });
    const shell = document.createElement("div");
    shell.className = "app-shell";
    Object.defineProperty(shell, "clientHeight", { value: 844 });
    document.body.appendChild(shell);

    const detach = attachKeyboardInset();
    // No keyboard: the 59px strip is not an inset.
    expect(document.documentElement.style.getPropertyValue("--kb")).toBe("0px");
    vv.set(508, 0);
    expect(document.documentElement.style.getPropertyValue("--kb")).toBe("336px");
    detach();
    shell.remove();
  });

  it("clears --kb when visualViewport is unavailable", () => {
    Object.defineProperty(window, "visualViewport", { configurable: true, value: undefined });
    document.documentElement.style.setProperty("--kb", "120px");

    const detach = attachKeyboardInset(window, document.documentElement);
    expect(document.documentElement.style.getPropertyValue("--kb")).toBe("");
    detach();
    expect(document.documentElement.style.getPropertyValue("--kb")).toBe("");
  });
});
