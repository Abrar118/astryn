// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { QueryClient, QueryObserver } from "@tanstack/react-query";
import { liveSync, MINUTE, syncOnFocus } from "./liveSync";

afterEach(() => vi.useRealTimers());

describe("syncOnFocus", () => {
  it("syncs again only what is older than a minute, and leaves other queries alone", async () => {
    vi.useFakeTimers();
    const qc = new QueryClient();
    const sync = vi.fn(async () => 1);
    const other = vi.fn(async () => 1);
    const stops = [
      new QueryObserver(qc, { queryKey: ["gitlab-sync"], queryFn: sync, ...liveSync(60 * MINUTE) }).subscribe(() => {}),
      new QueryObserver(qc, { queryKey: ["issues"], queryFn: other }).subscribe(() => {}),
      syncOnFocus(qc),
    ];
    await vi.advanceTimersByTimeAsync(10);
    window.dispatchEvent(new Event("focus"));
    await vi.advanceTimersByTimeAsync(10);
    expect(sync).toHaveBeenCalledTimes(1);

    await vi.advanceTimersByTimeAsync(MINUTE);
    window.dispatchEvent(new Event("focus"));
    await vi.advanceTimersByTimeAsync(10);
    expect(sync).toHaveBeenCalledTimes(2);
    expect(other).toHaveBeenCalledTimes(1);
    stops.forEach((stop) => stop());
  });
});
