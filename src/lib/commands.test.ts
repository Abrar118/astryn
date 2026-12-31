import { beforeEach, describe, expect, it, vi } from "vitest";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

import { setLlmConfig } from "./commands";

beforeEach(() => {
  invoke.mockReset();
  invoke.mockResolvedValue({ baseUrl: "http://127.0.0.1:8080", model: "qwen4-35b-a3b", hasApiKey: false });
});

describe("setLlmConfig", () => {
  it("invokes set_llm_config with apiKey null when omitted", async () => {
    await setLlmConfig("http://127.0.0.1:8080", "qwen4-35b-a3b");
    expect(invoke).toHaveBeenCalledWith("set_llm_config", {
      baseUrl: "http://127.0.0.1:8080",
      model: "qwen4-35b-a3b",
      apiKey: null,
    });
  });

  it("passes the apiKey when provided", async () => {
    await setLlmConfig("http://127.0.0.1:8080", "qwen4-35b-a3b", "secret");
    expect(invoke).toHaveBeenCalledWith("set_llm_config", {
      baseUrl: "http://127.0.0.1:8080",
      model: "qwen4-35b-a3b",
      apiKey: "secret",
    });
  });
});
