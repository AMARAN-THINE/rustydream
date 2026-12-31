// The page's side of the client: `BYOND`, ref: {skin}/control/browser/BYOND.
(() => {
    const go = url => webkit.messageHandlers.byond.postMessage(String(url));
    for (const t of ['error', 'unhandledrejection'])
        addEventListener(t, e => go('error: ' + (e.message || e.reason) + ' ' + (e.filename || '') + ':' + (e.lineno || '')));
    // A page may set `location` twice in a row, as Goonstation's
    // interfaceSizeHelper.js does (winset, then Topic). WebKit follows only the
    // last one, and forgets `onload` too; so catch each before it starts.
    window.navigation && navigation.addEventListener('navigate', e => {
        if (!/^(byond:|byondrsc:\/\/127\.0\.0\.1\/(winset|winget)?\?)/i.test(e.destination.url) || !e.cancelable) return;
        e.preventDefault();
        go(e.destination.url);
    });
    // Sizes in the skin are pixels of BYOND's, ours are those of GTK: to a page, one and the same.
    Object.defineProperty(window, 'devicePixelRatio', { get: () => 1, configurable: true });
    const kebab = s => s.replace(/[A-Z]/g, c => '-' + c.toLowerCase());
    const query = o => Object.entries(o || {}).map(([k, v]) => encodeURIComponent(k) + '=' + encodeURIComponent(v === null ? '' : v)).join('&');
    // tgui sends by this if it is there, and else needs a Chrome user agent
    // (goonstation/browserassets/src/tgui/setup/helpers.min.js).
    window.cef_to_byond = go;
    let calls = 0;
    const B = {
        winset(id, params) {
            if (id !== null && typeof id === 'object') [id, params] = [null, id];
            const p = {};
            for (const k in params) p[kebab(k)] = params[k];
            go('byond://winset?id=' + encodeURIComponent(id || '') + '&' + query(p));
        },
        winget(id, props) {
            const cb = 'c' + calls++;
            return new Promise(done => {
                B.callbacks[cb] = r => { delete B.callbacks[cb]; done(r); };
                const list = [].concat(props).map(kebab).join(',');
                go('byond://winget?callback=BYOND.callbacks.' + cb + '&id=' + encodeURIComponent(id || '') + '&property=' + encodeURIComponent(list));
            });
        },
        command(c) { go('byond://winset?command=' + encodeURIComponent(c)); },
        topic(params) { go('byond://?' + query(params)); },
        callbacks: {},
    };
    window.BYOND = B;
    for (const t of [document, window]) t.dispatchEvent(new CustomEvent('byond-ready'));
})();
