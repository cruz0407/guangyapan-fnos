# P1 打包器差分验证记录（脱敏）

- 基线：`origin/main` = `7e1fa31`（本地分支 `feat/rust-packager-p1`；旧版封存 `a422a06`）
- 环境：Windows 工作区，Rust 1.97.1 / Cargo 1.97.1，Python 3.12.10，GNU tar 1.35；所有构建与差分均在 `tempfile.TemporaryDirectory` 隔离目录内进行，临时路径在报告中以 `<TMP>` 代替，不含用户名/密钥/令牌。
- 命令：
  - `cargo test --offline --manifest-path packaging/fpk-packager/Cargo.toml`（12 个 Rust 单元测试通过）
  - `python -m unittest tests.packaging_parity.test_packaging_parity -v`（12 个用例通过）
  - `python -m tests.packaging_parity.run_parity`
  - `python -m tests.packaging_parity.run_negative_controls`

## 1. 隔离差分结果

| 检查 | 结果 | 关键观察 |
| --- | --- | --- |
| legacy vs 新工具 `legacy-python`，x86_64 | PASS（0 差异） | 外层 18 条目、内层 49 条目；条目/类型/mode(0755/0644)/uid=gid=0/root:root/大小/SHA-256 全部一致；`manifest` 原始字节一致（`platform="x86"`, `arch="x86_64"`, changelog 前缀 `[X86_64 架构] `） |
| legacy vs 新工具 `legacy-python`，arm | PASS（0 差异） | 同上 18/49 条目；`platform="arm"`, `arch="arm64 aarch64 arm"`, changelog 前缀 `[ARM 架构] `；输出名 `guangyapan-1.2.19-arm.fpk` |
| 新工具写出的 `app.tgz`（`--app-tgz-out`） | PASS | 与 FPK 内嵌 `app.tgz` 字节一致；解包条目与旧版内层 0 差异 |
| CRLF 输入夹具 | PASS（0 差异） | 输入改造 `cmd/main`、`cmd/install_callback`、`ui/config`、`guangyapan/ratelimit.py`、`config.example.json`、`manifest` 全为 CRLF；旧新输出 0 差异，载荷/脚本/utils/配置/manifest 均无 `\r`，与 LF 源字节一致 |
| `--arch all` | PASS | 同时产出 x86_64/arm 两个 FPK，分别与单独构建 SHA-256 一致 |
| 可复现性 | PASS | legacy-python 与 rust profile 各连续构建两次，FPK 与 `app.tgz` SHA-256 各自一致（固定 mtime=0、gzip 头固定、条目排序） |
| `config.json` 隔离 | PASS | 夹具根与 `guangyapan/config.json` 放入随机令牌后，两个 profile 的外层/内层均无 `config.json` 条目、无令牌字节；`config.example.json` 5 个密钥字段为空 |
| Rust profile 布局（x86_64 + arm，合成二进制） | PASS | 外层 18 条目、载荷 32 条目；`guangyapan-rs` mode 0755 且字节等于 `--binary`；无任何 `.py`/`config.json`；`ui/images` 27 项；9 个 `cmd/*` 全部 0755、LF、无 Python/pip 命令调用；`manifest` 与同架构旧版逐字节一致 |
| Rust profile 真实构建产物 | PASS（布局） | 使用本机 `cargo build --release --offline --bin guangyapan-rs` 产物（PE32+，2,761,216 字节）打包：外层 18 条目、载荷 32 条目，`guangyapan-rs` 0755 保留原字节；`gzip -t`、`tar -tvzf` 正常；**该产物为 Windows PE，Linux ELF 未验证** |
| 外部工具兼容 | PASS | `gzip -t` 通过；GNU tar 1.35 可列出外层与内层、读取 `ui/config`/`manifest` |

旧版 fixture 参考规模：外层 18 条目、`app.tgz` 49 条目（旧版 zlib 压缩 app.tgz 1,324,671 字节 / FPK 1,067,322 字节；新工具 stored-block gzip 对应约 2,004,653 / 2,128,567 字节，体积更大但合法可读）。

## 2. 负对照（断言能抓错）

差分断言负对照（对已知正确的旧版 FPK 做定点篡改后，用同一比较器对照）：

| 负对照 | 期望被抓到 | 结果 |
| --- | --- | --- |
| 漏外层文件（删除 `cmd/upgrade_init`） | `missing entry: cmd/upgrade_init` | CAUGHT |
| 漏载荷文件（删除 `guangyapan/web_server.py`） | `app.tgz: missing entry: guangyapan/web_server.py` | CAUGHT |
| 改 `cmd/main` 权限 0755→0644 | `mode mismatch for cmd/main` | CAUGHT |
| 改载荷 `guangyapan/client.py` 权限 0755→0644 | `app.tgz: mode mismatch for guangyapan/client.py` | CAUGHT |
| 改属主（`icon.png` uid/gid=1000 user:user） | `owner mismatch for icon.png` | CAUGHT |
| 载荷注入 CRLF（`ui/config`） | `app.tgz: content mismatch for ui/config` | CAUGHT |
| 外层脚本注入 CRLF（`cmd/main`） | `content mismatch for cmd/main` | CAUGHT |
| 错 manifest 版本（1.2.19→9.9.9） | `manifest: value mismatch for version: expected '1.2.19', got '9.9.9'` | CAUGHT |
| 错 manifest 平台（x86→arm） | `manifest: value mismatch for platform` | CAUGHT |
| manifest 缺字段（删除 `service_port`） | `manifest: missing field: service_port` | CAUGHT |
| 多余载荷条目（`__pycache__/*.pyc`） | `app.tgz: unexpected entry: ...` | CAUGHT |
| 改 `app.tgz` 外层权限 0644→0755 | `outer app.tgz mode mismatch: expected 0o644, got 0o755` | CAUGHT |

打包器级负对照（输入/参数缺失必须显式失败，不得产出半成品）：

| 负对照 | 期望 | 结果 |
| --- | --- | --- |
| 缺 `icon.png`（且无 `guangyapan_real_icon_256.png`） | 非 0 退出并提及图标 | CAUGHT |
| 缺 `guangyapan/web_server.py` | 非 0 退出并提及缺失源文件 | CAUGHT |
| rust profile 未传 `--binary` | 非 0 退出并提及 `--binary` | CAUGHT |
| rust profile `--binary` 路径不存在 | 非 0 退出并提及 `missing Rust build artifact` | CAUGHT |
| 缺 `cmd/` 目录 | 非 0 退出并提及 `cmd directory` | CAUGHT |
| 正常夹具基线 | exit 0 且生成版本化 FPK | PASS（confirm baseline） |

## 3. 未验证 / 后续项（不得据此宣称可上线）

1. Linux 目标上构建 ELF `guangyapan-rs`（x86_64 与 `aarch64-unknown-linux-gnu`）并打包、解包校验。
2. 真实 fnOS 的安装 / 覆盖升级（`10236` 更新流程）/ 回滚 / 卸载；`packaging/rust/cmd/*` 中的 `bash /dev/tcp` 探测、`useradd`、`fuser`、`pkill`、`chown`、`TRIM_*` 解析均未在 Linux 执行。
3. `ui/config` 微应用入口与 `guangyapan-rs` 在 fnOS 桌面/服务管理下的实际启动、停止、日志轮转与端口释放。
4. Rust 核心 `src/main.rs` 当前绑定 `127.0.0.1`（旧 Python 服务监听 `0.0.0.0`），本打包任务未改核心；如需真机浏览器访问，需另行处理核心绑定并在真机验证。
5. gzip 压缩优化（当前 stored block 未压缩）、大文件流式处理（当前整包内存组装）。
6. 旧版 `verify_frontend_javascript()` node 门禁未包含在新工具中；legacy-python 发布流程若继续使用，需在调用侧保留该门禁。
7. CI 未接入（按边界要求未修改 CI）、未执行 `git push` / Release / NAS 部署。

## 4. P1 修复：stop 精确匹配与生命周期脚本末尾 LF

根因（D1 packaging-ci run 50817486862 x86_64 smoke，verifier exit 143）：`verify_fpk.py` 命令行带 `--binary target/.../release/guangyapan-rs`，`packaging/rust/cmd/main` 的 `stop_process` 执行 `pkill -9 -f "guangyapan-rs"` 时把父验证进程也匹配并发送信号，导致 verifier 提前退出；同时 9 个 Rust cmd 脚本缺末尾 LF（B12 观察项）。

修复范围仅 `packaging/rust/cmd/`（及本模块测试/文档）：

- `main`、`upgrade_init`、`uninstall_init` 移除 `pkill -f` / `pkill -u -f` 广播与 `fuser -k`，改为自包含的精确进程发现：pidfile 先经 `/proc/<pid>/exe`（精确 `${TARGET_DIR}/guangyapan-rs`，含真实路径与 ` (deleted)`）身份校验；shebang 脚本服务仅在解释器匹配且 `argv[1]` 精确等于服务路径时命中；fallback 扫描 `/proc/[0-9]*` 同一规则（无 procfs 时仅 pidfile + `pgrep -x guangyapan-rs`）；旧 Python 服务仅在 exe 为 `python*` 且 cmdline 精确包含安装路径 `main.py` 时停止；排除 `$$`/`$PPID`。
- 9 个脚本统一补齐末尾单个 LF（LF-only；`bash -n` 通过，包内脚本经打包器 LF 归一后与源码一致且末尾有 LF）。

本地隔离验证（Windows Git Bash，临时目录 + `TRIM_APPDEST`/`TRIM_PKGVAR`；不碰 NAS）：

| 验证 | 结果 |
| --- | --- |
| `tests/packaging_parity/test_lifecycle_stop.py`（5 用例） | PASS：9 脚本末尾单 LF/无 CR、无 `pkill`/`fuser`、`bash -n`、打包器 CRLF→LF 归一后内容一致、隔离启停全流程 |
| `tests/packaging_parity/lifecycle_stop_checks.sh real`（本机编译的 `target/release/guangyapan-rs.exe` 作为 `${TARGET_DIR}/guangyapan-rs`） | PASS 30 项：`main start` 成功并写 pidfile；`status` 0/3；`stop` 停止真实服务、移除 pidfile、保留 config.json 与 info.log；幂等 stop；删除 pidfile 后按 `/proc` 精确匹配停止孤儿服务；`upgrade_init` 停止服务并生成 config.json.bak、保留配置/日志；`uninstall_init` 停止服务且不删除 `@appdata`；shebang 脚本服务通过 `argv[1]` 精确匹配停止 |
| 误匹配反例（stop 期间持续存活） | PASS：`bash -c 'sleep 120' --binary <服务绝对路径>`；其他目录同名 `guangyapan-rs` 进程；`exec -a <服务绝对路径> sleep 120` 伪造 argv[0]；另手工验证 `python -c 'time.sleep(120)' --binary <服务路径>`（验证器形态）均存活；start/stop/restart 后反复检查 |
| `cargo fmt --check` / `cargo clippy --all-targets -D warnings` / `cargo test --offline`（fpk-packager） | PASS：fmt/clippy 干净，12 个 Rust 单测通过 |
| `packaging/fpk-packager` P1 套件：`test_packaging_parity`、`run_parity`、`run_negative_controls` | PASS：12 用例通过；run_parity ok=true；12 差分负对照 + 6 打包器负对照全部 CAUGHT |
| `tests/packaging_ci/test_verify_fpk.py`（从 `origin/main` d71d412 临时取出运行后已清理，未改工作区） | PASS：12 用例通过（含 x86_64/arm 有效包与 10 项负对照；Windows 下 `--smoke-start` 按设计跳过） |

仍未验证（本次不宣称已修复 CI 实跑）：

- GitHub Actions packaging-ci run 的 Linux x86_64 ELF `--smoke-start` 尚未重跑；本地仅用 Windows PE 产物与 mock 服务模拟，真实 ELF 在 `/proc` 下的 `exe`/`argv[1]` 行为与 CI 环境一致（静态 verify_fpk 通过）。
- 真实 fnOS 上 `useradd`、`chown`、`systemctl`、TRIM_* 路径与应用中心升级/卸载流程未执行；未推送、未发布、未触碰 NAS。


## 5. D25 修复验证（飞牛部署硬问题：GLIBC / 绑定地址 / 独立 appid/端口/版本）

- 基线：本地分支 `cruz0407/d25-fnos-deploy` 基于 `origin/main`（含 `9636468` 紧急修复；任务指定基线 `bcbcdec`，实际 fetch 后 main 前进至 `9636468`，在其上续做完整 D25）。
- 改动范围：`packaging/rust/manifest` 与 `packaging/rust/ui/config`（独立身份）；`packaging/fpk-packager`（rust profile 读取独立 manifest/ui config）；`packaging/rust/cmd/*`（`guangyapan-rust` 路径/用户、默认 `APP_PORT=8999`、停止进程只匹配本包 `guangyapan-rs`、移除旧 Python `main.py`/`pkill`/`fuser`/`systemctl stop guangyapan` 交互）；`src/main.rs`（默认 `0.0.0.0` + `BIND_ADDR` 覆盖 + 单测）；`.github/workflows/packaging-ci.yml`（GLIBC 符号检查 + Debian 12 容器冒烟 + 新身份/端口测试）；`tests/packaging_ci/*`、`tests/packaging_parity/*`、`tests/packaging_audit/lifecycle_behavior.sh` 与文档。
- 本地已验证（Windows 工作区，Rust 1.97.1 / Python 3.12.10；所有临时夹具均在隔离目录，不触碰 NAS/真实云）：
  - `cargo fmt --all -- --check`：PASS。
  - `cargo clippy --locked --all-targets -- -D warnings`：PASS。
  - `cargo test --locked --bin guangyapan-rs`：92 passed（含 default `0.0.0.0` 绑定、`BIND_ADDR=127.0.0.1`/`::1` 覆盖、非法地址拒绝、0.0.0.0 监听接受回环连接）。
  - `cargo fmt --check` + `cargo test --offline --manifest-path packaging/fpk-packager/Cargo.toml`：13 passed（含 profile manifest 路径独立）。
  - `python -m unittest -v tests.packaging_ci.test_deploy_compat tests.packaging_ci.test_verify_fpk`：28 passed（GLIBC 解析/阈值负对照、绑定契约、独立 manifest/ui/端口/生命周期一致性、旧 Python 包字段未被修改、FPK 布局与负对照）。
  - `python -m unittest -v tests.packaging_parity.test_packaging_parity tests.packaging_parity.test_lifecycle_stop`：17 passed（旧版 legacy-python 差分仍 0 差异；Rust profile 独立 manifest；隔离启停/升级/卸载/精确停止行为通过）。
- 新增 CI 门禁（实际 Actions 运行前无法本地完成的项及预期方式）：
  1. `package-verify` 各架构 `check_glibc.py --max 2.36 --binary ... --fpk ...`：在 GitHub `ubuntu-22.04` 上需 `binutils`（workflow 已安装）；预期 x86_64/arm64 最大依赖为 `GLIBC_2.35`（arm64 交叉 libc 同代），任何 `GLIBC_2.38/2.39` 将失败。
  2. `debian12:12` 容器冒烟：x86_64 原生 Docker，arm64 经 `docker/setup-qemu-action@v3` 在 QEMU binfmt 下执行 `debian:12`；运行 `debian12_smoke.sh` 检查 `guangyapan-rs --help`、FPK 解包、`cmd/main start/status/stop`、`/proc/net/tcp` 的 `0.0.0.0` 监听、容器非回环 IPv4 `/dev/tcp` 连接、`BIND_ADDR=127.0.0.1` 回环绑定及旧 `@appdata/guangyapan` 哨兵。
  3. 真实 fnOS 的并存安装/升级/卸载、桌面微应用（`guangyapan-rust.Application` / 8999）与多网卡防火墙行为仍未本地验证；未推送 GitHub、未发布 Release、未触碰 NAS。

## 6. D28 图标统一（Rust 与 Python 版一致）

- 对照基线：用户真机 Python 版包 `ui/images/*`（官方 v1.2.8 多分辨率图标，与仓库 `ui/images/*`、`guangyapan/icon-{size}.png` 字节一致）以及封存 `a422a06` 的 Web/静态图标。
- 不一致项与原因：
  1. 旧 Rust FPK（以及 `build_fpk.py` 的 legacy-python 输出）把 27 项 `ui/images/*` 全部写成 256px `icon.png`（`e22af…`，31341 字节）。原因是 `add_ui_config_and_images` 只查找仓库根 `icon-{size}.png`（仓库从未提供）后回退官方 `icon.png`，未读取仓库内现成的多分辨率图标；fnOS 桌面/应用中心按 `{0}` 取 16/32/48/64/128/512 时会得到缩小/放大的同一 256px 图，与 Python 版清晰的多分辨率图标观感不同。
  2. Rust Web `/icon.png`、`/icon-256.png` 原先返回源码树 `guangyapan/icon-256.png` 编码（22086 字节，`86208e…`），而安装后的 Python FPK 实际返回官方 `icon.png`（31341 字节，`e22af5…`）；两者均为 256×256 同一图但 PNG 编码不同（后者含 sRGB/eXIf 元数据）。
- 修复：仅 Rust profile 启用多分辨率来源：`icon-{size}.png`（仓库根）→ `guangyapan/icon-{size}.png` → `ui/images/icon_{size}.png` → `ui/images/{size}.png` → 官方 `icon.png`；6 个特殊别名（`icon_{0}.png`、`{0}.png`、`icon-{0}.png`、`0.png`、`icon_0.png`、`icon.png`）保持官方 `icon.png`。legacy-python profile 保持原逻辑，以维持封存 `a422a06` 差分字节一致。`assets/web/icon-256.png` 同步改为官方 `icon.png` 字节，`src/static_assets.rs` 断言更新。
- 未改：`assets/web/index.html`（D27 正在修改）、`brand_guangya_txt.svg`（`7d994a…`，与 Python 版一致）、`empty.png`、`brand_logo_text.png`、`favicon.ico`、`qrcode.min.js`、外包装 `ICON.PNG`/`ICON_256.PNG`/`icon.png` 与 `app.tgz/icon.png`（`e22af…`，不变）。

### 图标哈希对照（D28）

| 载荷/路径 | 尺寸 | 旧 Rust | 新 Rust = Python |
| --- | --- | --- | --- |
| `ui/images/{16,icon_16,icon-16}.png` | 16×16 | `e22af5…` (31341, 256px) | `52940da736cce44da15e93b975735005827b82c4d695561c8beb473d680235d7` (665) |
| `ui/images/{32,icon_32,icon-32}.png` | 32×32 | 同上 | `ff8b84fd00960d1429a0a91b7ab22cc740a7a1b71ae1bb6ec628c007d628265d` (1678) |
| `ui/images/{48,icon_48,icon-48}.png` | 48×48 | 同上 | `873cebd61a68d641dd02b13e6b7c0a57fd79f3583fc5f879a705c533d61cb985` (2831) |
| `ui/images/{64,icon_64,icon-64}.png` | 64×64 | 同上 | `91d2f84d5d696da1a4b48ce7c9430baf004591e03d2c23bf0680f80498c9748a` (4027) |
| `ui/images/{128,icon_128,icon-128}.png` | 128×128 | 同上 | `5b4a668acdf3d0cf2414c3b03f711c4d2d08c57a3515c69ed7a13cb21fad6d70` (10573) |
| `ui/images/{256,icon_256,icon-256}.png` | 256×256 | 同上 | `86208e7c1b3749c3c0c2c7f10d8f69cf5c44d36bcc2adff649710debd9d60595` (22086) |
| `ui/images/{512,icon_512,icon-512}.png` | 512×512 | 同上 | `680cc059c4ce8724f6dea2b4dc24a91899560c7cbf224b70fd472e3a994a3aff` (67616) |
| `ui/images/{icon_{0}, {0}, icon-{0}, 0, icon_0, icon}.png` | 256×256 | `e22af54e57756dd581760764f220a32fd3de3051a3f5a40586ef062fbfca8ffc` (31341) | 不变 |
| Web `/icon.png`, `/icon-256.png` (`assets/web/icon-256.png`) | 256×256 | `86208e7c1b3749c3c0c2c7f10d8f69cf5c44d36bcc2adff649710debd9d60595` (22086) | `e22af54e57756dd581760764f220a32fd3de3051a3f5a40586ef062fbfca8ffc` (31341) |
| 外层 `ICON.PNG`/`ICON_256.PNG`/`icon.png`、`app.tgz/icon.png` | 256×256 | `e22af54e…` | 不变 |
| `empty.png` / `brand_logo_text.png` / `favicon.ico` | — | `3a113841…` (26330) / `c45954a0…` (68829) / `e05d4aaa…` (41962) | 不变（与 Python 一致） |

- 本地验证：`cargo fmt --all -- --check`、`cargo clippy --locked --all-targets -- -D warnings`、`cargo test --locked --bin guangyapan-rs`、`cargo test --offline --manifest-path packaging/fpk-packager/Cargo.toml`（14 passed，新增多分辨率单测）；`tests.packaging_ci.test_verify_fpk`+`test_deploy_compat`（30 passed，新增 2 项图标负对照）、`tests.packaging_parity.test_packaging_parity`+`test_lifecycle_stop`（17 passed, 1 Windows 跳过）、`tests.packaging_parity.run_parity`（ok=true）、`tests.packaging_audit.test_packaging_audit`（1 passed，B12 独立审计）。
- 未验真机：未在真实 fnOS 安装确认桌面/应用中心各尺寸图标刷新（可能存在 fnOS 图标缓存，需用户实机确认应用中心图标是否更新）；未推送、未发布、未触碰 NAS。

## 7. D31 文件列表文件夹图标统一（Rust 内嵌页面）

- `assets/web/index.html` 将文件列表（表格/网格）、回收站、网盘目录树、NAS 文件夹/
  文件选择器、下载确认弹窗、快速 STRM 弹窗、上传任务列表及静态文件夹指示的 `📁`
  emoji 统一替换为固定黄色内联 SVG（`.folder-icon` / `getFolderIcon()`，
  `#E0A100`+`#FFC83D`，`width/height: 1em`），不依赖外网或系统 emoji 字体；文件类
  emoji、`💽`/`🏠`、D27 绑定与交互行为不变。
- `src/static_assets.rs`：`INDEX_HTML` 长度/哈希更新为 `446_068` /
  `109f5134ca260bcd9e65b7fb969e44230589bc9e560a84448d02617d3ec0ac70`
  （D27 440_967 + 5_101），新增 `folder_rows_render_fixed_svg_icon_without_emoji`
  静态契约测试；其余静态资源（含 D28 图标）哈希不变。未新增静态文件，无需新路由/缓存头。
- 本地验证：向 js/Node `tests/ui_parity/test_folder_icon_rendering.mjs` 8/8 与 D27
  4/4 通过；`cargo fmt`/严格 clippy/`cargo test --locked`（95 passed）通过；
  packaging_ci（30 passed）、packaging_parity（15 passed）、`run_parity`（ok=true）
  与 packaging_audit（1 passed）通过。
- 未验真机：未在真实 fnOS 浏览器确认黄色文件夹图标显示；未推送、未发布、未触碰 NAS。

## 8. D41 短信手机号输入框样式 / STRM 按钮显隐 / 动态端口（Rust 内嵌页面）

- `assets/web/index.html`：基础输入框规则补 `input[type="tel"]`/`email`/`url`，
  使短信手机号框与验证码框共享暗/亮主题下背景、`1px solid` 边框、圆角、内边距、
  文字色及橙色聚焦光晕；两套主题补 `--bg-tertiary`，`+86` 前缀改用该 token；
  `body` / 暗色主题设 `color-scheme: light/dark`。
- STRM 关闭时隐藏工具栏「生成 STRM」（`#toolbarQuickStrmBtn`）及文件行内
  `.row-strm-btn`（`refreshStrmQuickActionVisibility()`，在
  `applyStrmEnabledState()` 与 `renderFileList()` 调用），设置页开关/横幅/
  立即同步/清除已生成 STRM 保留不变。
- 设置页应用介绍地址与 STRM base_url 默认/placeholder/自动填充改由
  `getCurrentWebAccessInfo()` / `buildAccessUrlForHost()` 基于
  `window.location` 生成，Rust 包 8999 不再显示写死的 8998；已保存的
  `cfg.base_url` 保持原样。页面内不再残留 `8998` 字面量。
- `src/static_assets.rs`：`INDEX_HTML` 长度/哈希更新为 `448_768` /
  `d8a9ca695c4b0da87d2b8631eab5a8b17d1820dc2f6a78c21feac6f874f404a1`，新增
  3 项静态契约测试（含无 8998 残留、tel 共享规则、STRM 显隐）；其余静态资源哈希不变。
- 新增 UI 行为回归 `tests/ui_parity/test_d41_inputs_strm_port.mjs`（6/6）。
- 本地验证：Node D41 6/6、D31 8/8、D27 4/4；`cargo fmt --all -- --check` 与
  `cargo test --locked --bin guangyapan-rs static_assets::tests`（7/7）通过。
- 未验真机：需用户在 fnOS 8999 实机确认手机号输入框暗色/圆角/橙色聚焦观感、
  STRM 开关切换即时显隐、应用介绍与 STRM 默认地址显示 8999；未推送、未发布、
  未触碰 NAS/真实云。

## 9. D54 正式发布 1.3.0（方案 A）

- 生产元数据：`packaging/rust/manifest` 版本由预发布号改为正式 `1.3.0`，保持 `appname="guangyapan-rust"`、`service_port="8999"`、`desktop_applaunchname="guangyapan-rust.Application"`；`desc`、`display_name`、`changelog` 与 `packaging/rust/ui/config` 改为正式「光鸭网盘 (Rust 版)」描述。
- 发布工作流：`.github/workflows/release.yml` 改为 Rust FPK 正式发布，手动 `workflow_dispatch`（`tag_name` 可选，默认 `v<manifest version>` = `v1.3.0`）；在 `ubuntu-22.04` 使用 `./packaging/build_fpk.sh build-rust` 构建 x86_64 与 arm64 二进制，构建 `dist/guangyapan-1.3.0-x86_64.fpk` / `dist/guangyapan-1.3.0-arm.fpk`，执行 GLIBC <= 2.36 与 `verify_fpk.py` 校验，生成 `SHA256SUMS.txt`，由 `.github/scripts/extract_release_notes.py` 提取 1.3.0 说明；发布前由 `.github/scripts/check_release_version.py` 校验目标 tag/Release 不存在且版本号高于现有最新发布，仅创建新版本 Release（标题「光鸭网盘 fnOS v1.3.0」，target `main`，`--latest`），已存在或未递增时直接失败，不再刷新已有 Release，不改动历史 v1.2.19 / v1.2.18 发布。
- 文档：`README.md`、`RELEASE_NOTES.md`、`packaging/README.md`、`packaging/CI.md`、`docs/部署说明.md` 同步为 Rust 1.3.0 生产文档；`tests/packaging_ci` 与 `tests/audit_fix_d47` 的版本期望改为 `1.3.0`。
- 本地验证（Windows 工作区，2026-12-23）：
  - `cargo fmt --all -- --check`：PASS。
  - `cargo clippy --locked --offline --all-targets -- -D warnings`：PASS。
  - `cargo test --locked --offline`：PASS（库与二进制 176+ 用例、集成测试 1 项全部通过）。
  - `cargo test --offline --manifest-path packaging/fpk-packager/Cargo.toml`：14 passed。
  - `python -m unittest -v tests.packaging_ci.test_verify_fpk`：19 passed；`tests.packaging_ci.test_deploy_compat`：18 passed。
  - `python -m unittest -v tests.packaging_parity.test_packaging_parity tests.packaging_parity.test_lifecycle_stop`：17 passed（Windows 生命周期实机用例按设计跳过 1 项）；`python -m tests.packaging_parity.run_parity`：ok=true。
  - `python -m unittest -v tests.packaging_audit.test_packaging_audit`：1 passed。
  - `./packaging/build_fpk.sh build-rust --offline`：成功注入 `GYP_RUNTIME_VERSION=1.3.0`；`target/release/guangyapan-rs.exe --version` 输出 `guangyapan-rs 1.3.0`（忽略运行时 `GYP_RUNTIME_VERSION=9.9.9`）。
  - `D47_TARGET_EXE=target/release/guangyapan-rs.exe python -m unittest -v tests.audit_fix_d47.test_d47_runtime_version`：通过（编译期注入用例 ok，未注入回退用例因编译期注入按设计跳过）。
  - 使用本机 PE 二进制经 `packaging/build_fpk.sh build --profile rust --arch all` 生成 `guangyapan-1.3.0-x86_64.fpk`、`guangyapan-1.3.0-arm.fpk`，外层 `manifest` 版本 `1.3.0`、`app.tgz/ui/config` 为「光鸭网盘 (Rust 版)」。
  - UI 回归 `tests/ui_parity/*.mjs`：4 个脚本共 31/31 检查通过。
