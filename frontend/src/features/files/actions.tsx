import { createContext, useContext, type ReactNode } from "react";
import type { ResType } from "./model";

export interface FileActionItem {
  fileId: string;
  fileName: string;
  resType: ResType;
  fileSize: number;
}

export interface FileActionTarget {
  parentId: string;
  path: string;
}

/**
 * Boundaries owned by other work lines. The files domain never calls
 * `/api/download-task`, `/api/cloud-add/*` or `/api/strm/*` itself; the shell
 * integrator (or a feature provider) supplies these handlers.
 */
export interface FileActionHandlers {
  download?: (
    items: readonly FileActionItem[],
    target: FileActionTarget,
  ) => void | Promise<void>;
  upload?: (target: FileActionTarget, kind: "file" | "folder") => void;
  cloudAdd?: (target: FileActionTarget) => void;
  strmFolder?: (target: FileActionTarget) => void;
  strmItem?: (item: FileActionItem, parent: FileActionTarget) => void;
  strmEnabled?: boolean;
  openLogin?: () => void;
}

const FileActionsContext = createContext<FileActionHandlers>({});

export function FileActionsProvider({
  value,
  children,
}: {
  value: FileActionHandlers;
  children: ReactNode;
}) {
  return (
    <FileActionsContext.Provider value={value}>
      {children}
    </FileActionsContext.Provider>
  );
}

export function useFileActions(): FileActionHandlers {
  return useContext(FileActionsContext);
}
