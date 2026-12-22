import type { Language } from "./language";

const MINUTE = 60;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;
const BYTES_PER_KILOBYTE = 1024;
const BYTES_PER_MEGABYTE = 1024 ** 2;
const BYTES_PER_GIGABYTE = 1024 ** 3;

export function formatMoment(iso: string, language: Language): string {
  const date = new Date(iso);
  const now = new Date();
  const time = date.toLocaleTimeString(language, {
    hour: "2-digit",
    minute: "2-digit",
    hourCycle: "h23",
  });
  if (date.toDateString() === now.toDateString()) {
    const today = new Intl.RelativeTimeFormat(language, { numeric: "auto" }).format(0, "day");
    return `${today}, ${time}`;
  }
  const day = date.toLocaleDateString(language, {
    day: "numeric",
    month: "short",
    ...(date.getFullYear() === now.getFullYear() ? {} : { year: "numeric" }),
  });
  return `${day}, ${time}`;
}

export function formatTime(iso: string): string {
  return new Date(iso).toLocaleTimeString("en-GB");
}

export function secondsBetween(from: string, to: string | number): number {
  return Math.max(0, Math.round((new Date(to).getTime() - new Date(from).getTime()) / 1000));
}

export function formatDuration(seconds: number): string {
  if (seconds < MINUTE) {
    return `${seconds}s`;
  }
  if (seconds < HOUR) {
    return `${Math.floor(seconds / MINUTE)}m ${seconds % MINUTE}s`;
  }
  if (seconds < DAY) {
    return `${Math.floor(seconds / HOUR)}h ${Math.floor((seconds % HOUR) / MINUTE)}m`;
  }
  return `${Math.floor(seconds / DAY)}d ${Math.floor((seconds % DAY) / HOUR)}h`;
}

export function formatMemory(bytes: number): string {
  const megabytes = bytes / BYTES_PER_MEGABYTE;
  if (megabytes < 0.1) {
    return `${Math.ceil(bytes / BYTES_PER_KILOBYTE)} KB`;
  }
  return megabytes < 1024
    ? `${megabytes < 10 ? megabytes.toFixed(1) : Math.round(megabytes)} MB`
    : `${(bytes / BYTES_PER_GIGABYTE).toFixed(1)} GB`;
}

export function formatGigabytes(bytes: number): string {
  const gigabytes = bytes / BYTES_PER_GIGABYTE;
  return gigabytes < 10 ? gigabytes.toFixed(1) : String(Math.round(gigabytes));
}

export function formatPercent(value: number): string {
  return `${value > 0 && value < 1 ? "<1" : Math.round(value)}%`;
}

export function shortCommit(sha: string): string {
  return sha.slice(0, 7);
}
