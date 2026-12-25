// D80 regression: settings rate-limit copy matches D53/D76/D78 behaviour and
// update UI trusts the server active/stale flag for retry availability.
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const html = fs.readFileSync(path.resolve(here, "../../assets/web/index.html"), "utf8");

assert.ok(
  !html.includes("启用了限速后自动改用单流下载"),
  "obsolete single-stream wording must be removed"
);
assert.ok(
  html.includes("所有下载任务合计不超过该值；多连接分片仍受此合计限速"),
  "download limit copy must mention aggregate + multi-connection"
);
assert.ok(
  html.includes("所有上传任务合计不超过该值；0 表示不限速"),
  "upload limit copy must mention aggregate"
);
assert.ok(
  html.includes("保存后立即生效（运行中下载在 250ms 内按新速率生效）"),
  "settings modal must reflect live download-limit refresh"
);
assert.ok(
  html.includes("const active = st.active === true || (st.active === undefined && UPDATE_ACTIVE_STAGES.indexOf(stage) >= 0);"),
  "update UI must trust backend active so stale interrupted states can retry"
);
assert.ok(!html.includes("保存后对新开始的任务立即生效"), "old non-live wording must be gone");
console.log("D80 UI checks passed");
