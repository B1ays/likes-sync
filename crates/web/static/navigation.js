// The canvas stays viewport-sized. The document supplies the native scroll
// range, including the space occupied by GPUI's fixed header and navigation.
const root = document.documentElement;
const positions = new Map();
let current;
let restoring = false;
let closing = false;
let range = 0;
let lastY = 0;
// Parts of the library that GPUI scrolls itself: the tags, the chosen file and the text
// of its picture inside that panel.
let areas = [];

window.libraryAreas = numbers => {
    areas = [];
    for (let i = 0; i < numbers.length; i += 6) {
        const [x, y, width, height, offset, max] = numbers.subarray(i, i + 6);
        if (max > 0) areas.push({ x, y, width, height, offset, max });
    }
};

// Pictures like a given one are shown in the library, as a page after it.
const isSimilar = page => page.startsWith("similar-");

function areasUnder({ clientX: x, clientY: y }) {
    if (!current || current.layer || !(current.page === "library" || isSimilar(current.page))) return [];
    return areas.filter(a => x >= a.x && x < a.x + a.width && y >= a.y && y < a.y + a.height);
}

function entry(page, layer, value, y, parent) {
    return { likesSync: 1, key: crypto.getRandomValues(new Uint32Array(2)).join("-"), page, layer, value, y, parent };
}

// The phone's tabs. A phone slides its address bar away smoothly but tells the page
// its new height only at the end, so tabs drawn on the canvas would lag behind.
// The browser itself moves an element fixed to the bottom.
let openTab;
let tabs;

window.showTabs = spec => {
    if (!spec) {
        root.classList.toggle("tabs-tall", false);
        tabs?.remove();
        tabs = undefined;
        return;
    }
    const { label, height, horizontal, labelSize, background, border, color, active, items } = JSON.parse(spec);
    if (!tabs) {
        tabs = document.createElement("nav");
        tabs.id = "tabs";
        // GPUI reads keys from its own field: a tap here must not take the focus.
        tabs.addEventListener("mousedown", event => event.preventDefault());
        items.forEach((item, i) => {
            const button = document.createElement("button");
            button.type = "button";
            const icon = document.createElement("i");
            icon.style.setProperty("--icon", `url("${item.icon}")`);
            button.append(icon, item.label);
            button.addEventListener("click", () => openTab(i));
            tabs.append(button);
        });
        document.body.append(tabs);
    }
    root.classList.toggle("tabs-tall", !horizontal);
    tabs.className = horizontal ? "horizontal" : "";
    Object.assign(tabs.style, { height: height + "px", fontSize: labelSize + "px", background, borderColor: border });
    tabs.setAttribute("aria-label", label);
    items.forEach((item, i) => {
        const button = tabs.children[i];
        button.lastChild.textContent = item.label;
        button.style.color = item.current ? active : color;
        if (item.current) button.setAttribute("aria-current", "page");
        else button.removeAttribute("aria-current");
    });
};

window.installNavigation = (change, open) => {
    openTab = open;
    // GPUI keeps its IME textarea focused even outside text fields. Android
    // Chrome pins its toolbars while the focused element is editable, even
    // with inputmode=none. Keep focus for shortcuts and follow GPUI's IME mode.
    const ime = document.querySelector("body > textarea[inputmode]");
    if (ime) {
        const syncEditable = () => { ime.readOnly = ime.inputMode === "none"; };
        syncEditable();
        ime.addEventListener("focus", syncEditable);
        new MutationObserver(syncEditable).observe(ime, { attributeFilter: ["inputmode"] });
    }
    history.scrollRestoration = "manual";
    function restore(state) {
        current = state;
        closing = false;
        restoring = true;
        change(state.page, state.layer, state.value, positions.get(state.key) ?? state.y);
    }
    window.addEventListener("popstate", event => {
        if (event.state?.likesSync === 1) restore(event.state);
    });
    if (history.state?.likesSync === 1) {
        const state = history.state;
        queueMicrotask(() => restore(state));
        current = state;
        closing = true;
    }
    window.addEventListener("scroll", () => {
        if (!current || current.layer || closing || restoring) return;
        const y = Math.max(0, Math.min(scrollY, range));
        if (Math.abs(y - lastY) < 0.5) return;
        lastY = y;
        positions.set(current.key, y);
        change("", "", "", y);
    }, { passive: true });

    // Let GPUI scroll such a part until it reaches its edge.
    // The rest of the canvas uses native document scrolling.
    window.addEventListener("wheel", event => {
        if (current?.layer || !(event.target instanceof HTMLCanvasElement)) return;
        const moves = area => event.deltaY < 0 ? area.offset > 0 : area.offset < area.max;
        if (areasUnder(event).some(moves)) return;
        event.stopPropagation();
    }, { capture: true, passive: true });

    // A wide touchscreen scrolls the same parts. Keep the document's
    // pan-y gesture everywhere else, including the compact library.
    const keepTouch = event => event.preventDefault();
    window.addEventListener("touchstart", event => {
        window.removeEventListener("touchmove", keepTouch);
        if (event.touches.length === 1 && areasUnder(event.touches[0]).length) {
            window.addEventListener("touchmove", keepTouch, { passive: false });
        }
    }, { passive: true });
};

window.navigationFrame = (page, layer, value, y, max) => {
    if (closing) return;
    if (!current) {
        current = entry(page, layer, value, y, null);
        history.replaceState(current, "");
    } else if (restoring || (page === current.page && layer === current.layer)) {
        // Swiping and switching filter tabs update the same history entry.
        if (page !== current.page || layer !== current.layer || value !== current.value) {
            current = { ...current, page, layer, value };
            history.replaceState(current, "");
        }
    } else if (current.parent === page + "/" + layer) {
        // Consume the same entry for the in-app close button and browser Back.
        closing = true;
        history.back();
        return;
    } else {
        current.y = lastY;
        history.replaceState(current, "");
        const parent = layer || isSimilar(page) || (current.page === "accounts" && !["overview", "library", "storage", "settings"].includes(page))
            ? current.page + "/" + current.layer : null;
        current = entry(page, layer, value, y, parent);
        history.pushState(current, "");
    }
    restoring = false;
    root.classList.toggle("overlay", !!layer);
    if (range !== max) {
        range = max;
        root.style.setProperty("--scroll-range", Math.ceil(max) + "px");
    }
    // Only write back for app-initiated changes (navigation, keyboard, layout).
    // Writing on every paint would interrupt the browser's inertial scrolling.
    if (Math.abs(lastY - y) >= 0.5) window.scrollTo(0, y);
    lastY = y;
    positions.set(current.key, y);
};
