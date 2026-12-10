export function byId<T extends HTMLElement = HTMLElement>(id: string): T {
  const element = document.getElementById(id);
  if (!element) throw new Error(`Missing view element ${id}`);
  return element as T;
}

export function node<K extends keyof HTMLElementTagNameMap>(
  tag: K, text: string, className?: string,
): HTMLElementTagNameMap[K] {
  const element = document.createElement(tag);
  element.textContent = text;
  if (className) element.className = className;
  return element;
}

export function button(label: string, onClick: () => void): HTMLButtonElement {
  const element = node("button", label);
  element.type = "button";
  element.onclick = onClick;
  return element;
}
