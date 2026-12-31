# 新功能域模板

以 `logs/` 为最小样例。功能域各自拥有 `Page.tsx`（默认导出）、`model.ts`（纯函数、字段校验）、`api.ts`（复杂端点）、`*.module.css`、`*.test.tsx`。先用合成夹具固定请求和失败语义，再接 `app/Shell.tsx` 中已有的视图名。保持动态导入在组件外，避免切换时重复挂载。不要修改旧 HTML、生成的 Rust 表或产物。

```tsx
import { useQuery } from "@tanstack/react-query";
import { api } from "../../api/transport";

export default function Page() {
  const query = useQuery({
    queryKey: ["settings", "account-rights"],
    queryFn: ({ signal }) =>
      api<Record<string, unknown>>("/api/account/rights", { signal }),
  });
  if (query.error) return <p role="alert">{query.error.message}</p>;
  if (!query.data) return <p role="status">读取中…</p>;
  // 这里用域内解析器检查字段；未知值不等于零。
  return <h1>账号权益</h1>;
}
```

- 同一资源共享一个 query key，不包含凭据/路径。查询默认不会自动刷新；写操作仅由用户触发，提交中禁用按钮，按业务结果更新缓存或 invalidate 对应 key。不要全量回写设置。
- 连续读取参考 `logs/Page.tsx` 和 `app/TransferSummary.tsx`。`usePolledQuery` 需要稳定 key，单一挂载者；自动取消和 35s 超时依赖把 signal 传至 transport。不要在卡片中加时钟。上传控制器应高于页面，换账号/锁屏必须清理。
- 避免隐式 URL 和未校验外链；纯文本展示服务端内容。上下文只通过 `useSession`、`useAccount`、`useNotify` 与 `Dialog`，不要依赖 window 上的旧函数。表单、输入和按钮均需可访问名称，保留键盘操作、回焦和小屏交互。
- 本地业务测试用 `npm run typecheck && npm test`；若多 worker 并行，只由整合者最后一次 `npm run build` 并提交 `assets/web-next/`、`src/static_assets_next.rs`。验收以 Rust 嵌入版为准。
