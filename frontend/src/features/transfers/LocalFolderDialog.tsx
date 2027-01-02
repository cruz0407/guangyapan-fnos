import {
  Fragment,
  useCallback,
  useEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { Dialog, useNotify } from "../../shared/ui";
import {
  browseFs,
  fsBreadcrumbs,
  fsJoin,
  fsParent,
  mkdirFs,
  type FsBrowse,
} from "./fs";
import { errorMessage } from "./format";
import { FolderIcon } from "../files/icons";

export interface LocalFolderDialogProps {
  title: string;
  defaultDir?: string;
  initialBrowsePath?: string;
  onSelect: (path: string) => void;
  onClose: () => void;
}

export function LocalFolderDialog({
  title,
  defaultDir = "",
  initialBrowsePath = "",
  onSelect,
  onClose,
}: LocalFolderDialogProps) {
  const notify = useNotify();
  // Legacy `openFolderPicker` always loads the root ("") so every NAS share and
  // volume is visible first, while remembering the current path as selected.
  const [browsePath, setBrowsePath] = useState("");
  const [selected, setSelected] = useState(defaultDir || initialBrowsePath);
  const [data, setData] = useState<FsBrowse | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [reload, setReload] = useState(0);
  const [mkdirOpen, setMkdirOpen] = useState(false);
  const [mkdirName, setMkdirName] = useState("");
  const [mkdirError, setMkdirError] = useState("");
  const [mkdirBusy, setMkdirBusy] = useState(false);
  const requestSeq = useRef(0);

  useEffect(() => {
    const seq = ++requestSeq.current;
    const controller = new AbortController();
    setLoading(true);
    setError("");
    browseFs(browsePath, { signal: controller.signal })
      .then((result) => {
        if (seq !== requestSeq.current) return;
        setData(result);
        setLoading(false);
      })
      .catch((cause: unknown) => {
        if (controller.signal.aborted || seq !== requestSeq.current) return;
        setData(null);
        setError(errorMessage(cause, "读取目录失败"));
        setLoading(false);
      });
    return () => controller.abort();
  }, [browsePath, reload]);

  const goTo = useCallback((path: string) => {
    setBrowsePath(path);
    setSelected(path);
    setMkdirOpen(false);
    setMkdirError("");
  }, []);

  const crumbs = fsBreadcrumbs(browsePath);
  const folders = data?.folders ?? [];

  async function createFolder() {
    if (mkdirBusy) return;
    const name = mkdirName.trim();
    if (!name) {
      setMkdirError("请输入文件夹名称");
      return;
    }
    const base = browsePath || selected || defaultDir || "";
    if (!base) {
      setMkdirError(
        "请先选择一个存储卷或共享目录（如 /vol1/...）后再新建文件夹",
      );
      return;
    }
    setMkdirBusy(true);
    setMkdirError("");
    try {
      const created = await mkdirFs(fsJoin(base, name));
      notify("新建文件夹成功");
      setMkdirName("");
      setMkdirOpen(false);
      setSelected(created);
      setReload((n) => n + 1);
    } catch (cause) {
      setMkdirError(`新建失败: ${errorMessage(cause, "新建文件夹失败")}`);
    } finally {
      setMkdirBusy(false);
    }
  }

  function confirm() {
    const chosen = selected || browsePath || defaultDir || "";
    onSelect(chosen);
  }

  const header = (
    <div className="modal-header">
      <div className="modal-title">
        <span>
          <FolderIcon />
        </span>
        <span id="folderPickerModalTitle" role="heading" aria-level={2}>
          {title}
        </span>
      </div>
      <button
        type="button"
        className="close-btn"
        aria-label="关闭"
        onClick={onClose}
      >
        &times;
      </button>
    </div>
  );

  const displayPath = selected || browsePath;

  const folderIcon = (folder: (typeof folders)[number]) => {
    let icon: ReactNode = folder.isVolume ? "💽" : <FolderIcon />;
    let clean = (folder.name || "").trim();
    if (clean.startsWith("💽")) {
      icon = "💽";
      clean = clean.replace(/^💽\s*/, "");
    } else if (clean.startsWith("🏠")) {
      icon = "🏠";
      clean = clean.replace(/^🏠\s*/, "");
    } else if (clean.startsWith("📁")) {
      icon = <FolderIcon />;
      clean = clean.replace(/^📁\s*/, "");
    }
    return { icon, clean };
  };

  return (
    <Dialog
      header={header}
      labelledBy="folderPickerModalTitle"
      backdropId="folderPickerModal"
      onClose={onClose}
      modalStyle={{
        width: "660px",
        maxWidth: "95vw",
        height: "85vh",
        maxHeight: "520px",
      }}
      bodyStyle={{
        padding: "14px 20px",
        gap: "10px",
        display: "flex",
        flexDirection: "column",
        flex: 1,
        minHeight: 0,
        overflow: "hidden",
      }}
      footerStyle={{
        padding: "12px 20px",
        display: "flex",
        justifyContent: "space-between",
        alignItems: "center",
        flexShrink: 0,
      }}
      footer={
        <>
          <div
            style={{
              fontSize: "12px",
              color: "var(--text-dim)",
              overflow: "hidden",
              textOverflow: "ellipsis",
              whiteSpace: "nowrap",
              maxWidth: "380px",
            }}
          >
            选定:{" "}
            <span
              id="folderPickerFooterPath"
              style={{ color: "var(--primary)", fontFamily: "monospace" }}
            >
              {selected || browsePath || "--"}
            </span>
          </div>
          <div style={{ display: "flex", gap: "8px" }}>
            <button type="button" className="btn-secondary" onClick={onClose}>
              取消
            </button>
            <button
              type="button"
              className="btn-primary"
              disabled={!(selected || browsePath || defaultDir)}
              onClick={confirm}
            >
              确定选择该目录
            </button>
          </div>
        </>
      }
    >
      <div
        id="folderPickerBreadcrumbs"
        style={{
          display: "flex",
          alignItems: "center",
          gap: "4px",
          fontSize: "12.5px",
          overflowX: "auto",
          whiteSpace: "nowrap",
          padding: "2px 0",
          color: "var(--text-muted)",
          flexShrink: 0,
        }}
      >
        {browsePath === "" ? (
          <span
            className="crumb-item current"
            style={{ cursor: "pointer" }}
            onClick={() => goTo("")}
          >
            🏠 全部共享文件夹与存储卷
          </span>
        ) : (
          <>
            <span
              className="crumb-link"
              style={{ color: "var(--primary)", cursor: "pointer" }}
              onClick={() => goTo("")}
            >
              🏠 根目录
            </span>
            {crumbs.map((crumb, index) => (
              <Fragment key={crumb.path}>
                <span style={{ color: "var(--text-dim)", margin: "0 4px" }}>
                  /
                </span>
                {index === crumbs.length - 1 ? (
                  <span
                    className="crumb-item current"
                    style={{
                      fontWeight: 600,
                      color: "var(--text)",
                    }}
                  >
                    {crumb.label}
                  </span>
                ) : (
                  <span
                    className="crumb-link"
                    style={{ color: "var(--primary)", cursor: "pointer" }}
                    onClick={() => goTo(crumb.path)}
                  >
                    {crumb.label}
                  </span>
                )}
              </Fragment>
            ))}
          </>
        )}
      </div>

      <div
        style={{
          display: "flex",
          gap: "8px",
          overflowX: "auto",
          whiteSpace: "nowrap",
          flexShrink: 0,
          paddingBottom: "2px",
        }}
      >
        <button
          type="button"
          className="btn-secondary btn-sm"
          onClick={() => goTo("")}
          style={{
            display: "inline-flex",
            alignItems: "center",
            gap: "5px",
            flexShrink: 0,
            height: "30px",
            fontSize: "12px",
            padding: "0 12px",
            borderRadius: "6px",
          }}
        >
          🏠 全部共享文件夹与存储卷
        </button>
        <button
          type="button"
          className="btn-secondary btn-sm"
          onClick={() => goTo(defaultDir)}
          style={{
            display: "inline-flex",
            alignItems: "center",
            gap: "5px",
            flexShrink: 0,
            height: "30px",
            fontSize: "12px",
            padding: "0 12px",
            borderRadius: "6px",
          }}
        >
          📦 当前默认下载目录
        </button>
      </div>

      <div
        style={{
          display: "flex",
          gap: "8px",
          alignItems: "center",
          flexShrink: 0,
        }}
      >
        <input
          id="folderPickerCurrentPath"
          type="text"
          readOnly
          aria-label="当前选定路径"
          value={displayPath}
          placeholder="当前选定路径..."
          style={{
            flex: 1,
            fontFamily: "monospace",
            fontSize: "12.5px",
            height: "32px",
            padding: "0 10px",
            background: "var(--bg-input)",
            border: "1px solid var(--border)",
            borderRadius: "var(--radius-sm)",
            color: "var(--text-main)",
          }}
        />
        <button
          type="button"
          className="btn-secondary btn-sm"
          disabled={!browsePath || browsePath === "/"}
          onClick={() => goTo(fsParent(browsePath))}
          style={{ height: "32px", padding: "0 10px" }}
        >
          ⬆️ 上一级
        </button>
        <button
          type="button"
          className="btn-primary btn-sm"
          onClick={() => {
            setMkdirOpen((value) => !value);
            setMkdirError("");
          }}
          style={{ height: "32px", padding: "0 10px" }}
        >
          ➕ 新建子文件夹
        </button>
      </div>

      {mkdirOpen ? (
        <div
          style={{
            display: "flex",
            alignItems: "center",
            gap: "8px",
            flexShrink: 0,
            flexWrap: "wrap",
          }}
        >
          <input
            type="text"
            aria-label="新建文件夹名称"
            placeholder="输入新文件夹名称"
            value={mkdirName}
            onChange={(event) => setMkdirName(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter") void createFolder();
            }}
            style={{ flex: 1, minWidth: "120px" }}
          />
          <button
            type="button"
            className="btn-primary btn-sm"
            disabled={mkdirBusy}
            onClick={() => void createFolder()}
          >
            {mkdirBusy ? "正在创建..." : "创建"}
          </button>
          {mkdirError ? (
            <p role="alert" className="legacy-error">
              {mkdirError}
            </p>
          ) : null}
        </div>
      ) : null}

      <div
        className="fs-browser-list"
        id="folderPickerList"
        style={{ flex: 1, minHeight: "100px", overflowY: "auto" }}
      >
        {loading ? (
          <div
            style={{
              textAlign: "center",
              color: "var(--text-muted)",
              padding: "24px",
            }}
          >
            加载中...
          </div>
        ) : error ? (
          <div role="alert" style={{ color: "#f87171", padding: "20px" }}>
            <p>读取目录失败: {error}</p>
            <button
              type="button"
              className="btn-secondary btn-sm"
              onClick={() => setReload((n) => n + 1)}
            >
              重试
            </button>
          </div>
        ) : folders.length === 0 ? (
          <div
            style={{
              textAlign: "center",
              padding: "28px 16px",
              color: "var(--text-muted)",
            }}
          >
            <div style={{ fontSize: "32px", marginBottom: "6px" }}>
              <FolderIcon />
            </div>
            <div
              style={{
                fontSize: "14.5px",
                fontWeight: 600,
                color: "var(--text)",
              }}
            >
              已就绪保存目录：
              <span style={{ color: "var(--primary)" }}>
                {browsePath.split("/").filter(Boolean).pop() || "此目录"}
              </span>
            </div>
            <div
              style={{
                fontSize: "12.5px",
                marginTop: "6px",
                color: "var(--text-dim)",
                lineHeight: 1.6,
              }}
            >
              当前文件夹下没有更深层的子文件夹。
              <br />
              您可直接点击下方【确定选择该目录】保存到此处，或点击右上角新建子文件夹。
            </div>
            <div
              style={{
                marginTop: "14px",
                display: "flex",
                gap: "8px",
                justifyContent: "center",
              }}
            >
              <button
                type="button"
                className="btn-primary btn-sm"
                style={{ padding: "6px 16px" }}
                onClick={confirm}
              >
                ✅ 确定选择该目录
              </button>
              <button
                type="button"
                className="btn-secondary btn-sm"
                style={{ padding: "6px 16px" }}
                onClick={() => goTo(fsParent(browsePath))}
              >
                ⬆️ 返回上一级
              </button>
            </div>
          </div>
        ) : (
          folders.map((folder) => {
            const isSelected = selected === folder.path;
            const { icon, clean } = folderIcon(folder);
            return (
              <div
                key={folder.path}
                className={
                  isSelected ? "fs-folder-item selected" : "fs-folder-item"
                }
                data-path={folder.path}
                onClick={() => setSelected(folder.path)}
                onDoubleClick={() => goTo(folder.path)}
              >
                <div
                  className="fs-folder-left"
                  role="button"
                  tabIndex={0}
                  style={{ flex: 1, minWidth: 0 }}
                  title={clean}
                  onClick={(event) => {
                    event.stopPropagation();
                    setSelected(folder.path);
                  }}
                  onDoubleClick={(event) => {
                    event.stopPropagation();
                    goTo(folder.path);
                  }}
                  onKeyDown={(event) => {
                    if (event.key === "Enter" || event.key === " ") {
                      event.preventDefault();
                      setSelected(folder.path);
                    }
                  }}
                >
                  <span style={{ fontSize: "16px", flexShrink: 0 }}>
                    {icon}
                  </span>
                  <span
                    style={{
                      whiteSpace: "nowrap",
                      overflow: "hidden",
                      textOverflow: "ellipsis",
                      fontWeight: folder.isShare ? 600 : 400,
                    }}
                    title={clean}
                  >
                    {clean}
                  </span>
                </div>
                <div
                  style={{
                    display: "flex",
                    gap: "6px",
                    alignItems: "center",
                    flexShrink: 0,
                  }}
                >
                  <button
                    type="button"
                    className="btn-primary btn-sm"
                    aria-label={`选择 ${clean}`}
                    style={{ padding: "3px 8px", fontSize: "11.5px" }}
                    onClick={(event) => {
                      event.stopPropagation();
                      setSelected(folder.path);
                      onSelect(folder.path);
                    }}
                  >
                    选择
                  </button>
                  <button
                    type="button"
                    className="btn-secondary btn-sm"
                    aria-label={`进入 ${clean}`}
                    style={{ padding: "3px 8px", fontSize: "11.5px" }}
                    onClick={(event) => {
                      event.stopPropagation();
                      goTo(folder.path);
                    }}
                  >
                    进入 ➔
                  </button>
                </div>
              </div>
            );
          })
        )}
      </div>
    </Dialog>
  );
}
