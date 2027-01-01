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

// A page with content of its own shows that while it loads.
const loading = element('div', '', { class: 'flui-loading', role: 'progressbar', 'aria-label': 'Loading' });
if (!document.body.querySelector(':scope > :not(script, link, style, noscript, template)')) {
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
        document.body.append(failed);
    });
}, { once: true });

function reasonOf(error) {
    if (typeof WebAssembly === 'undefined') return 'browser';
    if (error instanceof WebAssembly.CompileError || error instanceof WebAssembly.LinkError) return 'browser';
    // A trap of the application's code; `main` may also throw what is no error.
    if (error instanceof WebAssembly.RuntimeError || !(error instanceof Error)) return 'crash';
    // What `import()`, `fetch` and the module itself fail with when a file does
    // not arrive.
    return 'load';
}

try {
    const { default: start } = await import('./app.js');
    await start();
} catch (error) {
    console.error(error);
    dispatchEvent(new CustomEvent('flui-start-failed', {
        cancelable: true,
        detail: { reason: reasonOf(error), error },
    }));
}
