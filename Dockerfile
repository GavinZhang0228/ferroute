# Ferroute 镜像。在服务器上用 deploy/compose.yaml 构建，服务器上不需要装 Rust 和 Node。
# 只用 Docker Hub 上的官方镜像（node、rust、debian），国内配个 Docker Hub 加速就能拉到。
# 不装 Docker 的服务器可以只导出程序本身，见下面的 binary 阶段。

# ── 网页 ─────────────────────────────────────────────────────
# 编译出来是静态文件，和 CPU 架构无关，用构建机自己的架构编译，交叉编译时也不用模拟
FROM --platform=$BUILDPLATFORM node:24-slim AS web
WORKDIR /web
COPY web/package.json web/package-lock.json ./
RUN --mount=type=cache,target=/root/.npm npm ci --no-audit --no-fund
COPY web/ ./
RUN npm run build

# ── 编译 ─────────────────────────────────────────────────────
# 网页会打包进程序里，部署时只有一个文件。
# 用 bookworm（glibc 2.36）编译：导出的程序在 Ubuntu 24.04、Debian 12 这些系统上也能直接运行
FROM rust:1.99.1-slim-bookworm AS build
ARG TARGETARCH
WORKDIR /src
COPY . .
COPY --from=web /web/dist web/dist
# 缓存挂载保存下载的依赖和编译产物：改代码后重新构建，只编译改动的部分。
# 不同 CPU 架构的编译产物放在不同目录，互不覆盖。
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,id=ferroute-target-bookworm,target=/src/target \
    cargo build --release --locked -p ferroute --target-dir "target/${TARGETARCH:-native}" \
 && install -D "target/${TARGETARCH:-native}/release/ferroute" /out/ferroute \
 && mkdir -p /out/data

# ── 只导出程序 ────────────────────────────────────────────────
# 给不装 Docker 的服务器用。比如在 Mac 上编译 x86 服务器用的程序：
#   docker build --platform linux/amd64 --target binary --output dist/linux-amd64 .
FROM scratch AS binary
COPY --from=build /out/ferroute /ferroute

# ── 运行 ─────────────────────────────────────────────────────
FROM debian:trixie-slim
# 访问厂商的 HTTPS 接口要用 CA 证书，直接从编译镜像里拿，不用再装软件包
COPY --from=build /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
COPY --from=build /out/ferroute /usr/local/bin/ferroute
# 放数据库的目录，交给下面的非 root 用户
COPY --from=build --chown=65532:65532 /out/data /var/lib/ferroute
USER 65532:65532
WORKDIR /var/lib/ferroute
EXPOSE 8080
ENTRYPOINT ["ferroute", "--config", "/etc/ferroute/config.toml"]
CMD ["serve"]
