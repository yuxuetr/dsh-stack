#!/usr/bin/env node
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const scriptDir = dirname(fileURLToPath(import.meta.url));
const clientRoot = dirname(scriptDir);
const inputPath = join(clientRoot, "apps/dsh-app/assets/app.css");
const outputPath = join(clientRoot, "apps/dsh-app/assets/app.generated.css");
const forceRebuild = process.argv.includes("--force");

const candidates = [
  process.env.DIOXUS_UI_ROOT,
  resolve(clientRoot, "..", "..", "..", "dioxus-ui"),
  resolve(clientRoot, "..", "..", "dioxus-ui"),
  resolve(clientRoot, "..", "dioxus-ui"),
].filter(Boolean);

const dioxusUiRoot = candidates.find(
  (dir) =>
    existsSync(join(dir, "node_modules", "@tailwindcss", "node")) &&
    existsSync(join(dir, "crates", "dioxus-shadcn", "src")),
);

if (!dioxusUiRoot) {
  if (!forceRebuild && existsSync(outputPath)) {
    console.log(
      `[build-css] DIOXUS_UI_ROOT not configured; reusing committed ${outputPath}`,
    );
    process.exit(0);
  }
  console.error(
    "[build-css] ERROR: dioxus-ui checkout with @tailwindcss/node not found.\n" +
      "  Set DIOXUS_UI_ROOT=/path/to/dioxus-ui (clone https://github.com/dioxuspress/dioxus-ui and run npm install).",
  );
  process.exit(1);
}

const dioxusUiNodeModules = join(dioxusUiRoot, "node_modules");
const requireFromUi = createRequire(join(dioxusUiNodeModules, "_resolve.cjs"));
const twNodePath = requireFromUi.resolve("@tailwindcss/node");
const twOxidePath = requireFromUi.resolve("@tailwindcss/oxide");

const { compile } = await import(pathToFileURL(twNodePath).href);
const { Scanner } = await import(pathToFileURL(twOxidePath).href);

const sourceCss = readFileSync(inputPath, "utf8").replace(/^@source .*\n/gm, "");
const compiler = await compile(sourceCss, {
  base: dioxusUiRoot,
  onDependency: () => {},
});

const scanSources = [
  { base: join(clientRoot, "apps/dsh-app/src"), pattern: "**/*.rs", negated: false },
  { base: join(dioxusUiRoot, "crates/dioxus-shadcn/src"), pattern: "**/*.rs", negated: false },
  { base: join(dioxusUiRoot, "crates/dioxus-shadcn-core/src"), pattern: "**/*.rs", negated: false },
];

const scanner = new Scanner({ sources: scanSources });
const compiled = compiler.build(scanner.scan());
const finalCss = compiled.endsWith("\n") ? compiled : `${compiled}\n`;

writeFileSync(outputPath, finalCss, "utf8");
console.log(`compiled ${outputPath} (${finalCss.length} bytes)`);
