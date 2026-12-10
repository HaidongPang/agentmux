import type { bridge, ToolArguments } from "./bridge";
import { button, node } from "./dom";

interface FieldSchema {
  type?: string;
  title?: string;
  enum?: unknown[];
  default?: unknown;
}

export interface Interaction {
  interactionId: string;
  kind: string;
  question: {
    message?: string;
    title?: string;
    toolCall?: { title?: string };
    options?: { name?: string; optionId: string }[];
    mode?: string;
    url?: string;
    requestedSchema?: { properties?: Record<string, FieldSchema>; required?: string[] };
  };
}

function field(name: string, spec: FieldSchema, required: boolean) {
  const label = node("label", spec.title || name);
  const numeric = spec.type === "number" || spec.type === "integer";
  const array = spec.type === "array";
  const choices = spec.enum ?? (spec.type === "boolean" ? [true, false] : undefined);
  let input: HTMLInputElement | HTMLSelectElement;
  if (choices) {
    const select = document.createElement("select");
    select.add(new Option("", ""));
    for (const item of choices) select.add(new Option(String(item), JSON.stringify(item)));
    input = select;
  } else {
    const entry = document.createElement("input");
    if (numeric) {
      entry.type = "number";
      entry.step = spec.type === "integer" ? "1" : "any";
    } else if (array) {
      entry.placeholder = '["value"]';
      label.append(" (JSON array)");
    }
    input = entry;
  }
  input.required = required;
  if (spec.default !== undefined) {
    input.value = choices || array ? JSON.stringify(spec.default) : String(spec.default);
  }
  label.append(input);
  return {
    label,
    read: (): unknown => {
      if (input.value === "") return undefined;
      return choices || numeric || array ? JSON.parse(input.value) : input.value;
    },
  };
}

export function question(
  interaction: Interaction,
  host: ReturnType<typeof bridge>,
  changed: () => Promise<void>,
  fail: (error: unknown) => void,
): HTMLFieldSetElement {
  const group = document.createElement("fieldset");
  const { question } = interaction;
  group.append(node("legend", question.message || question.title || question.toolCall?.title || "Permission requested"));
  const actions = node("div", "", "actions");

  async function answer(option: string, data?: ToolArguments) {
    group.disabled = true;
    try {
      await host.call("agentmux_answer_interaction", {
        interactionId: interaction.interactionId,
        option,
        ...(data !== undefined ? { data } : {}),
      });
      await changed();
    } catch (error) {
      fail(error);
    } finally {
      group.disabled = false;
    }
  }

  if (interaction.kind === "permission") {
    for (const option of question.options ?? []) {
      actions.append(button(option.name || option.optionId, () => void answer(option.optionId)));
    }
    group.append(actions);
    return group;
  }

  const form = document.createElement("form");
  const fields = new Map<string, () => unknown>();
  if (question.mode === "url" && question.url) {
    const url = question.url;
    form.append(node("p", url), button("Open link", () => void host.openLink(url).catch(fail)));
  } else {
    for (const [name, spec] of Object.entries(question.requestedSchema?.properties ?? {})) {
      const entry = field(name, spec, question.requestedSchema?.required?.includes(name) ?? false);
      form.append(entry.label);
      fields.set(name, entry.read);
    }
  }
  function accept() {
    if (group.disabled || !form.reportValidity()) return;
    try {
      const data: ToolArguments = {};
      for (const [name, read] of fields) {
        const value = read();
        if (value !== undefined) data[name] = value;
      }
      void answer("accept", question.mode === "url" ? undefined : data);
    } catch (error) {
      fail(error);
    }
  }
  actions.append(button("Accept", accept), button("Decline", () => void answer("decline")));
  form.onkeydown = (event) => {
    if (event.key === "Enter" && !event.isComposing && event.target instanceof HTMLInputElement) {
      event.preventDefault();
      accept();
    }
  };
  form.onsubmit = (event) => event.preventDefault();
  form.append(actions);
  group.append(form);
  return group;
}
