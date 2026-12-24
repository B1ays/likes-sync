import assert from "node:assert/strict";
import { webcrypto } from "node:crypto";
import { readFileSync } from "node:fs";
import test from "node:test";
import { runInNewContext } from "node:vm";

const source = readFileSync(new URL("../../crates/web/static/navigation.js", import.meta.url), "utf8");

function browser(ime = null) {
    const listeners = {};
    const entries = [null];
    let index = 0;
    const history = {
        get state() { return entries[index]; },
        replaceState(state) { entries[index] = structuredClone(state); },
        pushState(state) { entries.splice(++index, Infinity, structuredClone(state)); },
        back() { listeners.popstate({ state: entries[--index] }); },
        forward() { listeners.popstate({ state: entries[++index] }); },
    };
    const changes = [];
    const window = {
        crypto: webcrypto, history, scrollY: 0,
        MutationObserver: class {
            constructor(callback) { this.callback = callback; }
            observe(target) { target.modeChanged = this.callback; }
        },
        document: { querySelector: () => ime, documentElement: {
            classList: { toggle(_, active) { window.locked = active; } },
            style: { setProperty(_, value) { window.range = value; } },
        } },
        addEventListener(name, listener) { listeners[name] = listener; },
        scrollTo(_, y) { window.scrollY = y; },
    };
    window.window = window;
    runInNewContext(source, window);
    window.installNavigation((...args) => changes.push(args));
    const paint = (page, layer = "", value = "", y = 0) => window.navigationFrame(page, layer, value, y, 600);
    return { window, history, changes, paint, scroll: listeners.scroll, wheel: listeners.wheel };
}

test("only scrollable library areas take wheel input from the document", () => {
    const { window, paint, wheel } = browser();
    window.HTMLCanvasElement = class {};
    const target = new window.HTMLCanvasElement();
    const documentScrolls = (x, deltaY) => {
        let native = false;
        wheel({ target, clientX: x, clientY: 100, deltaY, stopPropagation() { native = true; } });
        return native;
    };
    paint("library");
    // the tags, then the text of a picture that fits its frame
    window.libraryAreas(new Float32Array([250, 16, 210, 600, 0, 400, 600, 16, 200, 300, 0, 0]));
    assert.equal(documentScrolls(300, 10), false);
    assert.equal(documentScrolls(300, -10), true);
    assert.equal(documentScrolls(500, 10), true);
    assert.equal(documentScrolls(650, 10), true);
    // the tags are at their end, the text is long and at its start
    window.libraryAreas(new Float32Array([250, 16, 210, 600, 400, 400, 600, 16, 200, 300, 0, 150]));
    assert.equal(documentScrolls(300, 10), true);
    assert.equal(documentScrolls(300, -10), false);
    assert.equal(documentScrolls(650, 10), false);
    assert.equal(documentScrolls(650, -10), true);
    paint("overview");
    assert.equal(documentScrolls(300, -10), true);
});

test("the focused mobile IME is only editable while GPUI requests text input", () => {
    const ime = { inputMode: "none", addEventListener(name, fn) { this[name] = fn; } };
    browser(ime);
    assert.equal(ime.readOnly, true);
    ime.inputMode = "text";
    ime.focus();
    assert.equal(ime.readOnly, false);
    ime.inputMode = "none";
    ime.modeChanged();
    assert.equal(ime.readOnly, true);
});

test("native scrolling restores each page independently without a scroll feedback loop", () => {
    const { window, history, changes, paint, scroll } = browser();
    paint("overview");
    assert.equal(window.range, "600px");
    window.scrollY = 285;
    scroll();
    assert.deepEqual(changes.pop(), ["", "", "", 285]);
    paint("overview", "", "", 285);
    paint("library");
    assert.equal(window.scrollY, 0);
    scroll();
    assert.equal(changes.length, 0);
    history.back();
    assert.deepEqual(changes.at(-1), ["overview", "", "", 285]);
    paint(...changes.pop());
    assert.equal(window.scrollY, 285);
    history.forward();
    assert.deepEqual(changes.pop(), ["library", "", "", 0]);
});

test("swipes replace the viewer entry and Back unwinds details before the viewer", () => {
    const { window, history, paint, changes } = browser();
    paint("library");
    paint("library", "viewer", "3");
    paint("library", "viewer", "4");
    paint("library", "info", "4");
    assert.equal(window.locked, true);
    history.back();
    assert.deepEqual(changes.at(-1), ["library", "viewer", "4", 0]);
    paint(...changes.pop());
    history.back();
    assert.deepEqual(changes.at(-1), ["library", "", "", 0]);
    paint(...changes.pop());
    assert.equal(window.locked, false);
});

test("the phone's tabs are built once, marked and removed with the phone layout", () => {
    const { window } = browser();
    const element = () => ({
        style: { setProperty() {} }, children: [], attributes: {}, listeners: {},
        setAttribute(name, value) { this.attributes[name] = value; },
        removeAttribute(name) { delete this.attributes[name]; },
        addEventListener(name, fn) { this.listeners[name] = fn; },
        // the browser turns appended strings into text nodes
        append(...nodes) { this.children.push(...nodes.map(n => typeof n === "string" ? { textContent: n } : n)); },
        get lastChild() { return this.children.at(-1); },
        remove() { window.document.body.children = []; },
    });
    window.document.createElement = element;
    window.document.body = element();
    const opened = [];
    window.installNavigation(() => {}, tab => opened.push(tab));
    const spec = (current, labels = ["a", "b"]) => JSON.stringify({
        height: 60, horizontal: false, labelSize: 11, background: "", border: "", color: "", active: "",
        items: labels.map((label, i) => ({ label, icon: "/i.svg", current: i === current })),
    });
    const marked = () => window.document.body.children[0].children.map(b => b.attributes["aria-current"]);
    window.showTabs(spec(0));
    window.showTabs(spec(1));
    assert.equal(window.document.body.children.length, 1);
    assert.deepEqual(marked(), [undefined, "page"]);
    // another language: the same buttons, new labels
    window.showTabs(spec(1, ["c", "d"]));
    assert.deepEqual(window.document.body.children[0].children.map(b => b.lastChild.textContent), ["c", "d"]);
    window.document.body.children[0].children[1].listeners.click();
    assert.deepEqual(opened, [1]);
    window.showTabs("");
    assert.equal(window.document.body.children.length, 0);
});

test("closing filters in the app consumes the entry and Forward restores the last tab", () => {
    const { history, paint, changes } = browser();
    paint("library");
    paint("library", "filters", "0");
    paint("library", "filters", "2");
    paint("library");
    assert.deepEqual(changes.at(-1), ["library", "", "", 0]);
    paint(...changes.pop());
    history.forward();
    assert.deepEqual(changes.pop(), ["library", "filters", "2", 0]);
});
