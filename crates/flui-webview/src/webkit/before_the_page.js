// What WebKit has a switch for on its newest systems alone, or none.

// In a block, whose names are no names of the page's.
{
    const answers = (owner, name, value) => {
        if (owner && name in owner.prototype) {
            Object.defineProperty(owner.prototype, name, { value, writable: false, configurable: false });
        }
    };
    // Where the device is, nobody is asked, as the application would be.
    for (const name of ['getCurrentPosition', 'watchPosition']) {
        answers(window.Geolocation, name, (_there, failed) => {
            const refused = { code: 1, message: '', PERMISSION_DENIED: 1 };
            if (failed) queueMicrotask(() => failed(refused));
            return 0;
        });
    }
    // The system would ask the user over the application.
    const refuse = () => Promise.reject(new DOMException('', 'NotAllowedError'));
    answers(window.Document, 'requestStorageAccess', refuse);
    answers(window.Document, 'requestStorageAccessFor', refuse);
    answers(window.MediaDevices, 'getDisplayMedia', refuse);
}
// A file dropped on the page is not read by it, and does not take its place.
for (const name of ['dragenter', 'dragover', 'drop']) {
    addEventListener(name, (over) => {
        if (!over.dataTransfer?.types.includes('Files')) return;
        over.dataTransfer.dropEffect = 'none';
        over.preventDefault();
        over.stopImmediatePropagation();
    }, true);
}
// A finger held on a link or a picture brings no menu, which would open it elsewhere, save and share
// it. A rule for each element stands against the page's own; older systems have the inherited one.
document.documentElement?.style?.setProperty('-webkit-touch-callout', 'none', 'important');
if (document.adoptedStyleSheets && CSSStyleSheet.prototype.replaceSync) {
    const none = new CSSStyleSheet();
    none.replaceSync('* { -webkit-touch-callout: none !important }');
    document.adoptedStyleSheets = [...document.adoptedStyleSheets, none];
}
