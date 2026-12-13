// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";

const cmd = vi.hoisted(() => ({
  getGoogleStatus: vi.fn(),
  setGoogleClient: vi.fn(async () => undefined),
  googleSignIn: vi.fn(async () => undefined),
  cancelGoogleSignIn: vi.fn(async () => undefined),
  googleSignOut: vi.fn(async () => undefined),
  listGoogleCalendars: vi.fn(async () => ({
    calendars: [
      { id: "me", name: "me@corp.example", color: "#336699", isPrimary: true, accessRole: "owner", selected: true },
      { id: "team", name: "Team", color: null, isPrimary: false, accessRole: "reader", selected: false },
    ],
    lastSyncedAt: null,
  })),
  setGoogleCalendars: vi.fn(async () => undefined),
  syncGoogleCalendar: vi.fn(async () => ({ calendars: 1, events: 0 })),
  listModules: vi.fn(async () => ({
    modules: [{ id: "google-calendar", kind: "provider", enabled: true, available: true, missing: [] }],
    onboarded: true,
    disabledScreens: [],
  })),
  errorText: (e: unknown) => String(e),
}));
vi.mock("@/lib/commands", () => cmd);
vi.mock("goey-toast", () => ({ gooeyToast: { success: vi.fn(), error: vi.fn() } }));

import { GoogleSection } from "./GoogleSection";

const CAL = "https://www.googleapis.com/auth/calendar.readonly";
const base = { clientId: null, hasClientSecret: false, email: null, scopes: [], reconnect: [] };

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
  it("needs a saved client before sign-in and sends the secret once, then clears the input", async () => {
    cmd.getGoogleStatus.mockResolvedValue({ ...base, state: "not_configured" });
    renderIt();
    expect(await screen.findByText("Not signed in")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Sign in with Google" })).toBeDisabled();
    expect(screen.getByText("Set up your Google client")).toBeInTheDocument();

    fireEvent.change(screen.getByLabelText("OAuth client ID"), { target: { value: "1-a.apps.googleusercontent.com" } });
    const secret = screen.getByLabelText("Client secret") as HTMLInputElement;
    fireEvent.change(secret, { target: { value: "GOCSPX-x" } });
    fireEvent.click(screen.getByRole("button", { name: "Save client" }));
    await waitFor(() => expect(cmd.setGoogleClient).toHaveBeenCalledWith("1-a.apps.googleusercontent.com", "GOCSPX-x"));
    expect(secret.value).toBe("");
  });

  it("signs in through the browser and can cancel the wait", async () => {
    cmd.getGoogleStatus.mockResolvedValue({ ...base, state: "not_configured", clientId: "1-a.apps.googleusercontent.com", hasClientSecret: true });
    let finish: () => void = () => {};
    cmd.googleSignIn.mockReturnValueOnce(new Promise<undefined>((r) => (finish = () => r(undefined))));
    renderIt();
    const button = await screen.findByRole("button", { name: "Sign in with Google" });
    await waitFor(() => expect(button).toBeEnabled());
    fireEvent.click(button);
    expect(await screen.findByText("Waiting for you to finish in the browser…")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Cancel sign-in" }));
    await waitFor(() => expect(cmd.cancelGoogleSignIn).toHaveBeenCalled());
    finish();
    await waitFor(() => expect(screen.queryByText("Waiting for you to finish in the browser…")).toBeNull());
  });

  it("shows the account, granted scopes and a reconnect prompt for a module missing a scope", async () => {
    cmd.getGoogleStatus.mockResolvedValue({
      ...base,
      state: "connected",
      clientId: "1-a.apps.googleusercontent.com",
      hasClientSecret: true,
      email: "me@corp.example",
      scopes: ["openid"],
      reconnect: ["google-calendar"],
    });
    renderIt();
    expect(await screen.findByText("Signed in as me@corp.example")).toBeInTheDocument();
    expect(screen.getByLabelText("Granted scopes").textContent).toContain("openid");
    fireEvent.click(screen.getByRole("button", { name: "Reconnect to grant Google Calendar" }));
    await waitFor(() => expect(cmd.googleSignIn).toHaveBeenCalled());
    fireEvent.click(await screen.findByRole("button", { name: "Sign out" }));
    await waitFor(() => expect(cmd.googleSignOut).toHaveBeenCalled());
  });

  it("lists calendars and applies a selection", async () => {
    cmd.getGoogleStatus.mockResolvedValue({
      ...base,
      state: "connected",
      clientId: "1-a.apps.googleusercontent.com",
      hasClientSecret: true,
      email: "me@corp.example",
      scopes: ["openid", CAL],
    });
    renderIt();
    const team = await screen.findByRole("checkbox", { name: /Team/ });
    expect(screen.getByRole("checkbox", { name: /me@corp.example/ })).toBeChecked();
    fireEvent.click(team);
    await waitFor(() => expect(cmd.setGoogleCalendars).toHaveBeenCalledWith(["me", "team"]));
    expect(cmd.syncGoogleCalendar).toHaveBeenCalled();
  });
});
