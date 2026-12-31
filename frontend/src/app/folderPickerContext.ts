import { createContext, useContext } from "react";

export interface CloudFolderSelection {
  id: string;
  path: string;
}

export type PickCloudFolder = (
  title: string,
  initialId?: string,
  initialPath?: string,
) => Promise<CloudFolderSelection | null>;

/** Cloud folder tree picker supplied by the integration layer. */
export const CloudFolderPickerContext = createContext<PickCloudFolder>(() =>
  Promise.resolve(null),
);

export function usePickCloudFolder(): PickCloudFolder {
  return useContext(CloudFolderPickerContext);
}
