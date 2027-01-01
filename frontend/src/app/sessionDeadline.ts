import { combineSignalsWithCleanup } from "../api/transport";

export class SessionTimeout extends Error {
  constructor() {
    super("验证超时，请检查 NAS 和网络连接后重试");
  }
}

// One budget for the whole operation (including generation reads and body
// consumption). Some embedded fetch implementations ignore abort; race too.
export async function withinSessionDeadline<T>(
  run: (signal: AbortSignal) => Promise<T>,
  parent?: AbortSignal,
  budgetMs = 15000,
): Promise<T> {
  const controller = new AbortController();
  const scope = combineSignalsWithCleanup(
    parent ? [controller.signal, parent] : [controller.signal],
  );
  let timer: number | undefined;
  const timeout = new Promise<never>((_, reject) => {
    timer = window.setTimeout(() => {
      reject(new SessionTimeout());
      controller.abort();
    }, budgetMs);
  });
  try {
    return await Promise.race([run(scope.signal), timeout]);
  } finally {
    window.clearTimeout(timer);
    scope.dispose();
  }
}
