import { ToolError, bridge, errorText } from "./bridge";
import { byId, node } from "./dom";

interface Work {
  workId: string;
  projectId: string;
  state: string;
  latestEntryId?: string | null;
  result?: { text: string; entryId?: string | null };
  workspace: { mode: string; state: string; path?: string | null; reservedPath?: string | null };
}
interface Member {
  agentInstanceId: string;
  name: string;
  parentId?: string | null;
  responsibility?: string;
}
interface Delivery {
  agentInstanceId: string;
  status: string;
}

const host = bridge("AgentMux Work");
const refresh = byId<HTMLButtonElement>("refresh");
let workId: string | undefined;
let generation = 0;
let connected = false;

function fail(error: unknown) {
  byId("feedback").textContent = errorText(error);
}

function select(id: unknown) {
  if (typeof id !== "string" || id === workId) return;
  workId = id;
  generation++;
  byId("title").textContent = `Work ${id.slice(0, 8)}`;
  byId("title").title = id;
  byId("state").textContent = "";
  byId("project").textContent = "";
  byId("details").hidden = true;
  refresh.disabled = !connected;
}

function render(work: Work) {
  select(work.workId);
  byId("feedback").textContent = "";
  const state = byId("state");
  state.textContent = work.state;
  state.dataset.state = work.state;
  byId("project").textContent = work.projectId;
  byId("workspace").textContent = [
    work.workspace.mode,
    work.workspace.state,
    work.workspace.path ?? work.workspace.reservedPath,
  ].filter(Boolean).join(" · ");
  byId("result").textContent = work.result?.text ?? "No conclusion published";
  byId("result-scope").textContent = work.result && work.result.entryId !== work.latestEntryId
    ? "From an earlier round"
    : "";
  byId("details").hidden = false;
  refresh.disabled = !connected;
}

async function directory(id: string): Promise<Member[]> {
  try {
    return (await host.call<{ nodes: Member[] }>("agentmux_list_tree_nodes", { workId: id })).nodes;
  } catch (error) {
    if (error instanceof ToolError && error.kind === "not_found") return [];
    throw error;
  }
}

async function deliveries(work: Work): Promise<Delivery[]> {
  if (!work.latestEntryId) return [];
  const entry = await host.call<{ deliveries: Delivery[] }>("agentmux_get_work_entry", {
    workId: work.workId,
    entryId: work.latestEntryId,
  });
  return entry.deliveries;
}

function renderMembers(members: Member[], latest: Delivery[]) {
  const groups = new Map<string | null, Member[]>();
  for (const member of members) {
    const parent = member.parentId ?? null;
    const siblings = groups.get(parent) ?? [];
    siblings.push(member);
    groups.set(parent, siblings);
  }
  const statuses = new Map(latest.map((delivery) => [delivery.agentInstanceId, delivery.status]));
  const rows = document.createDocumentFragment();
  const pending = (groups.get(null) ?? []).map((member) => ({ member, depth: 0 })).reverse();
  while (pending.length) {
    const { member, depth } = pending.pop()!;
    const entry = node("li", "", "member");
    entry.style.paddingInlineStart = `${Math.min(8, depth)}rem`;
    const title = node("strong", member.name);
    title.title = member.agentInstanceId;
    const status = statuses.get(member.agentInstanceId);
    const summary = node("div", "", "member-heading");
    summary.append(title);
    if (status) summary.append(node("span", status, "delivery"));
    entry.append(summary, node("p", member.responsibility ?? "", "muted"));
    rows.append(entry);
    for (const child of (groups.get(member.agentInstanceId) ?? []).slice().reverse()) {
      pending.push({ member: child, depth: depth + 1 });
    }
  }
  byId("members").replaceChildren(rows);
  byId("member-note").textContent = members.length === 0
    ? "No members"
    : latest.length === 0 ? "No delivery in the latest round" : "Delivery status for the latest round";
}

async function load(snapshot?: Work) {
  if (!connected || !workId) return;
  const request = ++generation;
  refresh.disabled = true;
  try {
    const work = snapshot ?? await host.call<Work>("agentmux_get_work", { workId });
    if (request !== generation) return;
    render(work);
    const [members, latest] = await Promise.allSettled([directory(work.workId), deliveries(work)]);
    if (request !== generation) return;
    if (members.status === "fulfilled") {
      renderMembers(members.value, latest.status === "fulfilled" ? latest.value : []);
    } else {
      byId("member-note").textContent = errorText(members.reason);
    }
    if (latest.status === "rejected") fail(latest.reason);
  } catch (error) {
    if (request === generation) fail(error);
  } finally {
    if (request === generation) refresh.disabled = false;
  }
}

refresh.onclick = () => void load();
host.connect({
  input: ({ workId }) => select(workId),
  result(data) {
    select(data.workId);
    const work = typeof data.workId === "string" && data.workspace ? data as unknown as Work : undefined;
    if (work) render(work);
    void load(work);
  },
  ready() {
    connected = true;
    void load();
  },
  error: fail,
});
