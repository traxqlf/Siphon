/** Display helpers: sizes, speeds, durations, URL parsing. */

const numberFormat = new Intl.NumberFormat("fr-FR", {
  maximumFractionDigits: 1,
});

const UNITS = ["o", "Ko", "Mo", "Go", "To"];

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "—";
  if (bytes === 0) return "0 o";
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < UNITS.length - 1) {
    value /= 1024;
    unit += 1;
  }
  const digits = value >= 100 || unit === 0 ? 0 : 1;
  return `${numberFormat.format(Number(value.toFixed(digits)))} ${UNITS[unit]}`;
}

export function formatSpeed(bytesPerSecond: number): string {
  if (!Number.isFinite(bytesPerSecond) || bytesPerSecond <= 0) return "—";
  return `${formatBytes(bytesPerSecond)}/s`;
}

export function formatEta(seconds: number | null): string {
  if (seconds === null || !Number.isFinite(seconds) || seconds < 0) return "—";
  if (seconds < 1) return "moins d'1 s";
  if (seconds < 60) return `${Math.round(seconds)} s`;
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) {
    const rest = Math.round(seconds % 60);
    return rest > 0 ? `${minutes} min ${rest} s` : `${minutes} min`;
  }
  const hours = Math.floor(minutes / 60);
  const restMinutes = minutes % 60;
  if (hours < 24) {
    return restMinutes > 0 ? `${hours} h ${restMinutes} min` : `${hours} h`;
  }
  const days = Math.floor(hours / 24);
  return `${days} j ${hours % 24} h`;
}

export function percentOf(completed: number, total: number): number {
  if (total <= 0) return 0;
  const ratio = (completed / total) * 100;
  return Math.min(100, Math.max(0, ratio));
}

/** Last path segment of a URL, decoded, or a host-based fallback. */
export function filenameFromUrl(rawUrl: string): string {
  try {
    const url = new URL(rawUrl);
    const segments = url.pathname.split("/").filter(Boolean);
    const last = segments.at(-1);
    if (last) {
      const decoded = decodeURIComponent(last).trim();
      if (decoded) return decoded;
    }
    const host = url.hostname.replace(/^www\./, "");
    return `${host || "fichier"}.bin`;
  } catch {
    return "fichier";
  }
}

export function hostFromUrl(rawUrl: string): string {
  try {
    return new URL(rawUrl).hostname.replace(/^www\./, "");
  } catch {
    return "";
  }
}

export function isHttpUrl(rawUrl: string): boolean {
  try {
    const url = new URL(rawUrl);
    return url.protocol === "http:" || url.protocol === "https:";
  } catch {
    return false;
  }
}

/** Splits a blob of text into unique HTTP(S) URLs. */
export function parseUrls(text: string): string[] {
  const candidates = text.split(/\s+/).filter(Boolean);
  const unique = new Set<string>();
  for (const candidate of candidates) {
    const cleaned = candidate.replace(/^[<("']+|[>)"',.;]+$/g, "");
    if (isHttpUrl(cleaned)) unique.add(cleaned);
  }
  return [...unique];
}

export function basename(path: string): string {
  if (!path) return "—";
  // Windows paths use backslashes: split on both separators.
  const parts = path.split(/[\\/]/).filter(Boolean);
  return parts.at(-1) ?? path;
}

export function relativeTime(secondsAgo: number): string {
  if (secondsAgo < 60) return "à l'instant";
  if (secondsAgo < 3600) return `il y a ${Math.floor(secondsAgo / 60)} min`;
  if (secondsAgo < 86400) return `il y a ${Math.floor(secondsAgo / 3600)} h`;
  return `il y a ${Math.floor(secondsAgo / 86400)} j`;
}
