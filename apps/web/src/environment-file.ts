import type { VariableDraft } from "./api";

const MAX_FILE_BYTES = 256 * 1024;
const MAX_SHOWN_NAME = 40;
const ENTRY =
  /^[ \t]*(?:export[ \t]+)?([A-Za-z_][A-Za-z0-9_]{0,127})[ \t]*=[ \t]*(?:"((?:\\[\s\S]|[^"\\])*)"[ \t]*(?:#[^\n]*)?|'([^']*)'[ \t]*(?:#[^\n]*)?|([^\n]*))$/gm;
const ESCAPES: Record<string, string> = {
  n: "\n",
  r: "\r",
  t: "\t",
  '"': '"',
  "\\": "\\",
  $: "$",
};

export interface EnvironmentFile {
  variables: VariableDraft[];
  skipped: string[];
}

export async function readEnvironmentFile(file: File): Promise<EnvironmentFile | null> {
  return file.size > MAX_FILE_BYTES ? null : parseEnvironment(await file.text());
}

function parseEnvironment(text: string): EnvironmentFile {
  const values = new Map<string, string>();
  const rest = text
    .replaceAll("\r\n", "\n")
    .replace(ENTRY, (_, name: string, double?: string, single?: string, plain = "") => {
      values.set(name, double === undefined ? (single ?? withoutComment(plain)) : unescape(double));
      return "";
    });
  const skipped = rest
    .split("\n")
    .map((line) => line.trim())
    .filter((line) => line && !line.startsWith("#"))
    .map((line) => (line.split("=")[0] ?? "").slice(0, MAX_SHOWN_NAME));
  if (values.delete("PORT")) {
    skipped.push("PORT");
  }
  return {
    variables: [...values].map(([name, value]) => ({ name, value, is_secret: value !== "" })),
    skipped,
  };
}

function withoutComment(value: string): string {
  return value.replace(/(^|[ \t])#.*$/, "").trim();
}

function unescape(value: string): string {
  return value.replace(/\\([\s\S])/g, (escape, character: string) => ESCAPES[character] ?? escape);
}
