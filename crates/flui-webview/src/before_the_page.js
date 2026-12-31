// Runs in every frame of a page before a script of it, for what no engine has a switch for. In a
// block, whose names are no names of the page's; and what it calls later is kept from the page,
// which may put its own in the place of any of it.
{
    const { apply } = Reflect;
    const { getAttribute, setAttribute } = Element.prototype;
    const { toLowerCase } = String.prototype;
    const { querySelector } = Document.prototype;
    const lower = (text) => apply(toLowerCase, `${text}`, []);
    const answers = (owner, name, value) => {
        if (owner && name in owner) {
            Object.defineProperty(owner, name, { value, writable: false, configurable: false });
        }
    };

    // The page does not print.
    answers(window, 'print', () => {});
    const { execCommand } = Document.prototype;
    answers(Document.prototype, 'execCommand', function (command, ...rest) {
        const asked = `${command}`;
        return lower(asked) !== 'print' && apply(execCommand, this, [asked, ...rest]);
    });

    // The system's own windows for files, but for those of a file field.
    const refusal = DOMException;
    const refuse = async () => { throw new refusal('', 'NotAllowedError'); };
    for (const name of ['showSaveFilePicker', 'showOpenFilePicker', 'showDirectoryPicker']) {
        answers(window, name, refuse);
    }

    // No engine says what was typed into a form that asks for a window: it is sent to the page's
    // own place.
    const isAFrame = (name) => {
        for (let at = window; ; at = at.parent) {
            try {
                if (at.name === name) return true;
                const named = at[name];
                for (let of = 0; of < at.length; of++) if (at[of] === named) return true;
            } catch {
                // Of another origin, and no frame of that name in it.
            }
            if (at === at.parent) return false;
        }
    };
    const staysHere = (form, by) => {
        const said = (element, name) => element && apply(getAttribute, element, [name]);
        const target = said(by, 'formtarget') ?? said(form, 'target')
            ?? said(apply(querySelector, document, ['base[target]']), 'target') ?? '';
        const word = lower(target);
        const stays = ['', '_self', '_parent', '_top'];
        for (let at = 0; at < stays.length; at++) if (stays[at] === word) return;
        if (word[0] !== '_' && isAFrame(target)) return;
        apply(setAttribute, form, ['target', '_top']);
        if (said(by, 'formtarget') != null) apply(setAttribute, by, ['formtarget', '_top']);
    };
    // Before the page hears of it, which may stop it there, and after, when it may have named
    // another window.
    const { addEventListener: hear, removeEventListener: forget } = EventTarget.prototype;
    const last = (sent) => staysHere(sent.target, sent.submitter);
    const first = (sent) => {
        last(sent);
        apply(forget, sent.currentTarget, ['submit', last]);
        apply(hear, sent.currentTarget, ['submit', last]);
    };
    apply(hear, window, ['submit', first, true]);
    // What is sent in a shadow root is heard in it alone.
    const { attachShadow } = Element.prototype;
    answers(Element.prototype, 'attachShadow', function (...how) {
        const root = apply(attachShadow, this, how);
        apply(hear, root, ['submit', first, true]);
        return root;
    });
    const { submit } = HTMLFormElement.prototype;
    answers(HTMLFormElement.prototype, 'submit', function () {
        staysHere(this);
        return apply(submit, this, []);
    });
}
