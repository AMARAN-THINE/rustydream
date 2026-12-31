package org.rustydream.app;

import android.annotation.SuppressLint;
import android.content.Context;
import android.webkit.JavascriptInterface;
import android.webkit.PermissionRequest;
import android.webkit.WebChromeClient;
import android.webkit.WebResourceRequest;
import android.webkit.WebResourceResponse;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import java.io.ByteArrayInputStream;
import java.nio.charset.StandardCharsets;
import java.util.HashMap;
import java.util.Map;

/**
 * One page of the server's. Nobody vouches for those: a page gets the game's own files (from Rust), and from the network
 * only what is https. No downloads, no phone functions; links go to Rust, which asks the player.
 */
@SuppressLint({"SetJavaScriptEnabled", "ViewConstructor"})
final class Page extends WebView {
    static final String HOME = "https://127.0.0.1/";
    final String id;
    private final String shim;
    private final float scale;
    private volatile boolean loading;

    Page(Context c, String id, String shim, float scale) {
        super(c);
        this.id = id;
        this.shim = shim;
        this.scale = scale / c.getResources().getDisplayMetrics().density;
        setBackgroundColor(0xff212121);
        WebSettings s = getSettings();
        s.setJavaScriptEnabled(true);
        s.setDomStorageEnabled(true);
        s.setAllowFileAccess(false);
        s.setAllowContentAccess(false);
        s.setGeolocationEnabled(false);
        s.setMediaPlaybackRequiresUserGesture(false);
        s.setMixedContentMode(WebSettings.MIXED_CONTENT_NEVER_ALLOW);
        s.setBuiltInZoomControls(true);
        s.setDisplayZoomControls(false);
        s.setTextZoom(100);
        s.setUseWideViewPort(true);
        addJavascriptInterface(new Object() {
            @JavascriptInterface public void post(String m) {
                if (m.equals("ready:")) { if (!loading) Native.say("ready", id); }
                else if (m.startsWith("error:")) Native.say("error", id, m);
                else Native.say("link", id, m);
            }
        }, "rustyHost");
        setWebChromeClient(new WebChromeClient() {
            @Override public void onPermissionRequest(PermissionRequest r) { r.deny(); }
        });
        setDownloadListener((u, a, d, m, l) -> { });
        setWebViewClient(new WebViewClient() {
            @Override public WebResourceResponse shouldInterceptRequest(WebView v, WebResourceRequest r) {
                String url = r.getUrl().toString();
                if (url.startsWith(HOME)) {
                    byte[] b = Native.file(Native.pack(id, url));
                    if (b == null) return answer(404, "text/plain", new byte[0], 0);
                    int z = 0;
                    while (b[z] != 0) z++;
                    return answer(200, new String(b, 0, z, StandardCharsets.US_ASCII), b, z + 1);
                }
                return url.startsWith("https:") || url.startsWith("data:") || url.startsWith("blob:") ? null : answer(403, "text/plain", new byte[0], 0);
            }
            @Override public boolean shouldOverrideUrlLoading(WebView v, WebResourceRequest r) {
                String url = r.getUrl().toString();
                if (url.startsWith("about:") || !r.isForMainFrame() && url.startsWith("https:")) return false;
                Native.say("link", id, url);
                return true;
            }
        });
    }

    private static WebResourceResponse answer(int code, String type, byte[] b, int from) {
        String[] t = type.split("; charset=");
        Map<String, String> h = new HashMap<>();
        h.put("Access-Control-Allow-Origin", "*");
        return new WebResourceResponse(t[0], t.length > 1 ? t[1] : null, code, code == 200 ? "OK" : "No", h, new ByteArrayInputStream(b, from, b.length - from));
    }

    /** Our part goes first in the page, but behind its doctype: before that it would change how the page is laid out. */
    void show(String html) {
        String head = "<meta name=viewport content='" + viewport(getWidth()) + "'><script>" + shim + "</script>";
        int at = 0;
        String start = html.substring(0, Math.min(html.length(), 300)).toLowerCase();
        int d = start.indexOf("<!doctype");
        if (d >= 0) at = html.indexOf('>', d) + 1;
        loadDataWithBaseURL(HOME, html.substring(0, at) + head + html.substring(at), "text/html", "utf-8", null);
    }

    /** How wide a page is laid out, and the size of its pixels. Said anew when its place changes: by itself it stays as wide as it once was. */
    private String viewport(int w) {
        String s = ",initial-scale=" + scale + ",minimum-scale=" + scale + ",maximum-scale=5";
        return "width=" + (w > 0 ? (int) (w / (scale * getResources().getDisplayMetrics().density)) : "device-width") + s;
    }

    void run(String js) { evaluateJavascript(js, null); }

    @Override protected void onSizeChanged(int w, int h, int ow, int oh) {
        super.onSizeChanged(w, h, ow, oh);
        float s = scale * getResources().getDisplayMetrics().density;
        if (w > 0 && ow > 0 && w != ow) run("{let m=document.querySelector('meta[name=viewport]');if(m)m.content='" + viewport(w) + "'}");
        Native.say("size", id, String.valueOf(Math.round(w / s)), String.valueOf(Math.round(h / s)));
    }
}
