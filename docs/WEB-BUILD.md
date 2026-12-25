# Building the web client

**English** · [Русский](WEB-BUILD.ru.md)

You need Rust with the `wasm32-unknown-unknown` target, Node.js 18 or newer and npm. The
machine that runs the finished program does not need Node.js.

On Windows run `powershell -ExecutionPolicy Bypass -File scripts/build-web.ps1`, on Linux
`bash scripts/build-web.sh release`. The scripts install the matching version of
wasm-bindgen into `tools`, and on the first build they get Binaryen through npm from
`scripts/wasm/package-lock.json`. To build faster, set the environment variable `WASM_OPT`
to the path of a native `wasm-opt` executable, version 132. Binaryen is then not installed
through npm.

The Cargo profile `web-release` is only for the browser client. The build removes debug
names, applies `wasm-opt -Os`, validates the module and makes gzip and Brotli versions of
the resources at the highest compression, which takes about a minute. It adds hints to
`index.html` that let the browser load the module and the fonts at once, without waiting for
`main.js`. Only icons from the component set go into the `assets` folder, as in the desktop
program. To try a change use
`-Profile quick` on Windows: no `wasm-opt` and no compressed copies. For debugging use `-Profile debug` on Windows or `bash scripts/build-web.sh debug`.

Deploy the whole folder `target/release/web` next to the program. `index.html` and `main.js`
are checked every time the page opens. The names of the module, its JS glue and the fonts
contain a hash of their content, so the browser can use them from its cache for up to a
year. The compressed `.gz` and `.br` copies are next to the originals. The server picks one
version by the `Accept-Encoding` header.

## Comparing builds

For the size on disk, compare the `pkg/*.wasm` files themselves. To estimate the first
load, add up the sizes of `pkg/*.gz` or of `pkg/*.br` separately. This includes the JS glue
and the fonts. Icons, API data and library pictures load separately. On the Network tab of
Chrome DevTools, check `Content-Encoding` and the amount transferred on the first visit,
then load the page again with the browser cache on.
