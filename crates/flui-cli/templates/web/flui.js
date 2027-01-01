// Written by `flui build`: starts the application, shows that the page is
// loading until its first frame, and says so when it cannot start.
//
// Two events on `window` tell the page's own scripts the same:
// - `flui-first-frame`: the application has drawn. A page that shows
//   something of its own while it loads takes it away here.
// - `flui-start-failed`: it cannot start. `event.detail` is
//   `{ reason, error }`, the reason one of `load` (a file of the application
//   did not arrive), `browser` (the browser cannot run it: no WebAssembly, no
//   WebGPU and no WebGL 2) and `crash`. `event.preventDefault()` leaves what
//   the person sees to the page.

const MESSAGES = {
    load: ['This page did not load.', 'Check your connection and try again.'],
    browser: [
        'This browser cannot show this page.',
        'Update it, or turn on graphics acceleration in its settings.',
    ],
    crash: ['This page stopped while it was starting.', 'Try again in a moment.'],
};

function element(tag, text, attributes = {}) {
    const made = document.createElement(tag);
    made.textContent = text;
    for (const [name, value] of Object.entries(attributes)) made.setAttribute(name, value);
    return made;
}

// A page with content of its own shows that while it loads. The canvas the
// application draws into shows nothing yet.
const loading = element('div', '', { class: 'flui-loading', role: 'progressbar', 'aria-label': 'Loading' });
if (!document.body.querySelector(':scope > :not(script, link, style, noscript, template, #flui-canvas)')) {
    document.body.append(loading);
}
addEventListener('flui-first-frame', () => loading.remove(), { once: true });

addEventListener('flui-start-failed', (event) => {
    loading.remove();
    // After every other listener, one of which may take it over.
    queueMicrotask(() => {
        if (event.defaultPrevented) return;
        const [what, next] = MESSAGES[event.detail?.reason] ?? MESSAGES.crash;
        const failed = element('div', '', { class: 'flui-failed', role: 'alert' });
        const again = element('button', 'Try again', { type: 'button' });
        again.addEventListener('click', () => location.reload());
        failed.append(element('p', what), element('p', next), again);
        // Over the application's own root, in a page without `flui.css` too.
        Object.assign(failed.style, { position: 'fixed', inset: '0', zIndex: '1' });
        document.body.append(failed);
        // An error the application outlived.
        addEventListener('flui-first-frame', () => failed.remove(), { once: true });
    });
}, { once: true });

// The application starts once, and is out of this script's hands from its first
// frame or from its own word that it cannot start.
let starting = true;
addEventListener('flui-first-frame', () => { starting = false; }, { once: true });
addEventListener('flui-start-failed', () => { starting = false; }, { once: true });

function fail(reason, error) {
    if (!starting) return;
    dispatchEvent(new CustomEvent('flui-start-failed', { cancelable: true, detail: { reason, error } }));
}

// The first frame is drawn in a task of its own, after `main` has returned: what
// ends the application there reaches the page as an error nobody caught. A stack
// that overflows and an import that throws are no `RuntimeError`, so an error is
// the application's by the files it passed through.
const OURS = new URL('.', import.meta.url).href;
function uncaught(error) {
    const trap = typeof WebAssembly !== 'undefined' && error instanceof WebAssembly.RuntimeError;
    if (trap || error?.stack?.includes(OURS) || error?.stack?.includes('wasm:')) fail('crash', error);
}
addEventListener('error', (event) => uncaught(event.error));
addEventListener('unhandledrejection', (event) => uncaught(event.reason));

// The compiled application, fetched under the address the page preloads.
async function compiled() {
    const response = await fetch(new URL('app_bg.wasm', import.meta.url));
    const type = response.headers.get('Content-Type') ?? '';
    // A server may answer a missing file with its home page.
    if (!response.ok || type.startsWith('text/html')) {
        throw new Error(`${response.url}: ${response.status} ${type}`);
    }
    // Streaming takes the type alone, with no parameter.
    return type.toLowerCase() === 'application/wasm'
        ? WebAssembly.compileStreaming(response)
        : WebAssembly.compile(await response.arrayBuffer());
}

async function start() {
    if (typeof WebAssembly === 'undefined') throw { reason: 'browser', error: new Error('no WebAssembly') };
    const [{ default: run }, module] = await Promise.all([import('./app.js'), compiled()]).catch((error) => {
        throw { reason: error instanceof WebAssembly.CompileError ? 'browser' : 'load', error };
    });
    await run({ module_or_path: module }).catch((error) => {
        throw { reason: error instanceof WebAssembly.LinkError ? 'browser' : 'crash', error };
    });
}

start().catch(({ reason, error }) => {
    console.error(error);
    fail(reason, error);
});
