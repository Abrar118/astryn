// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "./App";

function jsonResponse(status: number, body: unknown): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "Content-Type": "application/json" },
  });
}

const READY_STATE = {
  assistant: {
    enabled: true,
    configured: true,
    router: "ready",
    ourModel: "qwen",
    ourModelLoaded: false,
    otherModel: null,
  },
  pendingApprovals: 2,
  vapidPublicKey: null,
  notifications: false,
};

const CHANNELS = [
  {
    id: 1,
    name: "Main",
    purpose: "Brief",
    lastMessage: "Hello",
    lastRole: "assistant",
    lastAt: "2026-12-30T03:00:00Z",
    unread: false,
  },
  {
    id: 2,
    name: "Work",
    purpose: "Tickets",
    lastMessage: "PR #1",
    lastRole: "user",
    lastAt: "2026-12-30T03:10:00Z",
    unread: true,
  },
];

const APPROVALS = [
  {
    id: 10,
    kind: "jira_comment",
    payload: "{}",
    summary: "Comment A",
    status: "pending",
    result: null,
    createdAt: "2026-12-30T03:00:00Z",
    decidedAt: null,
    digest: "d1",
  },
  {
    id: 11,
    kind: "jira_comment",
    payload: "{}",
    summary: "Comment B",
    status: "pending",
    result: null,
    createdAt: "2026-12-30T03:01:00Z",
    decidedAt: null,
    digest: "d2",
  },
];

class FakeEventSource {
  static instances: FakeEventSource[] = [];
  readonly url: string;
  closed = false;
  onopen: ((event: Event) => void) | null = null;
  onerror: ((event: Event) => void) | null = null;
  private listeners = new Map<string, Set<EventListener>>();

  constructor(url: string) {
    this.url = url;
    FakeEventSource.instances.push(this);
  }

  addEventListener(type: string, listener: EventListener): void {
    let set = this.listeners.get(type);
    if (!set) {
      set = new Set();
      this.listeners.set(type, set);
    }
    set.add(listener);
  }

  removeEventListener(type: string, listener: EventListener): void {
    this.listeners.get(type)?.delete(listener);
  }

  emit(type: string, data: string): void {
    for (const listener of this.listeners.get(type) ?? []) {
      listener(new MessageEvent(type, { data }));
    }
  }

  close(): void {
    this.closed = true;
  }
}

function setVisibility(state: DocumentVisibilityState): void {
  Object.defineProperty(document, "visibilityState", { configurable: true, value: state });
  document.dispatchEvent(new Event("visibilitychange"));
}

function mockRoutes(overrides: Record<string, () => Response> = {}) {
  return (input: RequestInfo | URL): Promise<Response> => {
    const url = typeof input === "string" ? input : input.toString();
    if (overrides[url]) {
      return Promise.resolve(overrides[url]());
    }
    if (url === "/api/state") return Promise.resolve(jsonResponse(200, READY_STATE));
    if (url === "/api/brief") return Promise.resolve(jsonResponse(200, null));
    if (url === "/api/attention") return Promise.resolve(jsonResponse(200, []));
    if (url === "/api/channels") return Promise.resolve(jsonResponse(200, CHANNELS));
    if (url === "/api/approvals") return Promise.resolve(jsonResponse(200, APPROVALS));
    if (url === "/api/reminders") return Promise.resolve(jsonResponse(200, []));
    if (url.startsWith("/api/chat?channel=")) return Promise.resolve(jsonResponse(200, []));
    if (url.endsWith("/read")) return Promise.resolve(jsonResponse(200, { ok: true }));
    return Promise.resolve(jsonResponse(200, { ok: true }));
  };
}

describe("phone App", () => {
  const fetchMock = vi.fn<typeof fetch>();

  beforeEach(() => {
    fetchMock.mockReset();
    FakeEventSource.instances = [];
    localStorage.clear();
    sessionStorage.clear();
    vi.stubGlobal("fetch", fetchMock);
    vi.stubGlobal("EventSource", FakeEventSource);
    window.history.replaceState(null, "", "/");
    Object.defineProperty(window.navigator, "standalone", {
      configurable: true,
      value: true,
    });
    Object.defineProperty(document, "visibilityState", {
      configurable: true,
      value: "visible",
    });
  });

  afterEach(() => {
    cleanup();
    vi.unstubAllGlobals();
  });

  it("shows Pair when /api/state returns 401 SignedOut", async () => {
    fetchMock.mockResolvedValueOnce(jsonResponse(401, { error: "Sign in required." }));
    render(<App />);

    expect(await screen.findByRole("heading", { name: "Pair this iPhone" })).toBeInTheDocument();
  });

  it("shows unreachable screen with Try again and recovers when retry succeeds", async () => {
    fetchMock
      .mockRejectedValueOnce(new TypeError("network down"))
      .mockImplementation(mockRoutes());

    render(<App />);

    expect(
      await screen.findByRole("heading", { name: "Your PC is off, asleep or not on Tailscale" }),
    ).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByText("Waiting for your OK")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /Approvals/ })).toHaveTextContent("2 waiting");
  });

  it("selects Approvals tab when opened at /?tab=approvals", async () => {
    window.history.replaceState(null, "", "/?tab=approvals");
    fetchMock.mockImplementation(mockRoutes());

    render(<App />);

    expect(await screen.findByRole("heading", { name: "Approvals" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /Approvals/ })).toHaveAttribute(
      "aria-current",
      "page",
    );
  });

  it("keeps drafts per channel in memory and leaves browser storage empty", async () => {
    fetchMock.mockImplementation(mockRoutes());
    render(<App />);

    await screen.findByText("Waiting for your OK");
    fireEvent.click(screen.getByRole("button", { name: /Chat/ }));

    fireEvent.click(await screen.findByRole("button", { name: /Main/ }));
    const mainBox = await screen.findByLabelText("Message in Main");
    fireEvent.change(mainBox, { target: { value: "Draft for Main" } });

    fireEvent.click(screen.getByRole("button", { name: "Back to channels" }));
    fireEvent.click(await screen.findByRole("button", { name: /Work/ }));
    const workBox = await screen.findByLabelText("Message in Work");
    fireEvent.change(workBox, { target: { value: "Draft for Work" } });

    fireEvent.click(screen.getByRole("button", { name: "Back to channels" }));
    fireEvent.click(await screen.findByRole("button", { name: /Main/ }));
    expect(await screen.findByLabelText("Message in Main")).toHaveValue("Draft for Main");

    expect(localStorage.length).toBe(0);
    expect(sessionStorage.length).toBe(0);
  });

  it("reloads state, channels, open conversation, and approvals when page becomes visible again", async () => {
    let chatLoads = 0;
    fetchMock.mockImplementation((input) => {
      const url = typeof input === "string" ? input : input.toString();
      if (url === "/api/chat?channel=1") {
        chatLoads += 1;
        const rows =
          chatLoads >= 2
            ? [{ id: 99, role: "assistant", content: "Finished while locked", createdAt: "2026-12-30T03:20:00Z" }]
            : [];
        return Promise.resolve(jsonResponse(200, rows));
      }
      return mockRoutes()(input);
    });

    render(<App />);
    await screen.findByText("Waiting for your OK");
    fireEvent.click(screen.getByRole("button", { name: /Chat/ }));
    fireEvent.click(await screen.findByRole("button", { name: /Main/ }));
    await screen.findByLabelText("Message in Main");

    fetchMock.mockClear();

    act(() => {
      Object.defineProperty(document, "visibilityState", {
        configurable: true,
        value: "hidden",
      });
      document.dispatchEvent(new Event("visibilitychange"));
    });
    expect(FakeEventSource.instances[0].closed).toBe(true);

    act(() => {
      Object.defineProperty(document, "visibilityState", {
        configurable: true,
        value: "visible",
      });
      document.dispatchEvent(new Event("visibilitychange"));
    });

    expect(await screen.findByText("Finished while locked")).toBeInTheDocument();
    const calledUrls = fetchMock.mock.calls.map(([u]) => String(u));
    expect(calledUrls).toContain("/api/state");
    expect(calledUrls).toContain("/api/channels");
    expect(calledUrls).toContain("/api/chat?channel=1");
    expect(calledUrls).toContain("/api/approvals");
    expect(localStorage.length).toBe(0);
    expect(sessionStorage.length).toBe(0);
  });

  async function sendInMain(chatBusy: boolean) {
    fetchMock.mockImplementation(
      mockRoutes({ "/api/state": () => jsonResponse(200, { ...READY_STATE, chatBusy }) }),
    );
    render(<App />);
    await screen.findByText("Waiting for your OK");
    fireEvent.click(screen.getByRole("button", { name: /Chat/ }));
    fireEvent.click(await screen.findByRole("button", { name: /Main/ }));
    const box = await screen.findByLabelText("Message in Main");
    fireEvent.change(box, { target: { value: "Keep me" } });
    await act(async () => {
      fireEvent.submit(box.closest("form")!);
    });
    expect(screen.getByLabelText("Message in Main")).toHaveValue("");
  }

  it("puts the text back when the answer fails", async () => {
    await sendInMain(true);
    act(() => {
      FakeEventSource.instances[0].emit("chat-error", '{"channelId":1,"error":"Failed."}');
    });
    expect(screen.getByLabelText("Message in Main")).toHaveValue("Keep me");
  });

  it("after a lock, puts back a lost question but waits for a running one", async () => {
    await sendInMain(false);
    await act(async () => {
      setVisibility("hidden");
      setVisibility("visible");
    });
    await waitFor(() => expect(screen.getByLabelText("Message in Main")).toHaveValue("Keep me"));
    cleanup();
    FakeEventSource.instances = [];

    await sendInMain(true);
    await act(async () => {
      setVisibility("hidden");
      setVisibility("visible");
    });
    expect(screen.getByLabelText("Message in Main")).toHaveValue("");
    expect(screen.getByText("Keep me")).toBeInTheDocument();
  });

  it.each([
    ["chat-error", '{"channelId":1,"error":"Failed."}', "Quick"],
    ["chat-done", '{"channelId":1}', ""],
  ])("handles a %s that arrives before the send request returns", async (event, data, left) => {
    let accept = (_: Response) => {};
    const rows = [{ id: 7, role: "user", content: "Quick", createdAt: "2026-12-30T03:20:00Z" }];
    let answered = false;
    fetchMock.mockImplementation((input, init) => {
      const url = String(input);
      if (url === "/api/chat" && init?.method === "POST") {
        return new Promise<Response>((resolve) => (accept = resolve));
      }
      return mockRoutes({
        "/api/chat?channel=1": () => jsonResponse(200, answered ? rows : []),
      })(input);
    });
    render(<App />);
    await screen.findByText("Waiting for your OK");
    fireEvent.click(screen.getByRole("button", { name: /Chat/ }));
    fireEvent.click(await screen.findByRole("button", { name: /Main/ }));
    const box = await screen.findByLabelText("Message in Main");
    fireEvent.change(box, { target: { value: "Quick" } });
    await waitFor(() => expect(screen.getByRole("button", { name: "Send" })).toBeEnabled());
    fireEvent.submit(box.closest("form")!);
    answered = event === "chat-done";
    await act(async () => FakeEventSource.instances[0].emit(event, data));
    await act(async () => accept(jsonResponse(202, { ok: true })));
    expect(screen.getByLabelText("Message in Main")).toHaveValue(left);
    expect(screen.queryByRole("button", { name: /Stop/ })).toBeNull();
    expect(screen.queryAllByText("Quick", { selector: ":not(textarea)" })).toHaveLength(answered ? 1 : 0);
  });

  it("puts the text back when another phone's answer ends and ours was lost", async () => {
    await sendInMain(true);
    await act(async () => FakeEventSource.instances[0].emit("chat-done", '{"channelId":2}'));
    await waitFor(() => expect(screen.getByLabelText("Message in Main")).toHaveValue("Keep me"));
  });

  it("shows cached channel rows immediately when reopening and then replaces them with refreshed rows", async () => {
    let calls = 0;
    let resolveSecond = (_: Response) => {};
    const firstRows = [
      { id: 1, role: "assistant", content: "Old message", createdAt: "2026-12-30T03:00:00Z" },
    ];
    const secondRows = [
      ...firstRows,
      { id: 2, role: "assistant", content: "New message", createdAt: "2026-12-30T03:05:00Z" },
    ];
    fetchMock.mockImplementation((input) => {
      const url = typeof input === "string" ? input : input.toString();
      if (url === "/api/chat?channel=1") {
        calls += 1;
        if (calls === 1) {
          return Promise.resolve(jsonResponse(200, firstRows));
        }
        return new Promise<Response>((resolve) => {
          resolveSecond = resolve;
        });
      }
      return mockRoutes()(input);
    });

    render(<App />);
    await screen.findByText("Waiting for your OK");
    fireEvent.click(screen.getByRole("button", { name: /Chat/ }));
    fireEvent.click(await screen.findByRole("button", { name: /Main/ }));
    expect(await screen.findByText("Old message")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Back to channels" }));
    fireEvent.click(await screen.findByRole("button", { name: /Main/ }));

    expect(screen.getByText("Old message")).toBeInTheDocument();
    expect(screen.queryByText("Loading conversation…")).not.toBeInTheDocument();

    await act(async () => {
      resolveSecond(jsonResponse(200, secondRows));
    });
    expect(await screen.findByText("New message")).toBeInTheDocument();
    expect(screen.getByText("Old message")).toBeInTheDocument();
    expect(localStorage.length).toBe(0);
    expect(sessionStorage.length).toBe(0);
  });

  it("ignores a late chat answer for another channel", async () => {
    let resolveMain = (_: Response) => {};
    let resolveWork = (_: Response) => {};
    fetchMock.mockImplementation((input) => {
      const url = typeof input === "string" ? input : input.toString();
      if (url === "/api/chat?channel=1") {
        return new Promise<Response>((resolve) => {
          resolveMain = resolve;
        });
      }
      if (url === "/api/chat?channel=2") {
        return new Promise<Response>((resolve) => {
          resolveWork = resolve;
        });
      }
      return mockRoutes()(input);
    });

    render(<App />);
    await screen.findByText("Waiting for your OK");
    fireEvent.click(screen.getByRole("button", { name: /Chat/ }));
    fireEvent.click(await screen.findByRole("button", { name: /Main/ }));
    fireEvent.click(screen.getByRole("button", { name: "Back to channels" }));
    fireEvent.click(await screen.findByRole("button", { name: /Work/ }));

    await act(async () => {
      resolveWork(
        jsonResponse(200, [
          { id: 20, role: "assistant", content: "Work answer", createdAt: "2026-12-30T03:05:00Z" },
        ]),
      );
    });
    expect(await screen.findByText("Work answer")).toBeInTheDocument();

    await act(async () => {
      resolveMain(
        jsonResponse(200, [
          {
            id: 10,
            role: "assistant",
            content: "Stale main answer",
            createdAt: "2026-12-30T03:01:00Z",
          },
        ]),
      );
    });
    expect(screen.getByText("Work answer")).toBeInTheDocument();
    expect(screen.queryByText("Stale main answer")).not.toBeInTheDocument();
  });

  it("batches streaming deltas per animation frame and completes cleanly on done", async () => {
    let nextRafId = 1;
    const rafCallbacks = new Map<number, FrameRequestCallback>();
    vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
      const id = nextRafId++;
      rafCallbacks.set(id, cb);
      return id;
    });
    vi.stubGlobal("cancelAnimationFrame", (id: number) => {
      rafCallbacks.delete(id);
    });

    let done = false;
    fetchMock.mockImplementation((input) => {
      const url = typeof input === "string" ? input : input.toString();
      if (url === "/api/chat?channel=1") {
        const rows = done
          ? [{ id: 5, role: "assistant", content: "Hello world!", createdAt: "2026-12-30T03:20:00Z" }]
          : [];
        return Promise.resolve(jsonResponse(200, rows));
      }
      return mockRoutes()(input);
    });

    render(<App />);
    await screen.findByText("Waiting for your OK");
    fireEvent.click(screen.getByRole("button", { name: /Chat/ }));
    fireEvent.click(await screen.findByRole("button", { name: /Main/ }));
    await screen.findByLabelText("Message in Main");

    act(() => {
      const es = FakeEventSource.instances[0];
      es.emit("chat-text", '{"channelId":1,"delta":"Hello "}');
      es.emit("chat-text", '{"channelId":1,"delta":"world"}');
      es.emit("chat-text", '{"channelId":1,"delta":"!"}');
    });

    expect(rafCallbacks.size).toBe(1);
    expect(screen.queryByText("Hello world!")).not.toBeInTheDocument();

    act(() => {
      const pending = Array.from(rafCallbacks.values());
      rafCallbacks.clear();
      for (const cb of pending) {
        cb(0);
      }
    });
    expect(screen.getByText("Hello world!")).toBeInTheDocument();

    done = true;
    await act(async () => {
      const es = FakeEventSource.instances[0];
      es.emit("chat-text", '{"channelId":1,"delta":" trailing"}');
      es.emit("chat-done", '{"channelId":1}');
    });
    expect(rafCallbacks.size).toBe(0);
    expect(await screen.findByText("Hello world!")).toBeInTheDocument();
    expect(screen.queryByText(/trailing/)).not.toBeInTheDocument();
  });

  it("clears cached channel messages when signed out", async () => {
    let signedOut = false;
    let resolveAfterSignIn = (_: Response) => {};
    let chatCalls = 0;
    fetchMock.mockImplementation((input, init) => {
      const url = typeof input === "string" ? input : input.toString();
      if (url === "/api/state" && signedOut) {
        return Promise.resolve(jsonResponse(401, { error: "Sign in required." }));
      }
      if (url === "/api/pair" && init?.method === "POST") {
        signedOut = false;
        return Promise.resolve(jsonResponse(200, { ok: true }));
      }
      if (url === "/api/chat?channel=1") {
        chatCalls += 1;
        if (chatCalls === 1) {
          return Promise.resolve(
            jsonResponse(200, [
              { id: 1, role: "assistant", content: "Private note", createdAt: "2026-12-30T03:00:00Z" },
            ]),
          );
        }
        return new Promise<Response>((resolve) => {
          resolveAfterSignIn = resolve;
        });
      }
      return mockRoutes()(input);
    });

    render(<App />);
    await screen.findByText("Waiting for your OK");
    fireEvent.click(screen.getByRole("button", { name: /Chat/ }));
    fireEvent.click(await screen.findByRole("button", { name: /Main/ }));
    expect(await screen.findByText("Private note")).toBeInTheDocument();

    signedOut = true;
    await act(async () => {
      FakeEventSource.instances[0].emit("resync", "{}");
    });
    expect(await screen.findByRole("heading", { name: "Pair this iPhone" })).toBeInTheDocument();

    fireEvent.change(screen.getByLabelText("8-digit code"), { target: { value: "12345678" } });
    fireEvent.click(screen.getByRole("button", { name: "Pair this iPhone" }));

    fireEvent.click(await screen.findByRole("button", { name: /Main/ }));
    expect(screen.queryByText("Private note")).not.toBeInTheDocument();
    expect(screen.getByText("Loading conversation…")).toBeInTheDocument();

    await act(async () => {
      resolveAfterSignIn(jsonResponse(200, []));
    });
  });

  it("shows a non-blocking update bar without reloading when the service worker updates", async () => {
    const prevDescriptor = Object.getOwnPropertyDescriptor(window.navigator, "serviceWorker");
    const swTarget = new EventTarget();
    Object.defineProperty(window.navigator, "serviceWorker", {
      configurable: true,
      value: swTarget,
    });
    try {
      fetchMock.mockImplementation(mockRoutes());

      render(<App />);
      await screen.findByText("Waiting for your OK");
      fireEvent.click(screen.getByRole("button", { name: /Chat/ }));
      fireEvent.click(await screen.findByRole("button", { name: /Main/ }));
      const box = await screen.findByLabelText("Message in Main");
      fireEvent.change(box, { target: { value: "Unsent draft" } });

      act(() => {
        swTarget.dispatchEvent(new MessageEvent("message", { data: { type: "updated" } }));
      });

      expect(screen.getByText("Astryn was updated")).toBeInTheDocument();
      expect(screen.getByRole("button", { name: "Reload" })).toBeInTheDocument();
      expect(screen.getByLabelText("Message in Main")).toHaveValue("Unsent draft");
    } finally {
      if (prevDescriptor) {
        Object.defineProperty(window.navigator, "serviceWorker", prevDescriptor);
      } else {
        delete (window.navigator as { serviceWorker?: unknown }).serviceWorker;
      }
    }
  });
});
