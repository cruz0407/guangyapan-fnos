import { FolderTreePicker } from "../files/FolderTreePicker";
import { pickDefaultDestination } from "./model";

interface Props {
  initialId?: string;
  initialPath?: string;
  onClose: () => void;
  onConfirm: (id: string, path: string) => void;
}

// Cloud add and STRM use the same keyboard navigation, protected-folder
// filtering and create-in-place flow as upload, copy and move.
export function FolderPicker({
  initialId,
  initialPath,
  onClose,
  onConfirm,
}: Props) {
  return (
    <FolderTreePicker
      title="选择网盘目录"
      confirmLabel="确定选择"
      initialId={initialId}
      initialPath={initialPath}
      defaultDestination={pickDefaultDestination}
      onClose={onClose}
      onSelect={({ id, path }) => onConfirm(id, path)}
    />
  );
}
export default FolderPicker;
