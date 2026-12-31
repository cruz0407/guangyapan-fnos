import { api, upload } from "../../api/transport";
import { finiteNumber, recordOf } from "../transfers/format";
import {
  parseBrowserFileUploadResult,
  parseBrowserFolderFinish,
  parseBrowserFolderInit,
  parseUploadStartResponse,
  parseUploadStatus,
  parseUploadTasks,
  type BrowserFileUploadResult,
  type BrowserFolderData,
  type BrowserFolderFinishResponse,
  type BrowserFolderInitResponse,
  type UploadStartResponse,
  type UploadStatusView,
  type UploadTask,
} from "./model";

export async function fetchUploads(signal: AbortSignal): Promise<UploadTask[]> {
  return parseUploadTasks(
    await api<unknown>("/api/transfers/uploads", { signal }),
  );
}

export async function fetchUploadStatus(
  uploadId: string,
  taskType: "file" | "folder",
  signal: AbortSignal,
): Promise<UploadStatusView> {
  const path =
    taskType === "folder" ? "/api/upload/folder/status" : "/api/upload/status";
  const query = new URLSearchParams({ uploadId }).toString();
  const payload = await api<unknown>(`${path}?${query}`, { signal });
  return parseUploadStatus(payload);
}

export async function cancelUploadTask(
  uploadId: string,
  signal?: AbortSignal,
): Promise<boolean> {
  const payload = recordOf(
    await api<unknown>("/api/upload/cancel", {
      method: "POST",
      json: { uploadId },
      signal,
    }),
  );
  return payload?.ok === true;
}

export async function clearCompletedUploads(
  signal?: AbortSignal,
): Promise<number> {
  const payload = recordOf(
    await api<unknown>("/api/upload/clear-completed", {
      method: "POST",
      json: {},
      signal,
    }),
  );
  return Math.max(0, finiteNumber(payload?.cleared, 0));
}

export async function startNasFilesUpload(
  paths: string[],
  parentId: string,
  customName?: string,
  signal?: AbortSignal,
): Promise<UploadStartResponse> {
  const body: Record<string, unknown> = {
    source: "nas",
    nasPaths: paths,
    parentId,
  };
  if (customName) body.customName = customName;
  return parseUploadStartResponse(
    await api<unknown>("/api/upload", { method: "POST", json: body, signal }),
  );
}

export async function uploadBrowserFile(
  file: File,
  parentId: string,
  onProgress: (loaded: number, total: number) => void,
  signal?: AbortSignal,
): Promise<UploadStartResponse> {
  const form = new FormData();
  form.append("file", file);
  form.append("parentId", parentId);
  return parseUploadStartResponse(
    await upload<unknown>("/api/upload", form, onProgress, signal),
  );
}

export async function startNasFolderUpload(
  nasPath: string,
  parentId: string,
  signal?: AbortSignal,
): Promise<UploadStartResponse> {
  return parseUploadStartResponse(
    await api<unknown>("/api/upload/folder", {
      method: "POST",
      json: { nasPath, parentId },
      signal,
    }),
  );
}

export async function initBrowserFolderUpload(
  data: BrowserFolderData,
  parentId: string,
  signal?: AbortSignal,
): Promise<BrowserFolderInitResponse> {
  return parseBrowserFolderInit(
    await api<unknown>("/api/upload/folder/init-browser", {
      method: "POST",
      json: {
        folderName: data.folderName,
        parentId,
        totalFiles: data.totalFiles,
        totalBytes: data.totalBytes,
        directories: data.directories,
        files: data.files.map((file) => ({
          relPath: file.relPath,
          dir: file.dir,
          name: file.name,
          size: file.size,
        })),
      },
      signal,
    }),
  );
}

export function uploadBrowserFolderFile(
  uploadId: string,
  relPath: string,
  parentId: string,
  file: File,
  onProgress: (loaded: number, total: number) => void,
  signal?: AbortSignal,
): Promise<BrowserFileUploadResult> {
  const form = new FormData();
  form.append("uploadId", uploadId);
  form.append("relPath", relPath);
  form.append("parentId", parentId);
  form.append("file", file);
  return upload<unknown>(
    "/api/upload/folder/browser-file",
    form,
    onProgress,
    signal,
  ).then(parseBrowserFileUploadResult);
}

export async function finishBrowserFolderUpload(
  uploadId: string,
  signal?: AbortSignal,
): Promise<BrowserFolderFinishResponse> {
  return parseBrowserFolderFinish(
    await api<unknown>("/api/upload/folder/finish-browser", {
      method: "POST",
      json: { uploadId },
      signal,
    }),
  );
}
