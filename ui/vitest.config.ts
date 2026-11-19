import { defineConfig, mergeConfig } from "vitest/config";
import viteConfig from "./vite.config";

// vitest reads this file instead of vite.config.ts. The extra resolve
// conditions let solid-js pick its development + browser builds under
// jsdom; they stay out of vite.config.ts so production builds never see
// the "development" export condition.
export default mergeConfig(
  viteConfig,
  defineConfig({
    test: {
      environment: "jsdom",
    },
    resolve: {
      conditions: ["development", "browser"],
    },
  }),
);
