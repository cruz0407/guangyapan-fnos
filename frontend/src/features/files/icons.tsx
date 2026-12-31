import { fileExt } from "./model";

/** Fixed Material Symbols Rounded Filled folder path (Apache-2.0). */
export const FOLDER_ICON_PATH =
  "M140-160q-24 0-42-18.5T80-220v-520q0-23 18-41.5t42-18.5h256q12 0 23.5 5t19.5 13l42 42h339q23 0 41.5 18.5T880-680v460q0 23-18.5 41.5T820-160H140Z";

export function FolderIcon({ className = "" }: { className?: string }) {
  return (
    <svg
      className={`folder-icon ${className}`.trim()}
      viewBox="0 -960 960 960"
      width="1em"
      height="1em"
      aria-hidden="true"
      focusable="false"
    >
      <path fill="currentColor" d={FOLDER_ICON_PATH} />
    </svg>
  );
}

export function fileEmoji(fileName: string): string {
  const ext = fileExt(fileName);
  if (
    [
      "mp4",
      "mkv",
      "avi",
      "mov",
      "wmv",
      "flv",
      "ts",
      "m2ts",
      "iso",
      "rmvb",
      "webm",
    ].includes(ext)
  )
    return "🎬";
  if (["mp3", "flac", "wav", "aac", "ogg", "m4a", "ape"].includes(ext))
    return "🎵";
  if (["jpg", "jpeg", "png", "gif", "webp", "bmp", "svg"].includes(ext))
    return "🖼️";
  if (["zip", "rar", "7z", "tar", "gz", "bz2", "xz"].includes(ext)) return "📦";
  if (ext === "torrent") return "⚡";
  if (
    ["pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "txt", "md"].includes(
      ext,
    )
  )
    return "📝";
  return "📄";
}

export function FileIcon({ fileName }: { fileName: string }) {
  return (
    <span className="file-icon" aria-hidden="true">
      {fileEmoji(fileName)}
    </span>
  );
}

export function ListIcon() {
  return (
    <svg
      width="16"
      height="16"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      aria-hidden="true"
      focusable="false"
    >
      <line x1="8" y1="6" x2="21" y2="6" />
      <line x1="8" y1="12" x2="21" y2="12" />
      <line x1="8" y1="18" x2="21" y2="18" />
      <line x1="3" y1="6" x2="3.01" y2="6" />
      <line x1="3" y1="12" x2="3.01" y2="12" />
      <line x1="3" y1="18" x2="3.01" y2="18" />
    </svg>
  );
}

export function GridIcon() {
  return (
    <svg
      width="16"
      height="16"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      aria-hidden="true"
      focusable="false"
    >
      <rect x="3" y="3" width="7" height="7" />
      <rect x="14" y="3" width="7" height="7" />
      <rect x="14" y="14" width="7" height="7" />
      <rect x="3" y="14" width="7" height="7" />
    </svg>
  );
}
