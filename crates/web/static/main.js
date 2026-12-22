import init, { start } from "./pkg/likes_web.js";
import "./navigation.js";

// Keep the full character sets and cache fonts independently of application updates.
const fonts = [
    "./pkg/Inter-Regular.ttf",
    "./pkg/Inter-Medium.ttf",
    "./pkg/Inter-SemiBold.ttf",
    "./pkg/Inter-Bold.ttf",
    "./pkg/DejaVuSans.ttf",
];
// TrueType, OpenType and "true" (Apple) font signatures.
const FONT_MAGIC = [0x00010000, 0x4f54544f, 0x74727565];
async function loadFont(url) {
    const response = await fetch(url);
    // An ended session redirects to the sign-in page, which is not a font.
    if (!response.ok || response.redirected) throw new Error(`Font ${url}: HTTP ${response.status}`);
    const buffer = await response.arrayBuffer();
    if (buffer.byteLength < 4 || !FONT_MAGIC.includes(new DataView(buffer).getUint32(0))) {
        throw new Error(`Font ${url}: not a font`);
    }
    return buffer;
}

try {
    const [, buffers] = await Promise.all([init(), Promise.all(fonts.map(loadFont))]);
    // the tabs on a phone are a page element, not a part of the canvas
    document.fonts.add(new FontFace("Inter", buffers[1], { weight: "500" }));
    start(buffers);
} catch (error) {
    console.error(error);
    document.body.textContent = "Не удалось загрузить приложение. Обновите страницу.";
}
