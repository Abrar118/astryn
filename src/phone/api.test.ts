import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  APPROVAL_TIMEOUT_MS,
  Conflict,
  Failed,
  REQUEST_TIMEOUT_MS,
  SignedOut,
  Unreachable,
  createChannel,
  decideApproval,
  deleteChannel,
  getChannels,
  getChat,
  getNews,
  markChannelRead,
  refreshNews,
  request,
  saveNews,
  sendChat,
  summariseNews,
  updateChannel,
} from "./api";

function jsonResponse(status: number, body: unknown): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "Content-Type": "application/json" },
  });
}

describe("phone api", () => {
  const fetchMock = vi.fn<typeof fetch>();

  beforeEach(() => {
    fetchMock.mockReset();
    vi.stubGlobal("fetch", fetchMock);
  });

  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it("uses same-origin credentials and omits content-type on GET", async () => {
    fetchMock.mockResolvedValueOnce(jsonResponse(200, []));
    await getChannels();

    expect(fetchMock).toHaveBeenCalledTimes(1);
    const [url, init] = fetchMock.mock.calls[0];
    expect(url).toBe("/api/channels");
    expect(init?.method).toBe("GET");
    expect(init?.credentials).toBe("same-origin");
    expect(init?.headers).toBeUndefined();
    expect(init?.body).toBeUndefined();
  });

  it("sets JSON content-type and body on every non-GET request", async () => {
    fetchMock
      .mockResolvedValueOnce(jsonResponse(200, { id: 2, name: "Work", purpose: "", lastMessage: null, lastRole: null, lastAt: null, unread: false }))
      .mockResolvedValueOnce(jsonResponse(200, { id: 2, name: "Ops", purpose: "Alerts", lastMessage: null, lastRole: null, lastAt: null, unread: false }))
      .mockResolvedValueOnce(jsonResponse(200, { ok: true }))
      .mockResolvedValueOnce(jsonResponse(200, { ok: true }))
      .mockResolvedValueOnce(jsonResponse(200, []))
      .mockResolvedValueOnce(jsonResponse(202, { ok: true }));

    await createChannel({ name: "Work", purpose: "" });
    await updateChannel(2, { name: "Ops", purpose: "Alerts" });
    await deleteChannel(2);
    await markChannelRead(2);
    await getChat(2);
    await sendChat("hello", 2);

    const calls = fetchMock.mock.calls;
    expect(calls[0][0]).toBe("/api/channels");
    expect(calls[0][1]?.method).toBe("POST");
    expect(calls[0][1]?.headers).toEqual({ "Content-Type": "application/json" });
    expect(calls[0][1]?.body).toBe(JSON.stringify({ name: "Work", purpose: "" }));

    expect(calls[1][0]).toBe("/api/channels/2");
    expect(calls[1][1]?.method).toBe("POST");
    expect(calls[1][1]?.headers).toEqual({ "Content-Type": "application/json" });

    expect(calls[2][0]).toBe("/api/channels/2");
    expect(calls[2][1]?.method).toBe("DELETE");
    expect(calls[2][1]?.headers).toEqual({ "Content-Type": "application/json" });
    expect(calls[2][1]?.body).toBe("{}");

    expect(calls[3][0]).toBe("/api/channels/2/read");
    expect(calls[3][1]?.method).toBe("POST");
    expect(calls[3][1]?.headers).toEqual({ "Content-Type": "application/json" });
    expect(calls[3][1]?.body).toBe("{}");

    expect(calls[4][0]).toBe("/api/chat?channel=2");
    expect(calls[4][1]?.method).toBe("GET");

    expect(calls[5][0]).toBe("/api/chat");
    expect(calls[5][1]?.method).toBe("POST");
    expect(calls[5][1]?.headers).toEqual({ "Content-Type": "application/json" });
    expect(calls[5][1]?.body).toBe(JSON.stringify({ text: "hello", channelId: 2 }));
  });

  it("maps 401 to SignedOut, 409 to Conflict with text, and other errors to Failed", async () => {
    fetchMock.mockResolvedValueOnce(jsonResponse(401, { error: "Sign in required." }));
    await expect(request("GET", "/api/state")).rejects.toBeInstanceOf(SignedOut);

    fetchMock.mockResolvedValueOnce(jsonResponse(409, { error: "Busy." }));
    let caught: unknown;
    try {
      await request("POST", "/api/chat", { text: "hi", channelId: 1 });
    } catch (err) {
      caught = err;
    }
    expect(caught).toBeInstanceOf(Conflict);
    expect((caught as Conflict).text).toBe("Busy.");

    fetchMock.mockResolvedValueOnce(new Response("Plain conflict", { status: 409 }));
    await expect(request("POST", "/api/chat", { text: "hi", channelId: 1 })).rejects.toMatchObject({
      name: "Conflict",
      text: "Plain conflict",
    });

    fetchMock.mockResolvedValueOnce(jsonResponse(500, { error: "Internal error." }));
    let failed: unknown;
    try {
      await request("GET", "/api/brief");
    } catch (err) {
      failed = err;
    }
    expect(failed).toBeInstanceOf(Failed);
    expect((failed as Failed).status).toBe(500);
    expect((failed as Failed).message).toBe("Internal error.");
  });

  it("throws Unreachable on network failure and after the 15 s timeout", async () => {
    fetchMock.mockRejectedValueOnce(new TypeError("Failed to fetch"));
    await expect(request("GET", "/api/state")).rejects.toBeInstanceOf(Unreachable);

    vi.useFakeTimers();
    fetchMock.mockImplementationOnce(
      (_input, init) =>
        new Promise((_resolve, reject) => {
          init?.signal?.addEventListener("abort", () => {
            reject(new DOMException("Aborted", "AbortError"));
          });
        }),
    );

    const pending = request("GET", "/api/state");
    const assertion = expect(pending).rejects.toBeInstanceOf(Unreachable);
    await vi.advanceTimersByTimeAsync(REQUEST_TIMEOUT_MS);
    await assertion;
  });

  it("gives decideApproval a 150 s timeout", async () => {
    expect(APPROVAL_TIMEOUT_MS).toBe(150_000);
    vi.useFakeTimers();

    let aborted = false;
    fetchMock.mockImplementationOnce(
      (_input, init) =>
        new Promise((_resolve, reject) => {
          init?.signal?.addEventListener("abort", () => {
            aborted = true;
            reject(new DOMException("Aborted", "AbortError"));
          });
        }),
    );

    const pending = decideApproval(7, { decision: "approve", digest: "abc" });
    const assertion = expect(pending).rejects.toBeInstanceOf(Unreachable);

    await vi.advanceTimersByTimeAsync(REQUEST_TIMEOUT_MS + 1_000);
    expect(aborted).toBe(false);

    await vi.advanceTimersByTimeAsync(APPROVAL_TIMEOUT_MS - REQUEST_TIMEOUT_MS - 1_000);
    expect(aborted).toBe(true);
    await assertion;
  });

  it("calls the news endpoints and gives summariseNews APPROVAL_TIMEOUT_MS", async () => {
    fetchMock
      .mockResolvedValueOnce(jsonResponse(200, { stories: [], more: false }))
      .mockResolvedValueOnce(jsonResponse(200, { ok: true }))
      .mockResolvedValueOnce(jsonResponse(200, { started: true }));

    await getNews("world", true, 20);
    await saveNews(42, true);
    await refreshNews();

    const calls = fetchMock.mock.calls;
    expect(calls[0][0]).toBe("/api/news?topic=world&saved=1&offset=20");
    expect(calls[0][1]?.method).toBe("GET");
    expect(calls[1][0]).toBe("/api/news/42/save");
    expect(calls[1][1]?.method).toBe("POST");
    expect(calls[1][1]?.body).toBe(JSON.stringify({ saved: true }));
    expect(calls[2][0]).toBe("/api/news/refresh");
    expect(calls[2][1]?.method).toBe("POST");

    vi.useFakeTimers();
    let aborted = false;
    fetchMock.mockImplementationOnce(
      (_input, init) =>
        new Promise((_resolve, reject) => {
          init?.signal?.addEventListener("abort", () => {
            aborted = true;
            reject(new DOMException("Aborted", "AbortError"));
          });
        }),
    );
    const pending = summariseNews(42);
    const assertion = expect(pending).rejects.toBeInstanceOf(Unreachable);
    await vi.advanceTimersByTimeAsync(REQUEST_TIMEOUT_MS + 1_000);
    expect(aborted).toBe(false);
    await vi.advanceTimersByTimeAsync(APPROVAL_TIMEOUT_MS - REQUEST_TIMEOUT_MS - 1_000);
    expect(aborted).toBe(true);
    await assertion;
  });
});
