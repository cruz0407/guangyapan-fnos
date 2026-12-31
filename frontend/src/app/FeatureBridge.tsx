import {
  createContext,
  useCallback,
  useContext,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useNavigate } from "react-router";
import { useNotify } from "../shared/ui";
import { useCloudAccountChanged } from "../features/account/hooks";
import { LoginDialog } from "../features/account/LoginDialog";
import CloudAddDialog, {
  type CloudAddSubmission,
} from "../features/cloud/CloudAddDialog";
import type { OfflineTask, TaskCollection } from "../features/cloud/model";
import {
  FileActionsProvider,
  type FileActionHandlers,
  type FileActionTarget,
} from "../features/files/actions";
import { FolderTreePicker } from "../features/files/FolderTreePicker";
import { fetchStrmConfig } from "../features/strm/api";
import { STRM_QUERY_KEY } from "../features/strm/model";
import {
  DownloadFlow,
  openDownloadPrompt,
} from "../features/transfers/downloadLauncher";
import { LocalFolderDialog } from "../features/transfers/LocalFolderDialog";
import {
  ensureTransferSettings,
  useTransferSettings,
} from "../features/transfers/settingsStore";
import { FolderUploadDialog } from "../features/uploads/FolderUploadDialog";
import { UploadDialog } from "../features/uploads/UploadDialog";
import { QuickStrmDialog, type QuickStrmTarget } from "./QuickStrmDialog";
import { SettingsSyncBridge } from "./SettingsSyncBridge";

/** Shared cloud-output destination key used by the cloud feature page. */
const CLOUD_TASKS_KEY = ["cloud", "tasks"] as const;

type PickNasFolder = (
  title: string,
  initialPath?: string,
) => Promise<string | null>;

const NasFolderPickerContext = createContext<PickNasFolder>(() =>
  Promise.resolve(null),
);

/** Opens the feature B NAS directory dialog and resolves the chosen path. */
export function usePickNasFolder(): PickNasFolder {
  return useContext(NasFolderPickerContext);
}

interface PickerRequest {
  id: number;
  title: string;
  initialPath: string;
  resolve: (value: string | null) => void;
}

interface UploadRequest {
  id: number;
  kind: "file" | "folder";
  target: FileActionTarget;
}

interface TargetPickerRequest {
  initialId: string;
  initialPath: string;
  onSelect: (target: FileActionTarget) => void;
}

function targetOf(target: FileActionTarget): FileActionTarget {
  return {
    parentId: target.parentId || "",
    path: target.path || "全部文件",
  };
}

function lastSegment(path: string): string {
  const cleaned = path.replace(/\/+$/, "");
  const parts = cleaned.split("/");
  return parts[parts.length - 1] || "全部文件";
}

function folderPathOf(parent: FileActionTarget, fileName: string): string {
  const suffix = `/${fileName}`;
  const path = parent.path.endsWith(suffix)
    ? parent.path.slice(0, -suffix.length)
    : parent.path;
  return path || "全部文件";
}

/**
 * Integration layer owned by the coordinator: wires feature A's action
 * boundaries to feature B (download confirmation, upload dialogs, NAS folder
 * picker) and feature C (cloud add dialog, STRM quick generation, config
 * gate), plus the account login dialog. Feature pages stay unaware of each
 * other's modules.
 */
export function FeatureBridge({ children }: { children: ReactNode }) {
  const navigate = useNavigate();
  const notify = useNotify();
  const client = useQueryClient();
  const onCloudAccountChanged = useCloudAccountChanged();
  const transferSettings = useTransferSettings();
  const strmConfigQuery = useQuery({
    queryKey: STRM_QUERY_KEY,
    queryFn: ({ signal }) => fetchStrmConfig(signal),
  });
  const strmEnabled = strmConfigQuery.data?.config.enabled === true;
  const strmOutputDir = strmConfigQuery.data?.config.output_dir ?? "";
  const fallbackDownloadDir = transferSettings.settings?.download_dir ?? "";

  const seqRef = useRef(0);
  const [picker, setPicker] = useState<PickerRequest | null>(null);
  const [upload, setUpload] = useState<UploadRequest | null>(null);
  const [uploadPicker, setUploadPicker] = useState<TargetPickerRequest | null>(
    null,
  );
  const [cloudTarget, setCloudTarget] = useState<{
    id: number;
    target: FileActionTarget;
  } | null>(null);
  const [quickStrm, setQuickStrm] = useState<QuickStrmTarget | null>(null);
  const [loginOpen, setLoginOpen] = useState(false);

  const pickNasFolder = useCallback<PickNasFolder>(
    (title, initialPath = "") => {
      return new Promise<string | null>((resolve) => {
        seqRef.current += 1;
        setPicker({ id: seqRef.current, title, initialPath, resolve });
      });
    },
    [],
  );

  const closePicker = useCallback((value: string | null) => {
    setPicker((current) => {
      if (current) current.resolve(value);
      return null;
    });
  }, []);

  const actions = useMemo<FileActionHandlers>(
    () => ({
      download: (items) => {
        openDownloadPrompt(
          items.map((item) => ({
            fileId: item.fileId,
            fileName: item.fileName,
            resType: item.resType,
            fileSize: item.fileSize,
          })),
        );
      },
      upload: (target, kind) => {
        void ensureTransferSettings().catch(() => {});
        seqRef.current += 1;
        setUpload({ id: seqRef.current, kind, target: targetOf(target) });
      },
      cloudAdd: (target) => {
        seqRef.current += 1;
        setCloudTarget({ id: seqRef.current, target: targetOf(target) });
      },
      strmFolder: (target) => {
        void ensureTransferSettings().catch(() => {});
        const path = target.path || "全部文件";
        setQuickStrm({
          kind: "folder",
          id: target.parentId || "",
          name: lastSegment(path),
          path,
        });
      },
      strmItem: (item, parent) => {
        void ensureTransferSettings().catch(() => {});
        setQuickStrm({
          kind: "file",
          id: item.fileId,
          name: item.fileName,
          parentId: parent.parentId || "",
          parentPath: folderPathOf(parent, item.fileName),
        });
      },
      strmEnabled,
      openLogin: () => setLoginOpen(true),
    }),
    [strmEnabled],
  );

  const uploadStagingDir = transferSettings.settings?.download_dir || "--";

  const quickStrmDefaultDir =
    strmOutputDir ||
    (fallbackDownloadDir ? `${fallbackDownloadDir}/STRM影视库` : "");

  return (
    <NasFolderPickerContext.Provider value={pickNasFolder}>
      <FileActionsProvider value={actions}>
        <SettingsSyncBridge />
        {children}

        <DownloadFlow onSubmitted={(message) => notify(message)} />

        {upload && upload.kind === "file" && (
          <UploadDialog
            key={`upload-file-${upload.id}`}
            targetParentId={upload.target.parentId}
            targetLabel={upload.target.path}
            stagingDir={uploadStagingDir}
            defaultDir={transferSettings.settings?.download_dir ?? ""}
            onChooseTarget={() =>
              setUploadPicker({
                initialId: upload.target.parentId,
                initialPath: upload.target.path,
                onSelect: (target) =>
                  setUpload((current) =>
                    current
                      ? { ...current, target: targetOf(target) }
                      : current,
                  ),
              })
            }
            onClose={() => setUpload(null)}
            onOpenTransfers={() => {
              setUpload(null);
              navigate("/transfers");
            }}
          />
        )}
        {upload && upload.kind === "folder" && (
          <FolderUploadDialog
            key={`upload-folder-${upload.id}`}
            targetParentId={upload.target.parentId}
            targetLabel={upload.target.path}
            onChooseTarget={() =>
              setUploadPicker({
                initialId: upload.target.parentId,
                initialPath: upload.target.path,
                onSelect: (target) =>
                  setUpload((current) =>
                    current
                      ? { ...current, target: targetOf(target) }
                      : current,
                  ),
              })
            }
            onClose={() => setUpload(null)}
            onOpenTransfers={() => {
              setUpload(null);
              navigate("/transfers");
            }}
          />
        )}

        {uploadPicker && (
          <FolderTreePicker
            title="选择上传目标目录"
            initialId={uploadPicker.initialId}
            initialPath={uploadPicker.initialPath}
            onSelect={(selection) => {
              uploadPicker.onSelect({
                parentId: selection.id,
                path: selection.path,
              });
              setUploadPicker(null);
            }}
            onClose={() => setUploadPicker(null)}
          />
        )}

        {cloudTarget && (
          <CloudAddDialog
            key={`cloud-add-${cloudTarget.id}`}
            initialDestination={{
              id: cloudTarget.target.parentId,
              path: cloudTarget.target.path,
            }}
            onClose={() => setCloudTarget(null)}
            onSubmitted={(submission: CloudAddSubmission) => {
              const { reply, resource, newName, destinationPath } = submission;
              const taskName =
                (
                  newName ||
                  reply.fileName ||
                  reply.wrapFolderName ||
                  resource.title ||
                  "离线任务"
                ).trim() || "离线任务";
              const optimistic: OfflineTask = {
                taskId: reply.taskId,
                fileName: taskName,
                status: 0,
                errCode: 0,
                errMsg: "",
                progress: 0,
                totalSize: resource.totalSize || 0,
                createTime: Math.floor(Date.now() / 1000),
                _optimistic: true,
                _optimisticAt: Date.now(),
              };
              client.setQueryData<TaskCollection | undefined>(
                CLOUD_TASKS_KEY,
                (old) => ({
                  ...(old ?? { skipped: 0 }),
                  tasks: [
                    optimistic,
                    ...(old?.tasks ?? []).filter(
                      (task) => task.taskId !== optimistic.taskId,
                    ),
                  ],
                }),
              );
              setCloudTarget(null);
              notify(
                reply.wrapFolderName
                  ? `离线任务添加成功！已放入文件夹「${reply.wrapFolderName}」`
                  : `离线任务添加成功！保存至: ${destinationPath}`,
              );
              navigate("/offline");
            }}
          />
        )}

        {quickStrm && (
          <QuickStrmDialog
            target={quickStrm}
            defaultOutputDir={quickStrmDefaultDir}
            onBrowse={(current) => pickNasFolder("选择 STRM 输出目录", current)}
            onClose={() => setQuickStrm(null)}
            onStarted={() => {
              setQuickStrm(null);
              navigate("/strm");
            }}
          />
        )}

        {picker && (
          <LocalFolderDialog
            key={`nas-picker-${picker.id}`}
            title={picker.title}
            defaultDir={picker.initialPath}
            initialBrowsePath={picker.initialPath}
            onSelect={(path) => closePicker(path)}
            onClose={() => closePicker(null)}
          />
        )}

        {loginOpen && (
          <LoginDialog
            onClose={() => setLoginOpen(false)}
            onLoggedIn={() => {
              setLoginOpen(false);
              onCloudAccountChanged();
            }}
          />
        )}
      </FileActionsProvider>
    </NasFolderPickerContext.Provider>
  );
}
