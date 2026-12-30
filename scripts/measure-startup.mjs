// node measure.mjs <exe> <runs>: launch -> first content, memory and script size of the bench build.
// Kills only the process tree it started. Fails loudly if a run has no valid data.
import { spawn, execFileSync } from "node:child_process";
const [exe, runs = "5"] = process.argv.slice(2);
const PORT = 9337;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const median = (a) => [...a].sort((x, y) => x - y)[Math.floor(a.length / 2)];

async function evaluate(wsUrl, expression) {
  const ws = new WebSocket(wsUrl);
  await new Promise((ok, no) => { ws.onopen = ok; ws.onerror = no; });
  const reply = new Promise((ok) => { ws.onmessage = (m) => ok(JSON.parse(m.data)); });
  ws.send(JSON.stringify({ id: 1, method: "Runtime.evaluate", params: { expression, returnByValue: true } }));
  const r = await reply;
  ws.close();
  return r.result?.result?.value;
}

function memory(rootPid) {
  const ps = `$all=Get-CimInstance Win32_Process|select ProcessId,ParentProcessId;$ids=@(${rootPid});for($i=0;$i -lt $ids.Count;$i++){$ids+=@($all|?{$_.ParentProcessId -eq $ids[$i] -and $_.ProcessId -notin $ids}|%{$_.ProcessId})};$p=Get-Process -Id $ids -ea 0;"$(@($p).Count) $([math]::Round(($p|measure PrivateMemorySize64 -Sum).Sum/1MB))"`;
  return execFileSync("pwsh", ["-NoProfile", "-Command", ps]).toString().trim().split(" ").map(Number);
}

const rows = [];
for (let i = 0; i <= Number(runs); i++) {
  const started = Date.now();
  const child = spawn(exe, [], { stdio: "ignore", env: { ...process.env, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${PORT}` } });
  let exit = null;
  child.on("exit", (c) => { exit = c; });
  try {
    let v;
    while (Date.now() - started < 15000 && exit === null) {
      await sleep(100);
      const pages = await fetch(`http://127.0.0.1:${PORT}/json`).then((r) => r.json()).catch(() => []);
      const page = pages.find((p) => p.type === "page" && p.url.includes("tauri.localhost"));
      if (!page) continue;
      v = await evaluate(page.webSocketDebuggerUrl, `(()=>{const f=performance.getEntriesByName("first-contentful-paint")[0];const js=performance.getEntriesByType("resource").filter(r=>/\\.js$/.test(r.name));return {origin:performance.timeOrigin,fcp:f&&f.startTime,kb:Math.round(js.reduce((s,r)=>s+(r.decodedBodySize||0),0)/1024),files:js.length,heap:Math.round(performance.memory.usedJSHeapSize/1048576),text:document.body.innerText.slice(0,60)}})()`).catch(() => null);
      if (v?.fcp) break;
    }
    if (exit !== null) throw new Error(`app exited early, code ${exit}`);
    if (!v?.fcp) throw new Error("no content within 15 s");
    await sleep(4000);
    if (exit !== null) throw new Error(`app exited while settling, code ${exit}`);
    const [processes, privateMB] = memory(child.pid);
    // Run 0 is a warm-up and is not counted.
    if (i > 0) rows.push({ run: i, contentMs: Math.round(v.origin + v.fcp - started), privateMB, processes, jsKB: v.kb, jsFiles: v.files, heapMB: v.heap });
    else console.log("screen shows:", JSON.stringify(v.text));
  } finally {
    if (exit === null) execFileSync("taskkill", ["/PID", String(child.pid), "/T", "/F"], { stdio: "ignore" });
    await sleep(700);
  }
}
console.table(rows);
console.log("median", { contentMs: median(rows.map((r) => r.contentMs)), privateMB: median(rows.map((r) => r.privateMB)) });
