# 部署指南

## Docker 部署

仓库将更名为 `Vunori`，GitHub 所有者保持不变。当前仓库名和 Vunori 镜像包尚未切换；CI 从 `github.repository` 动态生成 GHCR 路径，首个新包发布后再配置 `VUNORI_IMAGE`，不预设新组织或包已存在。

根目录的 Compose 文件从当前源码构建，并保留既有 `./data`、`./comics`、`/var/cache/otamoryx` 挂载。数据库仍使用 `data/otamoryx.db`。

### 使用 Docker Compose

项目根目录可以直接使用：

```bash
# 设置随机密钥；升级时使用旧 JWT_SECRET 的原值，不要生成新密钥
export VUNORI_JWT_SECRET="replace-with-a-long-random-secret"

# 首次启动或源码更新后重建
docker compose up -d --build

# 查看日志
docker compose logs -f

# 停止服务
docker compose down
```

从旧容器迁移：

```bash
docker stop otamoryx
docker compose up -d --build
```

停止旧容器后再启动新容器，避免两个版本同时打开同一 SQLite 数据库。保持原有 data、comics、cache 挂载路径及 JWT 密钥即可；旧容器停止后可保留作回退，不要删除或移动其数据目录。

### 从源码构建

Compose 使用 Dockerfile 构建 Vunori。镜像发布就绪后，用 `VUNORI_IMAGE` 指定发布镜像；旧 `OTAMORYX_IMAGE` 仍可作为回退输入，且优先级低于 `VUNORI_IMAGE`。

使用发布镜像时执行 `docker compose up -d --no-build --pull always`，避免从当前 checkout 构建并覆盖所选镜像标签。首个 GHCR 包发布后需确认其公开可见且可匿名拉取。

## 本地部署

### 后端

```bash
cd backend
cargo run --release
```

默认监听地址：

```bash
http://127.0.0.1:8080
```

### 前端

```bash
cd frontend
pnpm build
# 部署 dist/ 目录到 web 服务器
```

### Tauri 桌面版

当前仓库尚未包含 `frontend/src-tauri/` 工程，桌面端仍处于规划阶段，暂不提供可执行构建步骤。

## AI 连接配置

AI 设置支持多个 OpenAI-compatible 连接配置。当前选中的配置优先处理新任务；当网络超时、限流或服务端错误发生时，任务会按配置列表顺序切换到其他已启用的配置。已切换的任务会保留最后成功选中的配置作为后续重试的首选。

Ollama 可通过其 OpenAI-compatible API 配置：

```text
配置名称: Ollama 本地
Base URL: http://localhost:11434/v1
模型: qwen3:8b
认证方式: 无认证
```

在 Docker 中运行 Vunori 且 Ollama 运行在宿主机时，`localhost` 指向容器自身。请改用宿主机可访问的地址，例如 `http://host.docker.internal:11434/v1`（取决于 Docker 平台），或将两个服务放到同一 Docker 网络中。

### GPU Gate 请求头切换

应用默认只发送原有 `X-OtamoryX-*` 审计头。聊天、视觉、JEV、原生决策与 embedding 请求共用这一规则；品牌更名不更换任务、尝试或租约身份。

| 应用配置 | 旧 Gate | 已支持双代请求头的新 Gate |
| --- | --- | --- |
| 默认或 `VUNORI_GPU_GATE_NEW_HEADERS=false` | 沿用旧协议 | 继续接受旧头 |
| `VUNORI_GPU_GATE_NEW_HEADERS=true` | 不可启用：新头可能透传上游 | 同时发送新旧头，Gate 须剥离两代头并关联同一审计记录 |

先部署支持双代请求头的 GPU Gate，确认新旧头均能正确审计且不会透传上游，再将应用的 `VUNORI_GPU_GATE_NEW_HEADERS` 设为 `true` 并重启应用。只有显式值 `true` 才会开启；缺省、空值或其他值均保留旧协议。没有完成配对验证时保持默认值。

这是一项新的部署开关，只读取进程环境中的 `VUNORI_GPU_GATE_NEW_HEADERS`，没有旧前缀或无前缀别名；旧变量不会隐式启用新协议。其余已有配置仍保留下文的新旧键优先级。

启用后，`X-Vunori-*` 和 `X-OtamoryX-*` 使用相同任务、尝试和请求 ID；同一尝试中的不同 HTTP 请求仍使用不同请求 ID。回退到旧 Gate 前，先将该变量恢复为 `false` 并重启应用。本次更名不要求改变任何租约名称。

## 环境变量

```bash
# 数据库位置（文件名是旧版持久化身份，升级时继续使用）
VUNORI_DATABASE_URL=sqlite:./data/otamoryx.db

# JWT 签名密钥（生产环境必须设置长度足够的随机值）
VUNORI_JWT_SECRET=replace-with-a-long-random-secret

# 缓存目录
VUNORI_CACHE_PATH=./data/cache

# 服务监听地址
VUNORI_BIND_ADDRESS=0.0.0.0:8080

# 允许的跨域来源
VUNORI_CORS_ORIGINS=http://localhost:5173,https://yourdomain.com
```

对同一设置，新 `VUNORI_` 键优先，其次是旧 `OTAMORYX_` 键，最后是原有未加前缀的键（例如 `JWT_SECRET`、`DATABASE_URL`）。旧变量仍可用；新旧 JWT 密钥并存时必须保留新值，以避免意外更换签名密钥。

空值视为未设置。未通过环境传入 JWT 密钥时，后端继续读取原有 `.env`（也支持 `ENV_FILE` 及其新旧前缀）；保留既有文件及其中的密钥即可复用原登录。新部署应显式设置随机密钥；容器重建前也应保存自动生成的 `.env` 或改为传入同一密钥。

### 升级时保留的旧标识

- `data/otamoryx.db` 和 `.otamoryx-trash` 是既有数据位置；不改名、不迁移，SQLite migration 文件也保持原校验和。
- 旧环境变量、`OTAMORYX_IMAGE`、浏览器跨标签状态键和阅读器事件名继续读取或监听。
- GPU Gate 审计默认保留旧请求头；先部署并验证兼容 Gate，再显式开启新旧双头。
- 插件 FFI/Host API 名称及现有插件临时目录仍保留旧前缀，以维持扩展兼容。
- 旧容器名和缓存挂载目录用于识别、停止旧实例及沿用原挂载；新容器名为 `vunori`。
- 两个初始化 migration 中的旧品牌注释不改写，避免改变历史 migration 校验和。

漫画库路径由系统设置持久化管理；Docker Compose 默认将宿主机的 `./comics` 挂载到容器的 `/app/data/comics`。

## 健康检查

- 进程健康：`GET /health`
- 系统健康：`GET /api/v1/system/health`
