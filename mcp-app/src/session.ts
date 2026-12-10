import { bridge, errorText } from "./bridge";
import { byId, node } from "./dom";
import { type Interaction, question } from "./interaction";

interface Session {
  sessionId: string;
  agentId?: string;
  lifecycle?: string;
  foreground?: { state?: string; stopReason?: string };
  entities?: { kind: string; value: { content?: { text?: string; uri?: string; type: string }[] } }[];
  interactions?: Interaction[];
  nextCursor?: { session?: string };
}

const host = bridge("AgentMux session");
const refresh = byId<HTMLButtonElement>("refresh");
const send = byId<HTMLFormElement>("send");
const input = byId<HTMLInputElement>("message");
const submit = byId<HTMLButtonElement>("submit");
const feedback = byId("feedback");

let sessionId: string | undefined;
let requestKey: string | undefined;
let generation = 0;
let connected = false;

function fail(error: unknown) {
  feedback.textContent = errorText(error);
}

function select(id: unknown) {
  if (typeof id !== "string" || id === sessionId) return;
  sessionId = id;
  generation++;
  requestKey = undefined;
  input.value = "";
  byId("questions").replaceChildren();
  byId("messages").replaceChildren();
  send.hidden = true;
  refresh.disabled = !connected;
}

function render(session: Session) {
  select(session.sessionId);
  feedback.textContent = "";
  refresh.disabled = !connected;
  send.hidden = !connected;
  byId("title").textContent = session.agentId || session.sessionId;
  byId("state").textContent = [session.lifecycle, session.foreground?.state, session.foreground?.stopReason]
    .filter(Boolean).join(" · ");
  byId("messages").replaceChildren(...(session.entities ?? [])
    .filter(({ kind }) => kind === "message")
    .map(({ value }) => node("li", (value.content ?? []).map(block => block.text ?? block.uri ?? block.type).join(""))));
  byId("questions").replaceChildren(...(session.interactions ?? [])
    .map((record) => question(record, host, load, fail)));
}

async function load() {
  if (!sessionId || !connected) return;
  const request = ++generation;
  try {
    const session = await host.call<Session>("agentmux_get_session", { sessionId });
    if (request === generation) render(session);
  } catch (error) {
    if (request === generation) fail(error);
  }
}

refresh.onclick = () => void load();
input.oninput = () => { requestKey = undefined; };
async function sendInput() {
  if (!input.value.trim() || !sessionId || !connected || submit.disabled) return;
  const target = sessionId;
  input.disabled = submit.disabled = true;
  requestKey ??= Array.from(crypto.getRandomValues(new Uint8Array(16)), byte => byte.toString(16).padStart(2, "0")).join("");
  try {
    await host.call("agentmux_create_session_submission", {
      sessionId: target,
      requestKey,
      content: [{ type: "text", text: input.value }],
    });
    if (sessionId === target) {
      input.value = "";
      requestKey = undefined;
      await load();
    }
  } catch (error) {
    if (sessionId === target) fail(error);
  } finally {
    input.disabled = submit.disabled = false;
  }
}

submit.onclick = () => void sendInput();
input.onkeydown = (event) => {
  if (event.key === "Enter" && !event.isComposing) {
    event.preventDefault();
    void sendInput();
  }
};
send.onsubmit = (event) => event.preventDefault();

host.connect({
  input: (args) => select(args.sessionId),
  result(data) {
    const snapshot = data as unknown as Session;
    select(snapshot.sessionId ?? snapshot.nextCursor?.session);
    if (snapshot.sessionId && Array.isArray(snapshot.entities)) {
      generation++;
      render(snapshot);
    } else {
      void load();
    }
  },
  ready() {
    connected = true;
    if (sessionId) void load();
  },
  error: fail,
});
