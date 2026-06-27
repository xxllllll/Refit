import { clsx, type ClassValue } from "clsx";
import { twMerge } from "tailwind-merge";

/** cn merges conditional class names and resolves Tailwind conflicts. */
export function cn(...inputs: ClassValue[]) {
  return twMerge(clsx(inputs));
}

/** shortDigest trims a sha256:... digest to a readable 12-char prefix. */
export function shortDigest(d: string): string {
  if (!d) return "—";
  const s = d.startsWith("sha256:") ? d.slice("sha256:".length) : d;
  return s.length > 12 ? s.slice(0, 12) : s;
}

/** formatTime renders an ISO timestamp in the user's locale, or a dash for the
 *  Go zero time / empty values. */
export function formatTime(iso: string): string {
  if (!iso || iso.startsWith("0001-01-01")) return "—";
  const d = new Date(iso);
  if (isNaN(d.getTime())) return "—";
  return d.toLocaleString();
}
