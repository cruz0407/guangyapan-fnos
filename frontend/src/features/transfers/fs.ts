import { api } from "../../api/transport";
import { finiteNumber, recordOf, textValue } from "./format";

export interface FsFolder {
  name: string;
  path: string;
  isVolume: boolean;
  isShare: boolean;
}

export interface FsFile {
  name: string;
  path: string;
  size: number;
}

export interface FsBrowse {
  currentPath: string;
  folders: FsFolder[];
  files: FsFile[];
  freeBytes: number;
  totalBytes: number;
}

export interface FsFileSelection {
  path: string;
  name: string;
  size: number;
}

export interface FsCheckFile {
  exists: boolean;
  path: string;
  suggestedName: string;
}

function parseFolders(value: unknown): FsFolder[] {
  if (!Array.isArray(value)) throw new Error("目录列表格式异常");
  const folders: FsFolder[] = [];
  for (const item of value) {
    const record = recordOf(item);
    if (!record) continue;
    const name = textValue(record.name, "").trim();
    const path = textValue(record.path, "").trim();
    if (!path) continue;
    folders.push({
      name: name || path,
      path,
      isVolume: record.is_volume === true,
      isShare: record.is_share === true || record.is_dir === true,
    });
  }
  return folders;
}

function parseFiles(value: unknown): FsFile[] {
  if (!Array.isArray(value)) throw new Error("文件列表格式异常");
  const files: FsFile[] = [];
  for (const item of value) {
    const record = recordOf(item);
    if (!record) continue;
    const name = textValue(record.name, "").trim();
    const path = textValue(record.path, "").trim();
    if (!name || !path) continue;
    files.push({
      name,
      path,
      size: Math.max(0, finiteNumber(record.size, 0)),
    });
  }
  return files;
}

export function parseBrowse(payload: unknown, requestedPath: string): FsBrowse {
  const record = recordOf(payload);
  if (!record) throw new Error("目录格式异常");
  return {
    currentPath: textValue(record.currentPath, requestedPath),
    folders: parseFolders(record.folders ?? []),
    files: parseFiles(record.files ?? []),
    freeBytes: Math.max(0, finiteNumber(record.freeBytes, 0)),
    totalBytes: Math.max(0, finiteNumber(record.totalBytes, 0)),
  };
}

export async function browseFs(
  path: string,
  options: { includeFiles?: boolean; signal?: AbortSignal } = {},
): Promise<FsBrowse> {
  const params = new URLSearchParams();
  if (options.includeFiles) params.set("includeFiles", "1");
  params.set("path", path);
  const payload = await api<unknown>(`/api/fs/browse?${params.toString()}`, {
    signal: options.signal,
  });
  return parseBrowse(payload, path);
}

export function parseCheckFile(payload: unknown): FsCheckFile {
  const record = recordOf(payload);
  if (!record || typeof record.exists !== "boolean") {
    throw new Error("文件检查格式异常");
  }
  return {
    exists: record.exists,
    path: textValue(record.path, ""),
    suggestedName: textValue(record.suggestedName, ""),
  };
}

export async function checkFile(
  targetDir: string,
  fileName: string,
  signal?: AbortSignal,
): Promise<FsCheckFile> {
  const params = new URLSearchParams({ targetDir, fileName });
  const payload = await api<unknown>(
    `/api/fs/check-file?${params.toString()}`,
    { signal },
  );
  return parseCheckFile(payload);
}

export async function mkdirFs(
  path: string,
  signal?: AbortSignal,
): Promise<string> {
  const payload = recordOf(
    await api<unknown>("/api/fs/mkdir", {
      method: "POST",
      json: { path },
      signal,
    }),
  );
  if (!payload || payload.success !== true) {
    throw new Error(textValue(payload?.error, "新建文件夹失败"));
  }
  return textValue(payload.path, path);
}

export function fsBreadcrumbs(path: string): { label: string; path: string }[] {
  const parts = path.split("/").filter(Boolean);
  const crumbs: { label: string; path: string }[] = [];
  let accumulated = "";
  for (const part of parts) {
    accumulated += `/${part}`;
    crumbs.push({ label: part, path: accumulated });
  }
  return crumbs;
}

export function fsParent(path: string): string {
  const parts = path.split("/").filter(Boolean);
  if (parts.length <= 1) return "";
  parts.pop();
  return `/${parts.join("/")}`;
}

export function fsJoin(dir: string, name: string): string {
  const base = dir.replace(/\/+$/, "");
  const clean = name.trim().replace(/^\/+/, "");
  return `${base}/${clean}`;
}
