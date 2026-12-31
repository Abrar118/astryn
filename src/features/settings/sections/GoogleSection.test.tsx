// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { GoogleAccountStatus, GoogleStatus, ModuleId } from "@/lib/commands";

const cmd = vi.hoisted(() => ({
  getGoogleStatus: vi.fn<() => Promise<GoogleStatus>>(),
  setGoogleClient: vi.fn(async () => undefined),
  googleSignIn: vi.fn(async () => undefined),
  cancelGoogleSignIn: vi.fn(async () => undefined),
  googleSignOut: vi.fn(async () => undefined),
  setGoogleAccountService: vi.fn(async () => undefined),
  listGoogleCalendars: vi.fn(async () => ({
    calendars: [
      {
        accountId: "a1",
        accountEmail: "work@corp.example",
        id: "shared",
        name: "Work Team",
        color: "#336699",
        isPrimary: true,
        accessRole: "owner",
        selected: true,
      },
      {
        accountId: "a1",
        accountEmail: "work@corp.example",
        id: "holidays",
        name: "Holidays",
        color: null,
        isPrimary: false,
        accessRole: "reader",
        selected: false,
      },
      {
        accountId: "a2",
        accountEmail: "home@gmail.example",
        id: "shared",
        name: "Personal",
        color: "#44aa66",
        isPrimary: true,
        accessRole: "owner",
        selected: true,
      },
    ],
    lastSyncedAt: null,
  })),
  setGoogleCalendars: vi.fn(async () => undefined),
  syncGoogleCalendar: vi.fn(async () => ({ calendars: 2, events: 0, accounts: [] })),
  listGoogleDriveFolders: vi.fn(async () => []),
  addGdriveDocsSource: vi.fn(async () => ({ id: "gdrive:folder/f1", name: "Specs", kind: "gdrive" })),
  listDocsSources: vi.fn(async () => []),
  listModules: vi.fn(async () => ({
    modules: (["google-calendar", "gmail", "google-chat", "google-tasks"] as ModuleId[]).map((id) => ({
      id,
      kind: "provider" as const,
      enabled: true,
      available: true,
      missing: [],
    })),
    onboarded: true,
    disabledScreens: [],
  })),
  errorText: (e: unknown) => String(e),
}));
vi.mock("@/lib/commands", async (orig) => ({
  ...(await orig<typeof import("@/lib/commands")>()),
  ...cmd,
}));
vi.mock("goey-toast", () => ({ gooeyToast: { success: vi.fn(), error: vi.fn() } }));

import { GoogleSection } from "./GoogleSection";

const CAL = "https://www.googleapis.com/auth/calendar.readonly";
const GMAIL = "https://www.googleapis.com/auth/gmail.readonly";

function acct(over: Partial<GoogleAccountStatus> & { id: string }): GoogleAccountStatus {
  return {
    state: "connected",
    email: `${over.id}@corp.example`,
    scopes: ["openid", "email", CAL, GMAIL],
    services: ["google-calendar", "gmail"],
    reconnect: [],
    ...over,
  };
}

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

function renderIt() {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
      <GoogleSection />
    </QueryClientProvider>,
  );
}

describe("GoogleSection", () => {
  it("needs a saved client before adding an account and clears the secret input", async () => {
    cmd.getGoogleStatus.mockResolvedValue({ clientId: null, hasClientSecret: false, accounts: [] });
    renderIt();
    expect(await screen.findByText("Not signed in")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Add account" })).toBeDisabled();
    expect(screen.getByText("Set up your Google client")).toBeInTheDocument();

    fireEvent.change(screen.getByLabelText("OAuth client ID"), {
      target: { value: "1-a.apps.googleusercontent.com" },
    });
    const secret = screen.getByLabelText("Client secret") as HTMLInputElement;
    fireEvent.change(secret, { target: { value: "GOCSPX-x" } });
    fireEvent.click(screen.getByRole("button", { name: "Save client" }));
    await waitFor(() =>
      expect(cmd.setGoogleClient).toHaveBeenCalledWith("1-a.apps.googleusercontent.com", "GOCSPX-x"),
    );
    expect(secret.value).toBe("");
  });

  it("adds an account with chosen services and can cancel the wait", async () => {
    cmd.getGoogleStatus.mockResolvedValue({
      clientId: "1-a.apps.googleusercontent.com",
      hasClientSecret: true,
      accounts: [],
    });
    let finish: () => void = () => {};
    cmd.googleSignIn.mockReturnValueOnce(new Promise<undefined>((r) => (finish = () => r(undefined))));
    renderIt();
    const button = await screen.findByRole("button", { name: "Add account" });
    const chatBox = await screen.findByRole("checkbox", { name: /Google Chat/ });
    await waitFor(() => expect(button).toBeEnabled());

    // Uncheck Chat and Tasks so only Calendar and Gmail are requested.
    fireEvent.click(chatBox);
    fireEvent.click(screen.getByRole("checkbox", { name: /Google Tasks/ }));
    fireEvent.click(button);

    await waitFor(() =>
      expect(cmd.googleSignIn).toHaveBeenCalledWith(["google-calendar", "gmail"], null),
    );
    expect(await screen.findByText("Waiting for you to finish in the browser…")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Cancel sign-in" }));
    await waitFor(() => expect(cmd.cancelGoogleSignIn).toHaveBeenCalled());
    finish();
    await waitFor(() => expect(screen.queryByText("Waiting for you to finish in the browser…")).toBeNull());
  });

  it("lists multiple accounts with per-service switches, reconnect, and confirmed sign-out", async () => {
    cmd.getGoogleStatus.mockResolvedValue({
      clientId: "1-a.apps.googleusercontent.com",
      hasClientSecret: true,
      accounts: [
        acct({
          id: "a1",
          email: "work@corp.example",
          services: ["google-calendar", "gmail", "google-chat"],
          reconnect: ["google-calendar"],
        }),
        acct({
          id: "a2",
          email: "home@gmail.example",
          services: ["gmail"],
          reconnect: [],
        }),
      ],
    });
    renderIt();

    const list = await screen.findByRole("list", { name: "Google accounts" });
    expect(within(list).getByText("work@corp.example")).toBeInTheDocument();
    expect(within(list).getByText("home@gmail.example")).toBeInTheDocument();
    // Chat and Tasks indicate single-account behavior.
    expect(within(list).getAllByText(/one account/).length).toBeGreaterThan(0);

    // Toggle a service switch on account a2.
    const calSwitch = await screen.findByRole("switch", { name: "Google Calendar for home@gmail.example" });
    fireEvent.click(calSwitch);
    await waitFor(() =>
      expect(cmd.setGoogleAccountService).toHaveBeenCalledWith("a2", "google-calendar", true),
    );

    // Reconnect only the account that needs it.
    const reconnectBtn = screen.getByRole("button", { name: "Reconnect work@corp.example" });
    await waitFor(() => expect(reconnectBtn).toBeEnabled());
    fireEvent.click(reconnectBtn);
    await waitFor(() =>
      expect(cmd.googleSignIn).toHaveBeenCalledWith(["google-calendar", "gmail", "google-chat"], "a1"),
    );

    // Sign out requires confirmation.
    const signOutBtn = screen.getByRole("button", { name: "Sign out home@gmail.example" });
    await waitFor(() => expect(signOutBtn).toBeEnabled());
    fireEvent.click(signOutBtn);
    expect(cmd.googleSignOut).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Confirm sign out home@gmail.example" }));
    await waitFor(() => expect(cmd.googleSignOut).toHaveBeenCalledWith("a2"));
  });

  it("groups calendars by account and updates only that account's selection", async () => {
    cmd.getGoogleStatus.mockResolvedValue({
      clientId: "1-a.apps.googleusercontent.com",
      hasClientSecret: true,
      accounts: [
        acct({ id: "a1", email: "work@corp.example", services: ["google-calendar"] }),
        acct({ id: "a2", email: "home@gmail.example", services: ["google-calendar"] }),
      ],
    });
    renderIt();
    const workList = await screen.findByRole("list", { name: "Google calendars for work@corp.example" });
    const homeList = screen.getByRole("list", { name: "Google calendars for home@gmail.example" });
    expect(within(homeList).getByRole("checkbox", { name: /Personal/ })).toBeChecked();

    const holidays = within(workList).getByRole("checkbox", { name: /Holidays/ });
    fireEvent.click(holidays);
    await waitFor(() => expect(cmd.setGoogleCalendars).toHaveBeenCalledWith("a1", ["shared", "holidays"]));
    expect(cmd.syncGoogleCalendar).toHaveBeenCalled();
  });
});
