import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import fs from "node:fs";
import path from "path";
import tailwindcss from "@tailwindcss/vite";

// @ts-expect-error process is a nodejs global
const host = process.env.TAURI_DEV_HOST;

const PHONE_ICON_FILES = [
  { source: "src-tauri/icons/phone-icon-256.png", fileName: "phone-assets/icon-256.png" },
  { source: "src-tauri/icons/phone-icon-512.png", fileName: "phone-assets/icon-512.png" },
] as const;

function normalizeId(id: string | null | undefined): string {
  return (id ?? "").replaceAll("\\", "/");
}

function isPhoneModuleId(id: string | null | undefined): boolean {
  const norm = normalizeId(id);
  return norm.includes("/src/phone/") || norm.endsWith("/phone.html");
}

function phonePwaPlugin() {
  return {
    name: "astryn-phone-pwa",
    apply: "build" as const,
    generateBundle: {
      order: "post" as const,
      handler(
        this: {
          emitFile: (file: { type: "asset"; fileName: string; source: string | Uint8Array }) => void;
        },
        _options: unknown,
        bundle: Record<
          string,
          | {
              type: "chunk";
              fileName: string;
              code: string;
              imports: string[];
              dynamicImports: string[];
            }
          | {
              type: "asset";
              fileName: string;
              source: string | Uint8Array;
            }
        >,
      ) {
        for (const icon of PHONE_ICON_FILES) {
          this.emitFile({
            type: "asset",
            fileName: icon.fileName,
            source: new Uint8Array(fs.readFileSync(path.resolve(__dirname, icon.source))),
          });
        }

        // Copy any shared chunk or asset referenced by phone.html into phone-assets/
        // so the phone server never needs /assets/ and the desktop entry is unchanged.
        const copied = new Map<string, string>();
        const queue: string[] = [];

        const enqueueShared = (fileName: string) => {
          if (!fileName || fileName.startsWith("phone-assets/") || copied.has(fileName)) {
            return;
          }
          const entry = bundle[fileName];
          if (!entry) {
            return;
          }
          const target = `phone-assets/${path.posix.basename(fileName)}`;
          copied.set(fileName, target);
          if (entry.type === "chunk") {
            queue.push(fileName);
            this.emitFile({ type: "asset", fileName: target, source: entry.code });
            for (const dep of [...entry.imports, ...entry.dynamicImports]) {
              enqueueShared(dep);
            }
          } else {
            this.emitFile({ type: "asset", fileName: target, source: entry.source });
          }
        };

        for (const [fileName, item] of Object.entries(bundle)) {
          if (fileName.startsWith("phone-assets/") && item.type === "chunk") {
            for (const dep of [...item.imports, ...item.dynamicImports]) {
              if (!dep.startsWith("phone-assets/")) {
                enqueueShared(dep);
                const base = path.posix.basename(dep);
                item.code = item.code.replaceAll(`../${dep}`, `./${base}`);
              }
            }
          }
        }

        while (queue.length > 0) {
          const orig = queue.shift()!;
          const entry = bundle[orig];
          if (entry?.type === "chunk") {
            for (const dep of [...entry.imports, ...entry.dynamicImports]) {
              enqueueShared(dep);
            }
          }
        }

        const htmlItem = bundle["phone.html"];
        if (htmlItem && htmlItem.type === "asset") {
          let html =
            typeof htmlItem.source === "string"
              ? htmlItem.source
              : Buffer.from(htmlItem.source).toString("utf8");
          const assetRefs = html.matchAll(/(?:src|href)="\/(assets\/[^"]+)"/g);
          for (const match of assetRefs) {
            enqueueShared(match[1]);
          }
          for (const [orig, target] of copied) {
            html = html.replaceAll(`"/${orig}"`, `"/${target}"`);
          }
          htmlItem.source = html;
        }
      },
    },
  };
}

// https://vite.dev/config/
export default defineConfig(async () => ({
  plugins: [react(), tailwindcss(), phonePwaPlugin()],

  resolve: {
    alias: {
      "@": path.resolve(__dirname, "./src"),
    },
  },

  build: {
    rollupOptions: {
      input: {
        main: path.resolve(__dirname, "index.html"),
        phone: path.resolve(__dirname, "phone.html"),
      },
      output: {
        entryFileNames: (chunkInfo) =>
          chunkInfo.name === "phone" || isPhoneModuleId(chunkInfo.facadeModuleId)
            ? "phone-assets/[name]-[hash].js"
            : "assets/[name]-[hash].js",
        chunkFileNames: (chunkInfo) =>
          chunkInfo.moduleIds.length > 0 && chunkInfo.moduleIds.every(isPhoneModuleId)
            ? "phone-assets/[name]-[hash].js"
            : "assets/[name]-[hash].js",
        assetFileNames: (assetInfo) => {
          const isPhoneAsset =
            assetInfo.names.some((name) => name === "phone.css" || name.startsWith("phone-")) ||
            assetInfo.originalFileNames.some(isPhoneModuleId);
          return isPhoneAsset
            ? "phone-assets/[name]-[hash][extname]"
            : "assets/[name]-[hash][extname]";
        },
      },
    },
  },

  // Vite options tailored for Tauri development and only applied in `tauri dev` or `tauri build`
  //
  // 1. prevent Vite from obscuring rust errors
  clearScreen: false,
  // 2. tauri expects a fixed port, fail if that port is not available
  server: {
    port: 1420,
    strictPort: true,
    host: host || false,
    hmr: host
      ? {
          protocol: "ws",
          host,
          port: 1421,
        }
      : undefined,
    watch: {
      // 3. tell Vite to ignore watching `src-tauri`
      ignored: ["**/src-tauri/**"],
    },
  },
}));
