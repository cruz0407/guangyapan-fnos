# 传输列表与工具栏

桌面用同一套网格对齐文件与路径、状态与进度、速度与剩余时间、操作。移动端把前两列各铺满一行，速度和操作并排。方向切换与双向限速放在第一层；第二层只展示当前方向和筛选下可用的批量操作。历史包含失败与取消记录，空列表不显示清空入口。下载速度和预计时间沿用同一快照。

## GitHub 设计参考

- [qBittorrent WebUI](https://github.com/qbittorrent/qBittorrent/blob/148efd301f205f763fc059555874c00754d4c834/src/webui/www/private/scripts/dynamicTable.js)：固定指标列便于纵向比较；这里将百分比、大小和进度合为一列。
- [AriaNg](https://github.com/mayswind/AriaNg/blob/56d44dc9e822a6f59aae13a542a0cab6cf292d30/src/views/list.html)：小屏重排速度；这里复用同一组元素，不重复渲染。
- [Motrix](https://github.com/agalwood/Motrix/blob/c96ed0e0d2d16d445268cef91838f86d7e0206ef/src/renderer/routes/downloads/task-row.tsx)：文件名优先、完整标题可查；这里另列可复制路径，错误直接显示。
- [Transmission Web](https://github.com/transmission/transmission/blob/f2eae34dff59988ae8367a416482ae5e65e08066/web/public_html/index.html)：工具栏与筛选分层；这里将清空操作限定在对应方向的历史页。

使用原生 CSS、内联自绘线条和已有文件图标，无新增依赖。操作按钮提供名称、提示和焦点样式；轮询更新同一任务时恢复操作焦点。

## Chrome 截图与检查

隔离无头 Chrome 通过 CDP 载入内嵌页面，禁用联网和启动请求，注入模拟任务。六种宽度（320、375、768、991、1024、1440）分别检查下载、历史、空上传、上传和加载错误，核对横向溢出、按钮与输入框至少 44 × 44、操作图标和无障碍名称，另检查轮询焦点及下载失败重试。范围限于模拟数据与浏览器布局。

| 宽度 | 下载任务 | 空上传 | 补充 |
| --- | --- | --- | --- |
| 1440 | [浅色](download-1440.png) | [深色](empty-upload-1440.png) | [完成、失败、取消](history-1440.png) |
| 375 | [深色](download-375.png) | [浅色](empty-upload-375.png) | [文件与目录上传](upload-375.png) |
| 320 | [浅色](download-320.png) | [深色](empty-upload-320.png) | [加载失败与重试](retry-320.png) |
