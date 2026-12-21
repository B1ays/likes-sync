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
async function loadFont(url) {
    const response = await fetch(url);
    if (!response.ok) throw new Error(`Font ${url}: HTTP ${response.status}`);
    return response.arrayBuffer();
}

try {
    const [, buffers] = await Promise.all([init(), Promise.all(fonts.map(loadFont))]);
    start(buffers);
} catch (error) {
    console.error(error);
    document.body.textContent = "Не удалось загрузить приложение. Обновите страницу.";
}
