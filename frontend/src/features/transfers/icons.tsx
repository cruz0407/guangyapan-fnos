const PATHS: Record<string, string> = {
  download: "M12 3v12m-5-5 5 5 5-5M4 15v5h16v-5",
  upload: "M12 15V3m-5 5 5-5 5 5M4 15v5h16v-5",
  settings: "M3 7h4m4 0h10M3 17h10m4 0h4M7 5h4v4H7zM13 15h4v4h-4z",
  pause: "M8 5v14m8-14v14",
  resume: "M7 4l12 8-12 8z",
  cancel: "M21 12a9 9 0 1 1-18 0 9 9 0 1 1 18 0M9 9l6 6m0-6-6 6",
  delete: "M3 6h18M9 6V3h6v3M6 6l1 15h10l1-15m-8 4v7m4-7v7",
  retry: "M4 11a8 8 0 1 1 2 7M4 5v6h6",
  copy: "M9 9h11v12H9zM5 15H3V3h11v2",
  error: "M12 4 2 20h20zM12 10v4m0 3v.1",
  history: "M4 9a9 9 0 1 1 0 6M4 4v5h5m3-2v5l4 2",
  loading: "M4 12h1m6 0h1m6 0h1",
  file: "M6 3h8l4 4v14H6zM14 3v4h4",
  folder:
    "M3 6a2 2 0 0 1 2-2h5l2 3h7a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z",
  close: "M6 6l12 12M18 6 6 18",
  chevron: "M9 6l6 6-6 6",
};

export function Icon({
  name,
  size = 16,
}: {
  name: keyof typeof PATHS | string;
  size?: number;
}) {
  const path = PATHS[name] ?? PATHS.file ?? "";
  return (
    <svg
      className="tx-icon"
      aria-hidden="true"
      focusable="false"
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.8"
      strokeLinecap="round"
      strokeLinejoin="round"
    >
      <path d={path} />
    </svg>
  );
}
