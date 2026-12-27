import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";
import path from "node:path";

// Refit 前端构建配置：构建产物输出到 ./dist，由 Rust 后端通过 rust-embed 内嵌提供。
// 本地开发时 /api 与 /api/ws 统一代理至后端 :8080，保持同源 Cookie 与 WebSocket 通信。
export default defineConfig({
  plugins: [react(), tailwindcss()],
  resolve: {
    alias: { "@": path.resolve(__dirname, "./src") },
  },
  server: {
    proxy: {
      "/api": {
        target: "http://localhost:8080",
        changeOrigin: true,
        ws: true,
      },
    },
  },
  build: {
    outDir: "dist",
    emptyOutDir: true,
    rollupOptions: {
      output: {
        manualChunks(id) {
          if (!id.includes("node_modules")) return undefined;
          if (
            id.includes("framer-motion") ||
            id.includes("motion-dom") ||
            id.includes("motion-utils") ||
            id.includes("pnpm/motion@")
          ) {
            return "vendor-motion";
          }
          if (id.includes("@tanstack/react-query") || id.includes("@tanstack/query-core")) {
            return "vendor-query";
          }
          if (id.includes("lucide-react")) {
            return "vendor-icons";
          }
          if (
            id.includes("react-router") ||
            id.includes("pnpm/react-dom@") ||
            id.includes("pnpm/react@") ||
            id.includes("pnpm/scheduler@")
          ) {
            return "vendor-react";
          }
          return undefined;
        },
      },
    },
  },
});
