// Shared by the PowerShell and Linux builds. Only generated files are modified.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { copyFileSync, mkdirSync, readFileSync, writeFileSync, unlinkSync } from "node:fs";
import { join, parse } from "node:path";
import { fileURLToPath } from "node:url";
import { brotliCompressSync, constants, gzipSync } from "node:zlib";

const [, , out, profile, iconCrate] = process.argv;
if (!out || !["release", "quick", "debug"].includes(profile) || !iconCrate) {
    throw Error("Expected output folder, release|quick|debug and the gpui-kit-assets folder");
}
const pkg = join(out, "pkg");
const release = profile === "release";
// quick has the names of a release, which browsers cache right, without the slow steps
const hashed = profile !== "debug";
const main = join(out, "main.js");
let entry = readFileSync(main, "utf8");

function emit(name, data) {
    const { name: stem, ext } = parse(name);
    const hash = createHash("sha256").update(data).digest("hex").slice(0, 16);
    const versioned = hashed ? `${stem}.${hash}${ext}` : name;
    const path = join(pkg, versioned);
    writeFileSync(path, data);
    if (release) {
        writeFileSync(path + ".gz", gzipSync(data, { level: 9 }));
        writeFileSync(path + ".br", brotliCompressSync(data, {
            params: {
                [constants.BROTLI_PARAM_QUALITY]: constants.BROTLI_MAX_QUALITY,
                [constants.BROTLI_PARAM_LGWIN]: constants.BROTLI_MAX_WINDOW_BITS,
                [constants.BROTLI_PARAM_SIZE_HINT]: data.length,
            },
        }));
    }
    return versioned;
}

if (hashed) {
    const wasm = "likes_web_bg.wasm";
    const js = "likes_web.js";
    const input = join(pkg, wasm);
    if (release) optimize(input);
    const bytes = readFileSync(input);
    if (!WebAssembly.validate(bytes)) throw Error("Invalid WASM");
    const glue = readFileSync(join(pkg, js), "utf8");
    if (!glue.includes(wasm) || !entry.includes(js)) throw Error("Unexpected wasm-bindgen filenames");
    const wasmName = emit(wasm, bytes);
    const jsName = emit(js, glue.replaceAll(wasm, wasmName));
    entry = entry.replaceAll(js, jsName);
    for (const file of [input, join(pkg, js)]) unlinkSync(file);
}

function optimize(path) {
    const native = process.env.WASM_OPT;
    const cli = fileURLToPath(new URL("./node_modules/binaryen/bin/wasm-opt", import.meta.url));
    const run = args => execFileSync(native || process.execPath, native ? args : [cli, ...args], { encoding: "utf8" });
    const version = run(["--version"]);
    if (!/version 132\b/.test(version)) throw Error("Expected Binaryen 132, got " + version);
    console.log("Optimizing web client with", version.trim());
    run([path, "-Os", "-o", path]);
}

for (const [, font] of entry.matchAll(/"\.\/pkg\/([\w-]+\.ttf)"/g)) {
    const data = readFileSync(new URL("../../crates/web/fonts/" + font, import.meta.url));
    entry = entry.replaceAll(font, emit(font, data));
}
writeFileSync(main, entry);

// Without these hints the browser finds the module and the fonts only after it
// has run main.js. "crossorigin" makes the hint match the later fetch().
const index = join(out, "index.html");
const html = readFileSync(index, "utf8");
const glueName = entry.match(/"\.\/(pkg\/likes_web[\w.]*\.js)"/)?.[1];
const wasmPath = glueName && readFileSync(join(out, glueName), "utf8").match(/likes_web_bg[\w.]*\.wasm/)?.[0];
if (!wasmPath || !html.includes("</head>")) throw Error("Cannot add preload hints");
const fetched = ["pkg/" + wasmPath, ...[...entry.matchAll(/"\.\/(pkg\/[\w.-]+\.ttf)"/g)].map(m => m[1])];
const hints = [
    ...[glueName, "navigation.js"].map(path => `<link rel="modulepreload" href="${path}">`),
    ...fetched.map(path => `<link rel="preload" href="${path}" as="fetch" crossorigin>`),
];
writeFileSync(index, html.replace("</head>", () => hints.join("\n") + "\n</head>"));

// The icons components can draw, the same set the desktop program embeds.
mkdirSync(join(out, "assets", "icons"), { recursive: true });
for (const icon of readFileSync(join(iconCrate, "default-icons.txt"), "utf8").split(/\r?\n/).filter(Boolean)) {
    copyFileSync(join(iconCrate, "assets", icon), join(out, "assets", icon));
}
// The menu icon that set lacks: the browser client draws the phone's tabs from files.
copyFileSync(fileURLToPath(new URL("../../crates/gui/assets/icons/plug.svg", import.meta.url)), join(out, "assets", "icons", "plug.svg"));
