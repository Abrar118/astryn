// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";

const commands = vi.hoisted(() => ({
  getRemoteModel: vi.fn(),
  setRemoteModelOn: vi.fn(),
  pairRemoteModel: vi.fn(),
  forgetRemoteModel: vi.fn(),
  errorText: (err: unknown) => String(err),
}));

vi.mock("goey-toast", () => ({ gooeyToast: { error: vi.fn(), success: vi.fn() } }));
vi.mock("@/lib/modules", () => ({ useModules: () => ({ isActive: () => true }) }));
vi.mock("@/lib/commands", () => commands);

import { RemoteModelPanel } from "./RemoteModelPanel";

const LOCAL = { on: false, host: null, paired: false };
const UNPAIRED = { on: true, host: null, paired: false };

function renderPanel() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={client}>
      <RemoteModelPanel />
    </QueryClientProvider>,
  );
}

beforeEach(() => {
  commands.getRemoteModel.mockResolvedValue(LOCAL);
  commands.setRemoteModelOn.mockResolvedValue(UNPAIRED);
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe("RemoteModelPanel", () => {
  it("switches to the desktop and pairs with its address and code", async () => {
    commands.pairRemoteModel.mockResolvedValue({ on: true, host: "pc.tail1.ts.net", paired: true });
    renderPanel();

    fireEvent.click(await screen.findByRole("button", { name: "Another computer" }));
    fireEvent.change(await screen.findByLabelText("Desktop address"), {
      target: { value: "pc.tail1.ts.net" },
    });
    fireEvent.change(screen.getByLabelText("Pairing code"), { target: { value: "12345678" } });
    fireEvent.click(screen.getByRole("button", { name: "Pair" }));

    await waitFor(() =>
      expect(commands.pairRemoteModel).toHaveBeenCalledWith("pc.tail1.ts.net", "12345678"),
    );
    await screen.findByText("Paired with pc.tail1.ts.net");
  });

  it("shows why pairing failed", async () => {
    commands.getRemoteModel.mockResolvedValue(UNPAIRED);
    commands.pairRemoteModel.mockRejectedValue("Wrong or expired code.");
    renderPanel();

    fireEvent.change(await screen.findByLabelText("Desktop address"), {
      target: { value: "pc.tail1.ts.net" },
    });
    fireEvent.change(screen.getByLabelText("Pairing code"), { target: { value: "00000000" } });
    fireEvent.click(screen.getByRole("button", { name: "Pair" }));

    expect((await screen.findByRole("alert")).textContent).toBe("Wrong or expired code.");
  });
});
