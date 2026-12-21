// Shared by the PowerShell and Linux builds. Only generated files are modified.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync, unlinkSync } from "node:fs";
import { join, parse } from "node:path";
import { fileURLToPath } from "node:url";
import { brotliCompressSync, constants, gzipSync } from "node:zlib";

const [, , out, profile] = process.argv;
if (!out || !["release", "debug"].includes(profile)) throw Error("Expected output folder and release|debug");
const pkg = join(out, "pkg");
const release = profile === "release";
const main = join(out, "main.js");
let entry = readFileSync(main, "utf8");

function emit(name, data) {
    const { name: stem, ext } = parse(name);
    const hash = createHash("sha256").update(data).digest("hex").slice(0, 16);
    const versioned = release ? `${stem}.${hash}${ext}` : name;
    const path = join(pkg, versioned);
    writeFileSync(path, data);
    if (release) {
        writeFileSync(path + ".gz", gzipSync(data, { level: 9 }));
        writeFileSync(path + ".br", brotliCompressSync(data, {
            params: { [constants.BROTLI_PARAM_QUALITY]: 9 },
        }));
    }
    return versioned;
}

if (release) {
    const wasm = "likes_web_bg.wasm";
    const js = "likes_web.js";
    const input = join(pkg, wasm);
    const optimized = input + ".opt";
    const native = process.env.WASM_OPT;
    const cli = fileURLToPath(new URL("./node_modules/binaryen/bin/wasm-opt", import.meta.url));
    const run = args => execFileSync(native || process.execPath, native ? args : [cli, ...args], { encoding: "utf8" });
    const version = run(["--version"]);
    if (!/version 132\b/.test(version)) throw Error("Expected Binaryen 132, got " + version);
    console.log("Optimizing web client with", version.trim());
    run([input, "-Os", "-o", optimized]);
    const bytes = readFileSync(optimized);
    if (!WebAssembly.validate(bytes)) throw Error("Invalid optimized WASM");
    const glue = readFileSync(join(pkg, js), "utf8");
    if (!glue.includes(wasm) || !entry.includes(js)) throw Error("Unexpected wasm-bindgen filenames");
    const wasmName = emit(wasm, bytes);
    const jsName = emit(js, glue.replaceAll(wasm, wasmName));
    entry = entry.replaceAll(js, jsName);
    for (const file of [optimized, input, join(pkg, js)]) unlinkSync(file);
}

for (const [, font] of entry.matchAll(/"\.\/pkg\/([\w-]+\.ttf)"/g)) {
    const data = readFileSync(new URL("../../crates/web/fonts/" + font, import.meta.url));
    entry = entry.replaceAll(font, emit(font, data));
}
writeFileSync(main, entry);
