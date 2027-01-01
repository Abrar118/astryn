// Starts the built app on empty test data and sends one chat message through the
// window to a fake model server. Your data, saved keys and real model are not used.
// Usage: npm run check:launch [-- path/to/astryn.exe]   (Windows, Node 22+)
import { spawn } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";

const exe = resolve(process.argv[2] ?? "src-tauri/target/release/astryn.exe");
const DEBUG_PORT = 9333;
const REPLY = "launch check ok";

let chats = 0;
const server = createServer((req, res) => {
  req.resume();
  if (req.url === "/models") {
    const model = { id: "check-model", status: { value: "loaded" }, context_length: 8192 };
    res.writeHead(200, { "content-type": "application/json" });
    res.end(JSON.stringify({ data: [model] }));
  } else if (req.url === "/v1/chat/completions") {
    // First a tool call, so the real tool code runs too, then the answer.
    const call = { index: 0, id: "c1", function: { name: "list_chats", arguments: "{}" } };
    const delta = chats++ === 0 ? { tool_calls: [call] } : { content: REPLY };
    res.writeHead(200, { "content-type": "text/event-stream" });
    res.end(`data: ${JSON.stringify({ choices: [{ delta }] })}\n\ndata: [DONE]\n\n`);
  } else {
    res.writeHead(404).end();
  }
});

// Runs in the app's window, as the chat box does.
const inWindow = (fakeUrl) => `(async () => {
  const { invoke, transformCallback } = window.__TAURI_INTERNALS__;
  await invoke("set_enabled_modules", { ids: ["llm", "google-chat"] });
  await invoke("set_llm_config", { baseUrl: "${fakeUrl}", model: "check-model", apiKey: null });
  const settings = await invoke("get_assistant_settings");
  await invoke("set_assistant_settings", { settings: { ...settings, enabled: true } });
  const onEvent = "__CHANNEL__:" + transformCallback(() => {});
  const answer = await invoke("assistant_send", { channelId: 1, text: "hello", replace: false, onEvent });
  return answer.content;
})()`;

async function pageSocket(app) {
  for (let i = 0; i < 120; i++) {
    if (app.exitCode !== null) throw new Error(`the app exited with code ${app.exitCode}`);
    try {
      const pages = await (await fetch(`http://127.0.0.1:${DEBUG_PORT}/json`)).json();
      const page = pages.find((p) => p.type === "page" && p.url.includes("tauri"));
      if (page) return page.webSocketDebuggerUrl;
    } catch {
      // Not listening yet.
    }
    await sleep(500);
  }
  throw new Error("the app window did not appear within 60 seconds");
}

function evaluate(url, expression, app) {
  return new Promise((done, fail) => {
    const socket = new WebSocket(url);
    const timer = setTimeout(() => fail(new Error("no answer within 60 seconds")), 60_000);
    app.once("exit", (code) => fail(new Error(`the app exited with code ${code}`)));
    socket.onopen = () =>
      socket.send(
        JSON.stringify({
          id: 1,
          method: "Runtime.evaluate",
          params: { expression, awaitPromise: true, returnByValue: true },
        }),
      );
    // A crash drops the connection first; wait so the exit code is reported.
    socket.onerror = () =>
      setTimeout(() => fail(new Error("lost the connection to the window")), 5000);
    socket.onmessage = (message) => {
      const { id, result, error } = JSON.parse(message.data);
      if (id !== 1) return;
      clearTimeout(timer);
      socket.close();
      const thrown = error ?? result.exceptionDetails?.exception;
      if (thrown) fail(new Error(JSON.stringify(thrown.value ?? thrown.description ?? thrown)));
      else done(result.result.value);
    };
  });
}

// An older build would ignore ASTRYN_CHECK_DIR and open your real data.
if (!readFileSync(exe).includes("ASTRYN_CHECK_DIR")) {
  console.log(`FAILED: ${exe} is too old for the launch check`);
  process.exit(1);
}

const dir = mkdtempSync(join(tmpdir(), "astryn-check-"));
await new Promise((ready) => server.listen(0, "127.0.0.1", ready));
const app = spawn(exe, [], {
  stdio: "ignore",
  env: {
    ...process.env,
    ASTRYN_CHECK_DIR: dir,
    WEBVIEW2_USER_DATA_FOLDER: join(dir, "webview"),
    WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${DEBUG_PORT}`,
  },
});
let failure = null;
try {
  const url = await pageSocket(app);
  await sleep(2000);
  const content = await evaluate(url, inWindow(`http://127.0.0.1:${server.address().port}`), app);
  if (content !== REPLY || chats !== 2) throw new Error(`unexpected reply: ${content}`);
  await sleep(1000);
  if (app.exitCode !== null) throw new Error(`the app exited with code ${app.exitCode}`);
} catch (error) {
  failure = error.message;
} finally {
  if (app.exitCode === null) {
    const gone = new Promise((done) => app.once("exit", done));
    app.kill();
    await gone;
  }
  server.close();
  await sleep(1000);
  try {
    rmSync(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 500 });
  } catch {
    console.warn(`left the test data in ${dir}`);
  }
}
console.log(failure ? `FAILED: ${failure}` : "PASSED: the app started and answered a chat message");
process.exit(failure ? 1 : 0);
