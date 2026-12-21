# D4 升级/回滚脚本兼容测试记录（脱敏）

- 基线：`origin/main` = `d031a8f`，本地分支 `feat/d4-upgrade-parity`；封存功能基线 `a422a06`（核对 `cli.py` 与 `cmd/*` 相对 `origin/main` 无差异）。
- 环境：Windows 工作区，Git Bash（`C:\Program Files\Git\usr\bin\bash.exe`，GNU bash 5.3.9），Python 3.12.10；所有脚本执行均在 `tempfile` 隔离目录内进行，真实破坏性命令全部被 `BASH_ENV` 受控 shim 与 PATH 包装 stub 拦截，未对宿主执行真实 `pkill`/`fuser`/`kill`/`chmod`/`chown`/删目录。
- 命令：
  - `python -m unittest tests.upgrade_parity.test_upgrade_parity -v`（58 个用例通过，约 15 秒）

## 1. 覆盖范围（分母：9 个旧脚本 + 58 个用例）

旧脚本：`cmd/main`、`cmd/install_callback`、`cmd/upgrade_init`、`cmd/upgrade_callback`、`cmd/uninstall_init`，以及 no-op/占位或仅保留原则的 `cmd/install_init`、`cmd/uninstall_callback`、`cmd/config_init`、`cmd/config_callback`。

| 主题 | 验证方式 | 结果 |
| --- | --- | --- |
| `cli.py` 八命令基线（server/list/download/magnet/torrent/tasks/upload/mkdir） | 静态 AST 解析 `add_parser` | PASS |
| 脚本可执行契约 | `bash -n` 全 9 个通过；规范 git blob 为 `#!/bin/bash`+LF；`build_fpk.py` 打包外层 `cmd/*` mode=0755（与 `packaging/VERIFICATION.md` 一致） | PASS |
| 目录解析优先级 | 静态顺序断言 + 运行时 `TRIM_*` 覆盖、无 `TRIM` 时 `/vol*` 布局解析、`/usr/local/apps/@appdata` 兜底、无匹配时 `/vol1/...` 默认路径隔离验证 | PASS |
| `install_callback` 配置迁移 | `.bak` 优先于 `TARGET/config.json` 优先于 `/vol*` 扫描（扫描顺序 `@appdata` 先于 `@appcenter`）；无配置时从 `config.example.json` 初始化；已有非空配置不覆盖；0 字节配置按缺失处理 | PASS |
| `install_callback` 权限/属主/用户 | `id` 失败时调用 `groupadd`/`useradd`（精确参数），存在时跳过；`chmod 600 config(.bak)`、`chmod -R 755 /var/apps/... TARGET/ui`、`chown -R guangyapan:guangyapan ...` | PASS |
| `upgrade_init` 备份/抢救 | 有效配置备份 `.bak`；`strm_config`/`access_token`/`download_dir`/`web_password_hash` 及空白变体识别；空值/无关键/畸形/空文件不识别；`TARGET/config.json` 抢救；`DATA` 有效时仍会用 `TARGET` 刷新 `.bak`（旧版基线行为）；`/vol*` 扫描顺序 `@appcenter` 先于 `@appdata` | PASS |
| `upgrade_callback` 回滚 | `config.json` 缺失或 0 字节时从 `.bak` 恢复；已有非空配置不被 `.bak` 覆盖；**非空损坏 JSON 不被校验也不被回滚**（旧版兼容基线）；两者皆缺时无害退出 0；权限/属主调用 | PASS |
| PID/日志/端口约定 | `APP_PORT=8998`、`PID_FILE=${DATA_DIR}/app.pid`、`LOG_FILE=${DATA_DIR}/info.log`、`CONFIG_PATH`/`PORT` 导出；`status` 0/3；启动轮询 17 次端口探测/超时 15 次 `sleep 1`；日志 `>10485760` 轮转 `.1`、等于阈值不轮转；升级前后 `app.pid`/`info.log` 保留 | PASS |
| 停止进程匹配范围 | 静态逐行清单精确比对（无未限定 `pkill -f main.py`/`pkill python`）；运行时精确参数序列：`pkill -TERM/-9 -f "guangyapan.*main\.py"`、`@appdata`/`@appcenter` 路径模式、`pkill -u guangyapan -f main.py`、`fuser -k 8998/tcp`、`systemctl stop guangyapan`；PID 文件存活/TERM 后退出/已死/缺失四种分支 | PASS |
| 卸载保留原则 | `uninstall_init`/`uninstall_callback` 不删除 `@appdata` 下配置、`.bak`、日志、PID、下载目录及 `TARGET/ui`；源码无 `rm` 行；`cmd/main` 仅 `rm -f "$PID_FILE"` | PASS |
| `oss2` pip 后台兜底 | `python3 import oss2` 模拟缺失；`pgrep` 防重锁；`install_callback`/`cmd/main` 使用 pypi.org+aliyun 镜像，`upgrade_callback` 使用清华镜像；仅记录 `nohup` 调用，不执行网络安装 | PASS |

## 2. 负对照（注错 → 命中 → 还原，8 项）

每个负对照仅修改临时副本，命中后还原原字节并再次通过；同时断言仓库旧脚本字节未变。

| 注错 | 期望命中 | 结果 |
| --- | --- | --- |
| `upgrade_callback` 删除 `.bak` 恢复块 | 缺失配置回滚断言失败 | CAUGHT |
| `upgrade_init` 去掉 `strm_config` 识别 | `strm_config` 备份断言失败 | CAUGHT |
| `upgrade_init` `fuser -k 8998/tcp` → `8999/tcp` | 端口停止序列断言失败 | CAUGHT |
| `uninstall_init` 去掉 `pkill -u guangyapan` 限定 | 静态停止模式清单断言失败 | CAUGHT |
| `cmd/main` `APP_PORT=8998` → `9000` | 端口探测 8998 断言失败 | CAUGHT |
| `uninstall_init` 追加 `rm -rf "$TRIM_PKGVAR"` | `@appdata` 保留断言失败 | CAUGHT |
| `install_callback` 删除 `chmod 600` | 配置权限断言失败 | CAUGHT |
| `cmd/main` 日志阈值 `10485760` → `104857600` | `10485761` 轮转断言失败 | CAUGHT |

## 3. 未验证 / 缺口（不得据此宣称真机通过）

1. 真实 fnOS/Linux 环境、真实 `TRIM_APPDEST`/`TRIM_PKGVAR` 注入、`/var/apps/guangyapan/{target,var}` 分支（需宿主路径，Windows 上仅静态断言顺序，未实际运行该分支）。
2. 真实 `pkill`/`fuser`/`kill`/`systemctl` 的匹配语义、PID 复用风险、信号竞态与子进程收尾；stub 仅验证脚本发出的精确命令与顺序。
3. 真实 `chmod`/`chown`/`useradd`/`groupadd`/`nohup`/`pip` 的系统效果；测试仅断言调用参数，不改变宿主权限/用户/网络。
4. Windows 工作区检出可能为 CRLF；测试以 git 规范 blob 校验 LF，实际 Linux/FPK 解包运行未在此执行。
5. Rust 生命周期脚本（`packaging/rust/cmd/*`）不在 D4 范围内，未在真机执行；真实后台服务启动、端口释放、日志轮转落盘与卸载后系统服务清理未验。