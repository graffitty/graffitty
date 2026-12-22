// Isolated JS tests for Pi model context and live model reporting.
import { strict as assert } from "node:assert";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { setTimeout as delay } from "node:timers/promises";
import { pathToFileURL } from "node:url";

const ROOT = new URL("../..", import.meta.url);

// Mirror apps/cli/src/integration.rs::runtime flattening to catch top-level
// identifier collisions alongside functional behavior.
async function loadBundledPi(t) {
  const dir = mkdtempSync(join(tmpdir(), "gft-pi-bundle-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const files = [
    "apps/cli/integrations/shared/integration.mjs",
    "apps/cli/integrations/pi/runtime.mjs",
    "apps/cli/integrations/pi/extension.mjs",
  ];
  const lines = ['export const guide = "test guide";'];
  for (const rel of files) {
    for (const line of readFileSync(new URL(rel, ROOT), "utf8").split(/\r?\n/)) {
      if (!(line.startsWith("import ") && line.includes('from "./'))) lines.push(line);
    }
  }
  const bundle = join(dir, "pi-bundle.mjs");
  writeFileSync(bundle, lines.join("\n") + "\n");
  return import(pathToFileURL(bundle).href);
}

async function until(check, message = "condition not reached") {
  const deadline = Date.now() + 3000;
  while (!check()) {
    assert.ok(Date.now() < deadline, message);
    await delay(5);
  }
}

function fakeType() {
  return {
    Object: v => v, Union: v => v, Literal: v => v, Optional: v => v,
    Record: (k, v) => ({ k, v }), String: () => "string", Unknown: () => "unknown",
  };
}

function startRpcServer(t) {
  const adjacent = { self: "t1", incoming: [], outgoing: [], revision: 1 };
  const requests = [];
  const sockets = new Set();
  let transport = null;
  const server = createServer(socket => {
    sockets.add(socket);
    socket.on("close", () => sockets.delete(socket));
    socket.on("error", () => {});
    let input = "";
    socket.on("data", chunk => {
      input += chunk;
      let end;
      while ((end = input.indexOf("\n")) >= 0) {
        const request = JSON.parse(input.slice(0, end));
        input = input.slice(end + 1);
        requests.push(request);
        if (request.method === "graph.watch") {
          socket.write(JSON.stringify({ id: request.id, version: 1, result: { watching: true } }) + "\n");
          continue;
        }
        let result = { ok: true };
        if (request.method === "graph.adjacent") result = adjacent;
        if (request.method === "graph.inbox") result = { events: [] };
        if (request.method === "agent.event") {
          if (request.params.event === "SessionStart") transport = request.params.transport ?? null;
          result = { ok: true, transport };
        }
        if (request.method === "agent.heartbeat") result = { ok: true, transport };
        socket.end(JSON.stringify({ id: request.id, result }) + "\n");
      }
    });
  });
  return new Promise((resolve, reject) => {
    server.on("error", reject);
    server.listen(0, "127.0.0.1", () => {
      t.after(async () => {
        for (const s of sockets) s.destroy();
        if (server.listening) await new Promise(done => server.close(done));
      });
      resolve({
        socket: `tcp://127.0.0.1:${server.address().port}`,
        adjacent,
        requests,
        events: () => requests.filter(r => r.method === "agent.event").map(r => r.params),
        heartbeats: () => requests.filter(r => r.method === "agent.heartbeat").map(r => r.params),
        resetTransport: () => { transport = null; },
      });
    });
  });
}

async function setupPi(t) {
  const { default: registerPi } = await loadBundledPi(t);
  const rpcServer = await startRpcServer(t);
  const home = mkdtempSync(join(tmpdir(), "gft-pi-home-"));
  t.after(() => rmSync(home, { recursive: true, force: true }));

  const prevSocket = process.env.GRAFFITTY_SOCKET;
  const prevToken = process.env.GRAFFITTY_TOKEN;
  process.env.GRAFFITTY_SOCKET = rpcServer.socket;
  process.env.GRAFFITTY_TOKEN = "pi-test-token";
  t.after(() => {
    if (prevSocket === undefined) delete process.env.GRAFFITTY_SOCKET;
    else process.env.GRAFFITTY_SOCKET = prevSocket;
    if (prevToken === undefined) delete process.env.GRAFFITTY_TOKEN;
    else process.env.GRAFFITTY_TOKEN = prevToken;
  });

  const handlers = new Map();
  const pi = {
    on(name, fn) {
      if (!handlers.has(name)) handlers.set(name, []);
      handlers.get(name).push(fn);
    },
    registerTool() {},
    sendUserMessage() {},
  };
  const emit = async (name, event, ctx) => {
    for (const fn of handlers.get(name) ?? []) {
      const result = await fn(event, ctx);
      if (name === "before_agent_start") assert.equal(result?.message, undefined);
    }
  };

  registerPi(pi, { home, Type: fakeType() });
  return { handlers, emit, rpcServer, home };
}

test("Pi resumes with one current guide and ignores unrelated graph revisions", async t => {
  const { handlers, rpcServer } = await setupPi(t);
  const [context] = handlers.get("context");
  const history = [
    { role: "custom", customType: "other", content: "keep" },
    { role: "user", content: "hello" },
    { role: "assistant", content: "answer" },
  ];
  const old = Array.from({ length: 313 }, () => ({ role: "custom", customType: "graffitty", content: "stale" }));
  const messages = Object.freeze([...old, ...history]);
  const first = await context({ messages });
  assert.deepEqual(first.messages.slice(1), history);
  assert.match(first.messages[0].content, /test guide/);
  rpcServer.adjacent.revision++;
  assert.deepEqual(await context(first), first);
  rpcServer.adjacent.outgoing.push({ to: "t2", send: true, revision: 7 });
  const updated = await context(first);
  assert.match(updated.messages[0].content, /"send":true,"revision":7/);
  assert.deepEqual(updated.messages.slice(1), history);
  rpcServer.adjacent.outgoing.length = 0;
  assert.deepEqual(await context(updated), first);
});

test("Pi extension reports ctx.model.id via agent.event on turns and agent.heartbeat on model-only changes", async t => {
  const { handlers, emit, rpcServer, home } = await setupPi(t);
  assert.ok(handlers.has("model_select"), "extension must listen to model_select");

  let currentModel = { id: "claude-opus-5-5" };
  let idle = true;
  let sessionId = "pi-live-1";
  const ctx = {
    get model() { return currentModel; },
    isIdle: () => idle,
    hasPendingMessages: () => false,
    ui: { notify() {} },
    sessionManager: {
      getSessionId: () => sessionId,
      getSessionFile: () => "/tmp/pi-live.jsonl",
      getHeader: () => ({ type: "session", id: sessionId, version: 3 }),
      getEntries: () => [],
    },
  };

  await emit("session_start", { type: "session_start", reason: "startup" }, ctx);
  await until(() => rpcServer.events().length === 1, "initial SessionStart");
  assert.equal(rpcServer.events()[0].event, "SessionStart");
  assert.equal(rpcServer.events()[0].model, "claude-opus-5-5");

  // Mid-session model_select while idle sends agent.heartbeat({ model }) and NO lifecycle event.
  currentModel = { id: "openai/gpt-oss-120b" };
  await emit("model_select", { type: "model_select", model: currentModel, source: "set" }, ctx);
  await until(() => rpcServer.heartbeats().length === 1, "idle model_select heartbeat");
  assert.deepEqual(rpcServer.heartbeats()[0], { model: "openai/gpt-oss-120b" });
  assert.equal(rpcServer.events().length, 1, "model-only switch while idle must not emit lifecycle agent.event");

  // Repeating model_select with same model emits nothing.
  await emit("model_select", { type: "model_select", model: currentModel, source: "set" }, ctx);
  await delay(60);
  assert.equal(rpcServer.heartbeats().length, 1);
  assert.equal(rpcServer.events().length, 1);

  // Turn lifecycle carries live model on UserPromptSubmit, and mid-turn model_select uses heartbeat without extra lifecycle events.
  idle = false;
  await emit("before_agent_start", { type: "before_agent_start" }, ctx);
  await emit("message_end", { type: "message_end", message: { role: "user", content: "hello" } }, ctx);
  await until(() => rpcServer.events().some(e => e.event === "UserPromptSubmit"), "UserPromptSubmit");
  assert.equal(rpcServer.events().find(e => e.event === "UserPromptSubmit").model, "openai/gpt-oss-120b");
  await until(() => rpcServer.events().some(e => e.event === "PreToolUse"), "PreToolUse");

  const eventsBeforeBusySwitch = rpcServer.events().length;
  currentModel = { id: "claude-sonnet-5-5[1m]" };
  await emit("model_select", { type: "model_select", model: currentModel, source: "cycle" }, ctx);
  await until(() => rpcServer.heartbeats().length === 2, "busy model_select heartbeat");
  assert.deepEqual(rpcServer.heartbeats()[1], { model: "claude-sonnet-5-5[1m]" });
  assert.equal(rpcServer.events().length, eventsBeforeBusySwitch, "model-only switch while busy must not emit lifecycle agent.event");

  // Waiting prompt + model_select while waiting uses heartbeat and does not emit extra AwaitingInput.
  await emit("ui_prompt_start", { type: "ui_prompt_start" }, ctx);
  await until(() => rpcServer.events().at(-1).event === "AwaitingInput", "waiting AwaitingInput");
  const eventsBeforeWaitSwitch = rpcServer.events().length;
  currentModel = { id: "gpt-5.4" };
  await emit("model_select", { type: "model_select", model: currentModel, source: "set" }, ctx);
  await until(() => rpcServer.heartbeats().length === 3, "waiting model_select heartbeat");
  assert.deepEqual(rpcServer.heartbeats()[2], { model: "gpt-5.4" });
  assert.equal(rpcServer.events().length, eventsBeforeWaitSwitch, "model-only switch while waiting must not emit lifecycle agent.event");
  await emit("ui_prompt_end", { type: "ui_prompt_end" }, ctx);

  // Assistant reply + settle carries current model on Stop.
  idle = true;
  await emit("message_end", { type: "message_end", message: { role: "assistant", content: "done" } }, ctx);
  await emit("agent_settled", { type: "agent_settled", aborted: false }, ctx);
  await until(() => rpcServer.events().some(e => e.event === "Stop"), "Stop event");
  assert.equal(rpcServer.events().find(e => e.event === "Stop").model, "gpt-5.4");

  // Navigating session tree to a branch with a different model reports via heartbeat with no lifecycle event.
  const eventsBeforeTree = rpcServer.events().length;
  currentModel = { id: "us.anthropic.claude-haiku-5-5-v1:0" };
  await emit("session_tree", { type: "session_tree" }, ctx);
  await until(() => rpcServer.heartbeats().length === 4, "session_tree model heartbeat");
  assert.deepEqual(rpcServer.heartbeats()[3], { model: "us.anthropic.claude-haiku-5-5-v1:0" });
  assert.equal(rpcServer.events().length, eventsBeforeTree);

  // Clearing ctx.model emits heartbeat({ model: null }) once and no lifecycle event.
  currentModel = undefined;
  await emit("model_select", { type: "model_select", model: undefined, source: "restore" }, ctx);
  await until(() => rpcServer.heartbeats().length === 5, "clear model heartbeat");
  assert.deepEqual(rpcServer.heartbeats()[4], { model: null });
  assert.equal(rpcServer.events().length, eventsBeforeTree);

  await emit("session_shutdown", { type: "session_shutdown" }, ctx);
  assert.equal(rpcServer.events().at(-1).event, "SessionEnd");
});

test("PiIntegration validates model IDs, updates session.started.model for re-registration, rolls back failures and resets on session switch", async t => {
  const { PiIntegration } = await loadBundledPi(t);
  const home = mkdtempSync(join(tmpdir(), "gft-pi-rt-"));
  t.after(() => rmSync(home, { recursive: true, force: true }));

  const events = [];
  const heartbeats = [];
  let failNextHeartbeat = false;
  let transport = "inbox";
  const rpc = async (method, params = {}) => {
    if (method === "graph.inbox") return { events: [] };
    if (method === "agent.heartbeat") {
      if (failNextHeartbeat) { failNextHeartbeat = false; throw new Error("server down"); }
      heartbeats.push(params);
      return { ok: true, transport };
    }
    if (method === "agent.event") {
      events.push(params);
      if (params.event === "SessionStart") transport = params.transport ?? null;
      return { ok: true, transport };
    }
    return { ok: true };
  };

  const snap = (overrides = {}) => ({
    sessionID: "s1",
    sessionFile: "/tmp/s1.jsonl",
    pid: process.pid,
    header: { type: "session", id: "s1", version: 3 },
    entries: [],
    events: [],
    idle: true,
    pending: false,
    waiting: false,
    ...overrides,
  });

  const rt = new PiIntegration(rpc, home, () => ({ accepted: false }));

  // Invalid / ARN / synthetic models are omitted on SessionStart.
  await rt.update(snap({ model: "arn:aws:bedrock:us-east-1:SIMLOCAL00:inference-profile/x" }));
  assert.equal(events.length, 1);
  assert.equal(events[0].event, "SessionStart");
  assert.equal("model" in events[0], false);
  assert.equal(heartbeats.length, 0);

  for (const invalid of ["", "  ", "<synthetic>", "gpt 6", "bad\nmodel", "a".repeat(129), 42, { id: "x" }]) {
    await rt.update(snap({ model: invalid }));
  }
  assert.equal(events.length, 1);
  assert.equal(heartbeats.length, 0);

  // Trimmed valid model triggers heartbeat({ model }) and updates session.started.model without lifecycle event.
  await rt.update(snap({ model: "  gpt-6  " }));
  assert.equal(events.length, 1);
  assert.deepEqual(heartbeats, [{ model: "gpt-6" }]);
  assert.equal(rt.session.started.model, "gpt-6");

  // RPC failure on model-change heartbeat rolls back session.started.model so retry succeeds.
  failNextHeartbeat = true;
  await assert.rejects(() => rt.update(snap({ model: "claude-opus-5-5" })), /server down/);
  assert.equal(rt.session.started.model, "gpt-6");
  await rt.update(snap({ model: "claude-opus-5-5" }));
  assert.equal(events.length, 1);
  assert.deepEqual(heartbeats.at(-1), { model: "claude-opus-5-5" });
  assert.equal(rt.session.started.model, "claude-opus-5-5");

  // Server restart detected during heartbeat triggers SessionStart with latest model.
  transport = null;
  await rt.update(snap({ model: "gpt-5.4" }));
  assert.deepEqual(heartbeats.at(-1), { model: "gpt-5.4" });
  assert.equal(events.length, 2);
  assert.equal(events[1].event, "SessionStart");
  assert.equal(events[1].model, "gpt-5.4");

  // Heartbeat-driven re-registration after restart also uses latest model.
  transport = null;
  await rt.ensureRegistered({ ok: true, transport: null });
  assert.equal(events.length, 3);
  assert.equal(events[2].event, "SessionStart");
  assert.equal(events[2].model, "gpt-5.4");

  // Switching to an invalid model (e.g. Bedrock ARN) clears server model via heartbeat({ model: null }).
  await rt.update(snap({ model: "arn:aws:bedrock:us-east-1:123456789012:model/x" }));
  assert.equal(events.length, 3);
  assert.deepEqual(heartbeats.at(-1), { model: null });
  assert.equal("model" in rt.session.started, false);

  // Re-announcement after clear omits model.
  transport = null;
  await rt.ensureRegistered({ ok: true, transport: null });
  assert.equal(events.length, 4);
  assert.equal(events[3].event, "SessionStart");
  assert.equal("model" in events[3], false);

  // Session switch resets model and does not inherit previous session's model.
  await rt.update(snap({ model: "gpt-5.4" }));
  const countBeforeSwitch = events.length;
  await rt.update(snap({ sessionID: "s2", sessionFile: "/tmp/s2.jsonl" }));
  assert.equal(events[countBeforeSwitch].event, "SessionEnd");
  assert.equal(events[countBeforeSwitch + 1].event, "SessionStart");
  assert.equal("model" in events[countBeforeSwitch + 1], false);

  await rt.close();
});
