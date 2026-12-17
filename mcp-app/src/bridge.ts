import { App } from "@modelcontextprotocol/ext-apps";

declare const AGENTMUX_RELEASE: string;

export type ToolArguments = Record<string, unknown>;

export class ToolError extends Error {
  constructor(message: string, readonly kind?: string) {
    super(message);
  }
}

export function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function fields(value: unknown): ToolArguments {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? value as ToolArguments
    : {};
}

function failure(output: ToolArguments): ToolError {
  const message = typeof output.message === "string" ? output.message : "Operation failed";
  const kind = typeof output.kind === "string" ? output.kind : undefined;
  return new ToolError(message, kind);
}

interface View {
  input(args: ToolArguments): void;
  result(data: ToolArguments): void;
  ready(): void;
  error(error: unknown): void;
}

export function bridge(name: string) {
  const app = new App({ name, version: AGENTMUX_RELEASE });

  return {
    async call<T>(name: string, args: ToolArguments): Promise<T> {
      const result = await app.callServerTool({ name, arguments: args });
      const output = fields(result.structuredContent);
      if (result.isError) throw failure(output);
      return output as T;
    },
    async openLink(url: string): Promise<void> {
      const result = await app.openLink({ url });
      if (result.isError) throw new ToolError("The host could not open the link");
    },
    connect(view: View): void {
      app.ontoolinput = ({ arguments: args }) => view.input(args ?? {});
      app.ontoolresult = (result) => {
        const output = fields(result.structuredContent);
        if (result.isError) {
          view.error(failure(output));
        } else {
          view.result(output);
        }
      };
      const applyTheme = (theme?: string) => {
        if (theme === "light" || theme === "dark") document.documentElement.style.colorScheme = theme;
      };
      app.onhostcontextchanged = ({ theme }) => applyTheme(theme);
      void app.connect().then(() => {
        applyTheme(app.getHostContext()?.theme);
        view.ready();
      }).catch(view.error);
    },
  };
}
