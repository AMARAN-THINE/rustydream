package org.rustydream.app;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.Context;
import android.content.Intent;
import android.graphics.Color;
import android.graphics.Rect;
import android.graphics.drawable.GradientDrawable;
import android.net.Uri;
import android.os.Bundle;
import android.text.InputType;
import android.view.Gravity;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.view.WindowManager;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputMethodManager;
import android.widget.Button;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.TreeMap;

public final class Main extends Activity {
    private static final int DARK = 0xff14181f, LINE = 0xff2b323d, TEXT = 0xffdfe4ea, DIM = 0xff8a93a0;
    private static final int FULL = ViewGroup.LayoutParams.MATCH_PARENT, WRAP = ViewGroup.LayoutParams.WRAP_CONTENT;

    private final Map<String, Page> pages = new HashMap<>();
    private final Map<String, Popup> popups = new HashMap<>();
    private FrameLayout root, mapBox, lobby, chat;
    private LinearLayout main, side, lobbyButtons;
    private MapView map;
    private Stick stick;
    private View actions;
    private TextView status;
    private EditText line;
    private String shim;
    private boolean playing, talking;
    private float density;

    /** A window of the game's: a bar to move and close it by, and its page. */
    private final class Popup {
        LinearLayout box;
        TextView title;
        Page page;
        int w, h, bar;
        boolean placed;
    }

    @Override protected void onCreate(Bundle b) {
        super.onCreate(b);
        density = getResources().getDisplayMetrics().density;
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        root = new FrameLayout(this);
        root.setBackgroundColor(Color.BLACK);
        setContentView(root);
        root.setOnApplyWindowInsetsListener((v, in) -> {
            // Clear of the camera hole, and of the keyboard while one types.
            android.graphics.Insets c = in.getInsets(WindowInsets.Type.displayCutout() | WindowInsets.Type.ime());
            root.setPadding(c.left, c.top, c.right, c.bottom);
            return WindowInsets.CONSUMED;
        });
        try {
            shim = "window.webkit={messageHandlers:{byond:{postMessage:m=>rustyHost.post(String(m))}}};"
                + new String(asset("browser.js"), StandardCharsets.UTF_8)
                + "addEventListener('DOMContentLoaded',()=>rustyHost.post('ready:'));";
            File fonts = new File(getFilesDir(), "fonts");
            fonts.mkdirs();
            String[] names = getAssets().list("fonts");
            for (String n : names == null ? new String[0] : names)
                try (FileOutputStream out = new FileOutputStream(new File(fonts, n))) { out.write(asset("fonts/" + n)); }
        } catch (IOException e) { throw new RuntimeException(e); }
        join(getIntent().getStringExtra("server"));
    }

    private byte[] asset(String name) throws IOException {
        try (InputStream in = getAssets().open(name)) {
            ByteArrayOutputStream out = new ByteArrayOutputStream();
            byte[] b = new byte[65536];
            for (int n; (n = in.read(b)) > 0; ) out.write(b, 0, n);
            return out.toByteArray();
        }
    }

    @Override public void onWindowFocusChanged(boolean has) {
        super.onWindowFocusChanged(has);
        if (has) {
            WindowInsetsController c = getWindow().getInsetsController();
            if (c != null) {
                c.setSystemBarsBehavior(WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
                c.hide(WindowInsets.Type.systemBars());
            }
        } else if (playing) {
            if (stick != null) stick.hold(0);
            Native.say("keys-up");
        }
    }

    // ---- Joining

    private void join(String at) {
        playing = false;
        root.removeAllViews();
        pages.clear();
        popups.clear();
        String last = getPreferences(MODE_PRIVATE).getString("server", "127.0.0.1:52100");
        if (at != null) { getIntent().removeExtra("server"); start(at); return; }
        LinearLayout form = new LinearLayout(this);
        form.setOrientation(LinearLayout.VERTICAL);
        form.setPadding(px(24), px(24), px(24), px(24));
        TextView name = text("RustyDream", 26, TEXT);
        EditText server = field("server:port");
        server.setText(last);
        server.setSelection(last.length());
        Button go = button("Join", v -> start(server.getText().toString().trim()));
        server.setOnEditorActionListener((v, a, e) -> { go.performClick(); return true; });
        form.addView(name, new LinearLayout.LayoutParams(FULL, WRAP));
        form.addView(text("Server", 13, DIM), margin(new LinearLayout.LayoutParams(FULL, WRAP), 0, 18, 0, 4));
        form.addView(server, new LinearLayout.LayoutParams(FULL, px(44)));
        form.addView(go, margin(new LinearLayout.LayoutParams(FULL, px(44)), 0, 12, 0, 0));
        root.addView(form, new FrameLayout.LayoutParams(px(360), WRAP, Gravity.CENTER));
    }

    private void start(String server) {
        if (server.isEmpty()) return;
        getPreferences(MODE_PRIVATE).edit().putString("server", server).apply();
        hideKeyboard();
        build();
        playing = true;
        Native.start(Native.pack(getFilesDir().getPath(), server));
        new Thread(() -> {
            while (true) {
                byte[] b = Native.poll();
                if (b == null) continue;
                List<String> m = Native.unpack(b);
                runOnUiThread(() -> show(m));
                if (m.get(0).equals("over")) return;
            }
        }, "screen").start();
    }

    // ---- The screen

    private void build() {
        root.removeAllViews();
        pages.clear();
        popups.clear();
        main = new LinearLayout(this);
        mapBox = new FrameLayout(this);
        map = new MapView(this);
        mapBox.addView(map, new FrameLayout.LayoutParams(FULL, FULL, Gravity.CENTER));
        lobby = new FrameLayout(this);
        lobby.setVisibility(View.GONE);
        mapBox.addView(lobby, new FrameLayout.LayoutParams(FULL, FULL));
        lobbyButtons = new LinearLayout(this);
        lobbyButtons.setOrientation(LinearLayout.VERTICAL);
        stick = new Stick(this);
        mapBox.addView(stick, new FrameLayout.LayoutParams(px(132), px(132), Gravity.BOTTOM | Gravity.START));
        ((FrameLayout.LayoutParams) stick.getLayoutParams()).leftMargin = px(10);
        actions = keys();
        mapBox.addView(actions, new FrameLayout.LayoutParams(WRAP, WRAP, Gravity.BOTTOM | Gravity.END));
        ((FrameLayout.LayoutParams) actions.getLayoutParams()).setMargins(0, 0, px(8), px(10));

        side = new LinearLayout(this);
        side.setOrientation(LinearLayout.VERTICAL);
        side.setBackgroundColor(DARK);
        chat = new FrameLayout(this);
        side.addView(chat, new LinearLayout.LayoutParams(FULL, 0, 1));
        LinearLayout bar = new LinearLayout(this);
        line = field("Say");
        line.setImeOptions(EditorInfo.IME_ACTION_SEND | EditorInfo.IME_FLAG_NO_EXTRACT_UI);
        line.setOnEditorActionListener((v, a, e) -> { typed(); return true; });
        bar.addView(line, new LinearLayout.LayoutParams(0, px(38), 1));
        bar.addView(button("⋮", v -> more()), new LinearLayout.LayoutParams(px(42), px(38)));
        side.addView(bar, new LinearLayout.LayoutParams(FULL, WRAP));
        status = text("", 10, DIM);
        status.setPadding(px(6), px(1), px(6), px(2));
        status.setSingleLine();
        side.addView(status, new LinearLayout.LayoutParams(FULL, WRAP));
        main.addView(mapBox);
        main.addView(side);
        root.addView(main, new FrameLayout.LayoutParams(FULL, FULL));
        root.addOnLayoutChangeListener((v, l, t, r, b, ol, ot, or, ob) -> { if (r - l != or - ol || b - t != ob - ot) root.post(this::arrange); });
        arrange();
    }

    /** Wide: the map as large as it goes, the chat beside it. Tall: the chat below. */
    private void arrange() {
        if (main == null) return;
        int w = root.getWidth() - root.getPaddingLeft() - root.getPaddingRight(), h = root.getHeight() - root.getPaddingTop() - root.getPaddingBottom();
        if (w <= 0 || h <= 0) { root.post(this::arrange); return; }
        boolean wide = root.getWidth() > root.getHeight();
        main.setOrientation(wide ? LinearLayout.HORIZONTAL : LinearLayout.VERTICAL);
        int mw = Math.min(h * map.mapW / map.mapH, w - px(230)), mh = w * map.mapH / map.mapW;
        mapBox.setLayoutParams(wide ? new LinearLayout.LayoutParams(Math.max(mw, 1), FULL) : new LinearLayout.LayoutParams(FULL, mh));
        side.setLayoutParams(wide ? new LinearLayout.LayoutParams(0, FULL, 1) : new LinearLayout.LayoutParams(FULL, 0, 1));
        // Clear of the game's own row of hands and pockets at the bottom of the map.
        int row = Math.round((wide ? h : mh) * 2.15f * 32 / map.mapH);
        ((FrameLayout.LayoutParams) stick.getLayoutParams()).bottomMargin = row;
        ((FrameLayout.LayoutParams) actions.getLayoutParams()).bottomMargin = wide ? px(10) : row;
        stick.requestLayout();
        actions.requestLayout();
        for (Popup p : popups.values()) place(p);
    }

    /** What one does most, by the game's own keys. */
    private View keys() {
        LinearLayout all = new LinearLayout(this);
        all.setOrientation(LinearLayout.VERTICAL);
        String[][] rows = {{"Run", "SPACE", "Resist", "C"}, {"Throw", "R", "Equip", "E"}, {"Drop", "Q", "Use", "Z"}, {"Radio", ";", "Swap", "X"}};
        for (String[] r : rows) {
            LinearLayout row = new LinearLayout(this);
            for (int i = 0; i < r.length; i += 2) {
                String key = r[i + 1];
                TextView b = text(r[i], 12, TEXT);
                b.setGravity(Gravity.CENTER);
                b.setBackground(plate(0x90181d25, 0x80505a68));
                b.setOnTouchListener((v, e) -> {
                    int a = e.getActionMasked();
                    if (a == MotionEvent.ACTION_DOWN || a == MotionEvent.ACTION_UP || a == MotionEvent.ACTION_CANCEL) {
                        boolean down = a == MotionEvent.ACTION_DOWN;
                        v.setBackground(plate(down ? 0xd03a4656 : 0x90181d25, 0x80505a68));
                        Native.say("key", key, down ? "1" : "0");
                    }
                    return true;
                });
                row.addView(b, margin(new LinearLayout.LayoutParams(px(54), px(38)), 2, 2, 2, 2));
            }
            all.addView(row);
        }
        return all;
    }

    /** The line was sent: talk, or after a slash a command. */
    private void typed() {
        String t = line.getText().toString().trim();
        line.setText("");
        if (talking) { talking = false; Native.say("talk", t); }
        else if (t.startsWith("/")) Native.say("command", t.substring(1));
        else if (!t.isEmpty()) Native.say("command", "say \"" + t.replace("\\", "\\\\").replace("\"", "\\\""));
        line.setHint("Say");
        hideKeyboard();
    }

    private void more() {
        String[] what = {"Commands", "Whisper", "Emote", "Help intent", "Disarm intent", "Grab intent", "Harm intent", "Leave"};
        String[] keys = {null, null, "M", "1", "2", "3", "4", null};
        new AlertDialog.Builder(this).setItems(what, (d, i) -> {
            if (i == 0) Native.say("verbs");
            else if (i == 1) type("/whisper \"");
            else if (keys[i] != null) { Native.say("key", keys[i], "1"); Native.say("key", keys[i], "0"); }
            else Native.say("quit");
        }).show();
    }

    // ---- Messages from the game

    private void show(List<String> m) {
        String a = m.size() > 1 ? m.get(1) : "", b = m.size() > 2 ? m.get(2) : "";
        switch (m.get(0)) {
            case "reset": build(); break;
            case "over":
                join(null);
                if (!a.isEmpty()) new AlertDialog.Builder(this).setMessage(a).setPositiveButton("OK", null).show();
                break;
            case "status": status.setText(a); break;
            case "map":
                map.mapW = Integer.parseInt(a);
                map.mapH = Integer.parseInt(b);
                map.requestLayout();
                arrange();
                break;
            case "pane": pane(a); break;
            case "popup": popup(a, b, Integer.parseInt(m.get(3)), Integer.parseInt(m.get(4)), m.get(5).equals("true"), m.get(6).equals("true")); break;
            case "page": { Page p = pages.get(a); if (p != null) p.show(b); break; }
            case "js": { Page p = pages.get(a); if (p != null) p.run(b); break; }
            case "visible": { Popup p = popups.get(a); if (p != null) { p.box.setVisibility(b.equals("true") ? View.VISIBLE : View.GONE); if (b.equals("true")) p.box.bringToFront(); } break; }
            case "size": { Popup p = popups.get(a); if (p != null) { p.w = Integer.parseInt(b); p.h = Integer.parseInt(m.get(3)); place(p); } break; }
            case "title": { Popup p = popups.get(a); if (p != null) p.title.setText(b); break; }
            case "gone": gone(a); break;
            case "lobby": lobby(m); break;
            case "note": new AlertDialog.Builder(this).setMessage(a).setPositiveButton("OK", null).show(); break;
            case "url":
                new AlertDialog.Builder(this).setTitle("Open this page in your browser?").setMessage(a).setNegativeButton("Cancel", null)
                    .setPositiveButton("Open", (d, i) -> { try { startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(a)).addCategory(Intent.CATEGORY_BROWSABLE)); } catch (android.content.ActivityNotFoundException e) { /* no browser */ } }).show();
                break;
            case "type": type(a.isEmpty() ? "" : "/" + a); break;
            case "talk": type(""); talking = true; line.setHint(a); break;
            case "menu": menu(m); break;
            case "verbs": verbs(m); break;
            case "alert": alert(m); break;
            case "ask": ask(m); break;
            case "list": {
                String[] names = m.subList(4, m.size()).toArray(new String[0]);
                new AlertDialog.Builder(this).setTitle(b.isEmpty() ? m.get(3) : b).setItems(names, (d, i) -> Native.say("answer", a, names[i])).setOnCancelListener(d -> Native.say("answer", a)).show();
                break;
            }
            default: break;
        }
    }

    private void pane(String id) {
        boolean title = id.toLowerCase().endsWith("pregamebrowser"), talk = id.toLowerCase().endsWith("browseroutput");
        Page p = new Page(this, id, shim, title ? 1.6f * density / 2.6f : density * 0.82f);
        pages.put(id, p);
        FrameLayout.LayoutParams all = new FrameLayout.LayoutParams(FULL, FULL);
        if (title) {
            lobby.removeAllViews();
            lobby.addView(p, all);
            lobby.addView(lobbyButtons, new FrameLayout.LayoutParams(px(340), WRAP, Gravity.CENTER_HORIZONTAL | Gravity.BOTTOM));
        } else if (talk) chat.addView(p, all);
        else { p.setVisibility(View.INVISIBLE); root.addView(p, 0, new FrameLayout.LayoutParams(1, 1)); }
    }

    private void popup(String id, String title, int w, int h, boolean seen, boolean bare) {
        Popup p = new Popup();
        p.w = w;
        p.h = h;
        p.box = new LinearLayout(this);
        p.box.setOrientation(LinearLayout.VERTICAL);
        p.box.setBackground(plate(DARK, 0xff48525f));
        p.box.setPadding(px(1), px(1), px(1), px(1));
        p.box.setElevation(px(6));
        LinearLayout bar = new LinearLayout(this);
        p.title = text(title, 13, TEXT);
        p.title.setSingleLine();
        p.title.setGravity(Gravity.CENTER_VERTICAL);
        p.title.setPadding(px(10), 0, 0, 0);
        bar.addView(p.title, new LinearLayout.LayoutParams(0, px(34), 1));
        TextView x = text("✕", 16, TEXT);
        x.setGravity(Gravity.CENTER);
        x.setOnClickListener(v -> Native.say("closed", id));
        bar.addView(x, new LinearLayout.LayoutParams(px(44), px(34)));
        float[] at = new float[2];
        View.OnTouchListener drag = (v, e) -> {
            if (e.getActionMasked() == MotionEvent.ACTION_DOWN) { at[0] = e.getRawX() - p.box.getX(); at[1] = e.getRawY() - p.box.getY(); p.box.bringToFront(); }
            else if (e.getActionMasked() == MotionEvent.ACTION_MOVE) {
                p.box.setX(Math.max(px(60) - p.box.getWidth(), Math.min(root.getWidth() - px(60), e.getRawX() - at[0])));
                p.box.setY(Math.max(0, Math.min(root.getHeight() - px(34), e.getRawY() - at[1])));
            }
            return true;
        };
        p.page = new Page(this, id, shim, scale(w));
        p.bar = bare ? px(34) : 0;
        FrameLayout in = new FrameLayout(this);
        in.addView(p.page, new FrameLayout.LayoutParams(FULL, FULL));
        if (bare) {
            p.title.setOnTouchListener(drag);
            p.box.addView(bar);
        } else {
            // The page has drawn its own bar (tgui, 32 high, with the button to close on the right): that moves the window.
            View grip = new View(this);
            grip.setOnTouchListener(drag);
            FrameLayout.LayoutParams l = new FrameLayout.LayoutParams(FULL, Math.round(32 * scale(w)));
            l.setMargins(0, 0, Math.round(46 * scale(w)), 0);
            in.addView(grip, l);
        }
        p.box.addView(in, new LinearLayout.LayoutParams(FULL, 0, 1));
        p.box.setVisibility(seen ? View.VISIBLE : View.GONE);
        pages.put(id, p.page);
        popups.put(id, p);
        root.addView(p.box);
        place(p);
    }

    /** How large a page's pixel is: the whole width if it fits, but letters stay readable, and the page scrolls. */
    private float scale(int w) { return Math.max(Math.min((root.getWidth() - px(8)) / (float) w, density), density * 0.62f); }

    private void place(Popup p) {
        float s = scale(p.w);
        int w = Math.min(Math.round(p.w * s) + px(2), root.getWidth()), h = Math.min(Math.round(p.h * s) + p.bar + px(2), root.getHeight() - root.getPaddingTop() - root.getPaddingBottom());
        FrameLayout.LayoutParams l = new FrameLayout.LayoutParams(w, h, Gravity.TOP | Gravity.START);
        p.box.setLayoutParams(l);
        if (!p.placed) {
            p.placed = true;
            p.box.setX(Math.max(0, (root.getWidth() - w) / 4f));
        }
    }

    private void gone(String id) {
        Page p = pages.remove(id);
        Popup w = popups.remove(id);
        if (w != null) root.removeView(w.box);
        if (p != null) {
            if (p.getParent() != null) ((ViewGroup) p.getParent()).removeView(p);
            p.destroy();
        }
    }

    private void lobby(List<String> m) {
        boolean on = m.get(1).equals("1");
        lobby.setVisibility(on ? View.VISIBLE : View.GONE);
        // A surface lies behind everything: hidden, it would still be drawn for nothing.
        stick.setVisibility(on ? View.GONE : View.VISIBLE);
        actions.setVisibility(on ? View.GONE : View.VISIBLE);
        lobbyButtons.removeAllViews();
        LinearLayout row = null;
        for (int i = 2; i + 2 < m.size(); i += 3) {
            if (row == null || row.getChildCount() == 2) lobbyButtons.addView(row = new LinearLayout(this));
            String id = m.get(i);
            Button b = button(m.get(i + 1), v -> Native.say("button", id));
            b.setEnabled(m.get(i + 2).equals("1"));
            b.setAlpha(b.isEnabled() ? 1 : 0.5f);
            row.addView(b, margin(new LinearLayout.LayoutParams(0, px(38), 1), 3, 0, 3, 6));
        }
    }

    /** What is on the tile, each thing with what one can do with it. */
    private void menu(List<String> m) {
        if (m.size() < 3) return;
        LinearLayout all = new LinearLayout(this);
        all.setOrientation(LinearLayout.VERTICAL);
        ScrollView scroll = new ScrollView(this);
        scroll.addView(all);
        AlertDialog d = new AlertDialog.Builder(this).setView(scroll).create();
        int thing = -1, verb = 0;
        LinearLayout verbs = null;
        for (int i = 1; i + 1 < m.size(); i += 2) {
            if (m.get(i).equals("thing")) {
                int n = ++thing;
                verb = 0;
                LinearLayout row = new LinearLayout(this);
                TextView name = text(m.get(i + 1), 16, TEXT);
                name.setGravity(Gravity.CENTER_VERTICAL);
                name.setPadding(px(18), 0, px(8), 0);
                name.setOnClickListener(v -> { Native.say("menu", "" + n, ""); d.dismiss(); });
                row.addView(name, new LinearLayout.LayoutParams(0, px(46), 1));
                LinearLayout own = verbs = new LinearLayout(this);
                own.setOrientation(LinearLayout.VERTICAL);
                own.setVisibility(View.GONE);
                boolean has = i + 2 < m.size() && m.get(i + 2).equals("verb");
                TextView open = text(has ? "▾" : "", 18, DIM);
                open.setGravity(Gravity.CENTER);
                if (has) open.setOnClickListener(v -> own.setVisibility(own.getVisibility() == View.GONE ? View.VISIBLE : View.GONE));
                row.addView(open, new LinearLayout.LayoutParams(px(56), px(46)));
                all.addView(row);
                all.addView(own);
            } else {
                int n = thing, k = verb++;
                TextView t = text(m.get(i + 1), 14, 0xffb8c4d2);
                t.setGravity(Gravity.CENTER_VERTICAL);
                t.setPadding(px(36), 0, 0, 0);
                t.setOnClickListener(v -> { Native.say("menu", "" + n, "" + k); d.dismiss(); });
                verbs.addView(t, new LinearLayout.LayoutParams(FULL, px(40)));
            }
        }
        d.show();
    }

    private void verbs(List<String> m) {
        Map<String, List<String>> by = new TreeMap<>();
        for (int i = 1; i + 1 < m.size(); i += 2) by.computeIfAbsent(m.get(i), k -> new ArrayList<>()).add(m.get(i + 1));
        String[] groups = by.keySet().toArray(new String[0]);
        new AlertDialog.Builder(this).setItems(groups, (d, i) -> {
            String[] names = by.get(groups[i]).toArray(new String[0]);
            new AlertDialog.Builder(this).setTitle(groups[i]).setItems(names, (e, k) -> Native.say("command", names[k].replace(' ', '-'))).show();
        }).show();
    }

    private void alert(List<String> m) {
        String id = m.get(1), last = m.get(m.size() - 1);
        AlertDialog.Builder b = new AlertDialog.Builder(this).setTitle(m.get(2)).setMessage(m.get(3)).setOnCancelListener(d -> Native.say("alert", id, last));
        for (int i = 4; i < m.size() && i < 7; i++) {
            String n = m.get(i);
            android.content.DialogInterface.OnClickListener go = (d, w) -> Native.say("alert", id, n);
            if (i == 4) b.setPositiveButton(n, go); else if (i == 5) b.setNegativeButton(n, go); else b.setNeutralButton(n, go);
        }
        b.show();
    }

    private void ask(List<String> m) {
        String id = m.get(1), kind = m.get(2);
        EditText e = field("");
        e.setText(m.get(5));
        e.setSelection(e.length());
        if (kind.equals("number")) e.setInputType(InputType.TYPE_CLASS_NUMBER | InputType.TYPE_NUMBER_FLAG_DECIMAL | InputType.TYPE_NUMBER_FLAG_SIGNED);
        else if (kind.equals("password")) e.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD);
        else if (kind.equals("message")) { e.setSingleLine(false); e.setMinLines(4); }
        new AlertDialog.Builder(this).setTitle(m.get(3)).setMessage(m.get(4)).setView(e).setOnCancelListener(d -> Native.say("answer", id))
            .setNegativeButton("Cancel", (d, i) -> Native.say("answer", id)).setPositiveButton("OK", (d, i) -> Native.say("answer", id, e.getText().toString())).show();
    }

    @Override public void onBackPressed() {
        Popup top = null;
        for (Popup p : popups.values()) if (p.box.getVisibility() == View.VISIBLE && (top == null || root.indexOfChild(p.box) > root.indexOfChild(top.box))) top = p;
        if (top != null) Native.say("closed", top.page.id);
        else if (talking) typed();
        else if (playing) more();
        else super.onBackPressed();
    }

    // ---- Small things

    private int px(float dp) { return Math.round(dp * density); }

    private static LinearLayout.LayoutParams margins(LinearLayout.LayoutParams l, int a, int b, int c, int d) { l.setMargins(a, b, c, d); return l; }
    private LinearLayout.LayoutParams margin(LinearLayout.LayoutParams l, int a, int b, int c, int d) { return margins(l, px(a), px(b), px(c), px(d)); }

    private GradientDrawable plate(int fill, int edge) {
        GradientDrawable g = new GradientDrawable();
        g.setColor(fill);
        g.setCornerRadius(px(4));
        g.setStroke(Math.max(1, px(0.7f)), edge);
        return g;
    }

    private TextView text(String s, int size, int color) {
        TextView t = new TextView(this);
        t.setText(s);
        t.setTextSize(size);
        t.setTextColor(color);
        return t;
    }

    private EditText field(String hint) {
        EditText e = new EditText(this);
        e.setHint(hint);
        e.setTextSize(15);
        e.setTextColor(TEXT);
        e.setHintTextColor(DIM);
        e.setSingleLine();
        e.setPadding(px(10), 0, px(10), 0);
        e.setBackground(plate(0xff0f1217, LINE));
        return e;
    }

    private Button button(String s, View.OnClickListener go) {
        Button b = new Button(this);
        b.setText(s);
        b.setAllCaps(false);
        b.setTextColor(TEXT);
        b.setTextSize(15);
        b.setPadding(0, 0, 0, 0);
        b.setStateListAnimator(null);
        b.setBackground(plate(0xe01c222b, 0xff4b5665));
        b.setOnClickListener(go);
        return b;
    }

    private void type(String start) {
        line.setText(start);
        line.setSelection(start.length());
        line.requestFocus();
        ((InputMethodManager) getSystemService(Context.INPUT_METHOD_SERVICE)).showSoftInput(line, 0);
    }

    private void hideKeyboard() {
        ((InputMethodManager) getSystemService(Context.INPUT_METHOD_SERVICE)).hideSoftInputFromWindow(root.getWindowToken(), 0);
        root.requestFocus();
    }
}
