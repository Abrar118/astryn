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
});
