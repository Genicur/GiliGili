# GiliGili NSH Web 家庭自托管部署说明

## 定位与使用边界

GiliGili NSH Web 是面向**个人与家庭局域网自用**的轻量化 Web 端方案（桌面浏览器、手机浏览器、平板与智能电视/机顶盒浏览器），由静态 Wasm 前端与零依赖 Node 伴随服务组成。

- **不面向公网开放**：服务内置局域网 IP 守卫，默认仅放行回环地址、RFC1918 私网、链路本地与 Tailscale CGNAT（`100.64.0.0/10`）等私网来源，拒绝公网 IP 访问。
- **不建议直接暴露到公网**：如确需通过自建反向代理远程访问，应通过 VPN / Tailscale 接入，或至少启用 HTTPS + 家庭访问口令（`GILIGILI_PASSCODE`）。

## 前置条件

- **直接运行**：Node.js `>= 22`（运行期零第三方依赖）。如需从源码构建 Wasm，还需 Rust 工具链（`wasm32-unknown-unknown`）、`wasm-bindgen` `0.2.130`、Binaryen `wasm-opt`（`>= 120`，推荐 `version_134.a`）与已检出的 NSH 运行时。
- **容器运行**：Docker 与 Docker Compose（无需在宿主机安装 Rust 或 Node）。

## 一键本机 / 局域网启动

仓库根目录执行：

```bash
# 仅本机访问（默认 127.0.0.1:8787；如缺少 dist/ 会自动构建）
bash apps/web/nsh/start.sh

# 局域网共享（绑定 0.0.0.0，保持局域网 IP 守卫开启）
bash apps/web/nsh/start.sh --lan --port 8787

# 局域网共享 + 启用家庭访问口令
bash apps/web/nsh/start.sh --lan --port 8787 --passcode "你的家庭口令"

# 强制重新构建 dist/ 后启动
bash apps/web/nsh/start.sh --build --lan
```

常用参数与对应环境变量：

| 参数 | 环境变量 | 默认值 | 说明 |
| --- | --- | --- | --- |
| `--lan` / `--host <addr>` | `HOST` | `127.0.0.1` | `--lan` 等价于绑定 `0.0.0.0` |
| `--port <port>` | `PORT` | `8787` | 监听端口 |
| `--passcode <secret>` | `GILIGILI_PASSCODE` | 空（关闭） | 家庭访问口令，脚本不会明文打印 |
| `--build` | — | 自动按需 | 强制重新执行 `apps/web/nsh/build.sh` |
| `--allow-public` | `ALLOW_PUBLIC` | `0` | 放开公网 IP 限制（不推荐） |
| `--trust-proxy` | `TRUST_PROXY` | `0` | 信任反代 `X-Forwarded-For` / `X-Forwarded-Proto` |
| `--allowed-origin <origin>` | `ALLOWED_ORIGIN` | 空 | 仅允许单一显式跨域来源（忽略 `*`） |

访问模式说明：
- 默认按屏幕与输入方式自动适配布局；电视或大屏浏览器可直接打开 `http://<局域网IP>:8787/?device=tv`。

## Docker / Docker Compose 部署（NAS / 软路由）

镜像采用多阶段构建：编译阶段完成 Wasm + Asyncify 打包，运行镜像仅基于 `node:22-alpine`，只包含 `server.mjs` 与 `dist/`，以非 root 用户（`node`）运行并内置 `/healthz` 健康检查。

### 方式一：Docker Compose（推荐）

在仓库根目录执行：

```bash
# 不启用口令（仅局域网访问）
docker compose -f apps/web/nsh/docker-compose.yml up -d --build

# 启用家庭访问口令与自定义宿主机端口
GILIGILI_PORT=8787 GILIGILI_PASSCODE="你的家庭口令" \
  docker compose -f apps/web/nsh/docker-compose.yml up -d --build
```

默认模板已启用 `restart: unless-stopped`、`read_only: true`、`cap_drop: [ALL]`、非 root 用户与健康检查。

### 方式二：手动 Docker 构建

```bash
# 从源码构建完整单容器镜像（仓库根目录执行）
docker build -f apps/web/nsh/Dockerfile -t giligili-nsh-web:local .

# 若本机已运行 apps/web/nsh/build.sh 生成 dist/，可使用预构建阶段秒级打包：
docker build -f apps/web/nsh/Dockerfile --target runtime-prebuilt -t giligili-nsh-web:local .

# 或仅在 apps/web/nsh 目录上下文中打包预构建产物（仅包含 server.mjs 与 dist/）：
docker build --target runtime-prebuilt --build-arg PREBUILT_PREFIX=. -t giligili-nsh-web:local apps/web/nsh

# 启动容器
docker run -d --name giligili-web \
  --restart unless-stopped \
  --read-only --cap-drop ALL --security-opt no-new-privileges:true \
  -p 8787:8787 \
  -e GILIGILI_PASSCODE="你的家庭口令" \
  giligili-nsh-web:local
```

## 安全配置与多设备说明

- **局域网访问限制**：默认 `ALLOW_PUBLIC=0`，对 HTTP、媒体代理与直播弹幕 WebSocket 均强制校验客户端 IP 属于私网/回环范围，公网来源直接返回 `403`。
- **家庭口令开关**：配置 `GILIGILI_PASSCODE` 后，未认证页面请求会重定向到 `/_gate`，API/媒体/WebSocket 返回 `401`。认证成功后签发 HMAC-SHA256 `HttpOnly; SameSite=Strict` Cookie（`giligili_gate`，有效期 30 天），并对错误尝试按 IP 限流（5 分钟内失败 10 次返回 `429`）。
- **多设备独立账号**：服务端不集中持久化任何 B 站登录态。每台设备的账号 Cookie、浏览设置与播放偏好均保存在各自浏览器的本地存储中；代理请求按各自 `SESSDATA` 的 SHA-256 指纹隔离 WBI 签名缓存，不会跨设备串号。同一浏览器如需多账号隔离，可在地址栏附加 `?scope=名称`。

## 部署校验与回归入口

### 运行状态校验

```bash
curl -fsS http://127.0.0.1:8787/healthz
```

正常返回示例：

```json
{"ok":true,"wasmBytes":1234567,"gateEnabled":false}
```

当 `ok` 为 `true` 且 `wasmBytes > 0` 时表示前端产物与服务均已就绪；`gateEnabled` 反映家庭口令是否已开启。

### 自动化回归脚本

```bash
# 完整回归（Rust 单元测试 + Wasm 构建/检查 + Node 安全与媒体单测 + 实机冒烟测试）
bash scripts/web/check-nsh.sh

# 仅执行宿主单元测试、Node 测试与实机冒烟（跳过 Wasm 编译）
bash scripts/web/check-nsh.sh --skip-wasm

# 快速校验（Wasm 仅执行 cargo check，跳过 release 与 wasm-opt）
bash scripts/web/check-nsh.sh --check-only
```
