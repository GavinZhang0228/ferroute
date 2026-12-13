import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

// 开发时（npm run dev）把接口请求转给本机的网关。不改 Host 和 Origin：
// 网关只接受同源的修改请求，转发后浏览器看到的仍然是 Vite 的地址，两边一致。
const gateway = process.env.FERROUTE_URL ?? "http://127.0.0.1:8080";

export default defineConfig({
  plugins: [react()],
  server: {
    proxy: {
      "/api": { target: gateway },
      "/v1": { target: gateway },
    },
  },
  build: {
    outDir: "dist",
    assetsDir: "assets",
    // 网页只在公司内部用，不追求兼容老浏览器
    target: "es2022",
  },
});
