// Pure formatting helpers shared by the transfers and uploads feature modules.
// Kept dependency-free so both domains can import it without a cycle.

export function formatBytes(bytes: number): string {
  if (bytes === 0) return "0 B";
  if (!bytes || Number.isNaN(bytes)) return "--";
  const k = 1024;
  const sizes = ["B", "KB", "MB", "GB", "TB", "PB"];
  const index = Math.min(
    sizes.length - 1,
    Math.max(0, Math.floor(Math.log(bytes) / Math.log(k))),
  );
  return `${(bytes / Math.pow(k, index)).toFixed(2)} ${sizes[index] ?? "B"}`;
}

export function formatTransferLimit(kbps: number): string {
  const value = parseInt(String(kbps), 10) || 0;
  if (value <= 0) return "不限速";
  if (value >= 1024) {
    const mb = value / 1024;
    return `${Number.isInteger(mb) ? mb : mb.toFixed(1)} MB/s`;
  }
  return `${value} KB/s`;
}

export function finiteNumber(value: unknown, fallback: number): number {
  if (typeof value === "number")
    return Number.isFinite(value) ? value : fallback;
  if (typeof value === "boolean") return value ? 1 : 0;
  if (typeof value === "string") {
    const text = value.trim();
    if (!text) return fallback;
    const parsed = Number(text);
    return Number.isFinite(parsed) ? parsed : fallback;
  }
  return fallback;
}

export function textValue(value: unknown, fallback = ""): string {
  return typeof value === "string" ? value : fallback;
}

export function recordOf(value: unknown): Record<string, unknown> | null {
  if (!value || typeof value !== "object" || Array.isArray(value)) return null;
  return value as Record<string, unknown>;
}

export function errorMessage(error: unknown, fallback: string): string {
  if (error instanceof Error && error.message) return error.message;
  if (typeof error === "string" && error) return error;
  return fallback;
}
