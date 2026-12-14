// SPDX-License-Identifier: GPL-3.0-or-later
package com.eqq.eqcall;

import android.animation.ValueAnimator;
import android.app.Activity;
import android.content.SharedPreferences;
import android.content.res.ColorStateList;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.Typeface;
import android.graphics.drawable.AnimationDrawable;
import android.graphics.drawable.BitmapDrawable;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.RippleDrawable;
import android.os.Bundle;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowInsets;
import android.widget.Button;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import java.io.BufferedReader;
import java.io.IOException;
import java.io.InputStreamReader;
import java.net.Socket;
import java.nio.charset.StandardCharsets;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

/** Shows what the party is doing and presses the PC's controls. No sound passes here. */
public class Main extends Activity {
    private static final int PANEL = 0xFF171B22, RAISED = 0xFF222833, INK = 0xFFF4F6F8, SOFT = 0xFFA7B0BD,
            LIME = 0xFFB7F34A, CYAN = 0xFF4AD8F3, AMBER = 0xFFFFB443, RED = 0xFFFF8A8F, GROUND = 0xFF0E1116;

    private final ExecutorService sender = Executors.newSingleThreadExecutor();
    private volatile Thread link;
    private volatile Socket socket;

    private TextView status, hint;
    private ImageView wave;
    private AnimationDrawable moving;
    private Button party, friends, mic, music;

    @Override
    protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        LinearLayout page = column();
        page.setPadding(dp(20), dp(16), dp(20), dp(20));

        LinearLayout header = row();
        header.addView(picture(R.drawable.mark, 40));
        TextView name = text("EQcall", 26, INK);
        name.setTypeface(Typeface.DEFAULT_BOLD);
        name.setPadding(dp(12), 0, 0, 0);
        header.addView(name);
        page.addView(header);

        LinearLayout card = column();
        card.setBackground(box(PANEL, 16));
        card.setPadding(dp(16), dp(16), dp(16), dp(16));
        LinearLayout line = row();
        wave = new ImageView(this);
        moving = frames();
        wave.setImageDrawable(moving);
        wave.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        LinearLayout.LayoutParams beside = new LinearLayout.LayoutParams(dp(36), dp(24));
        beside.setMarginEnd(dp(12));
        line.addView(wave, beside);
        status = text("", 18, INK);
        status.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_POLITE);
        line.addView(status, new LinearLayout.LayoutParams(0, -2, 1));
        card.addView(line);
        hint = text("", 14, SOFT);
        card.addView(hint, gap(8));
        party = button(v -> send("party"));
        party.setTextSize(18);
        card.addView(party, gap(16));
        page.addView(card, gap(16));

        friends = strip(page, R.drawable.friends, "Friends", LIME, "friends");
        mic = strip(page, R.drawable.mic, "Your mic", CYAN, "mic");
        music = strip(page, R.drawable.music, "Music", AMBER, "music");

        ScrollView scroll = new ScrollView(this);
        scroll.addView(page);
        // Android draws under the system bars: keep clear of them.
        scroll.setOnApplyWindowInsetsListener((view, insets) -> {
            android.graphics.Insets bars = insets.getInsets(
                    WindowInsets.Type.systemBars() | WindowInsets.Type.displayCutout());
            view.setPadding(bars.left, bars.top, bars.right, bars.bottom);
            return WindowInsets.CONSUMED;
        });
        setContentView(scroll);
        away();
    }

    @Override
    protected void onStart() {
        super.onStart();
        link = new Thread(this::listen);
        link.start();
    }

    @Override
    protected void onStop() {
        super.onStop();
        link = null;
        close(socket);
    }

    /** Stays connected to the PC while the app is on screen. */
    private void listen() {
        Thread me = Thread.currentThread();
        while (link == me) {
            SharedPreferences pc = getSharedPreferences("pc", 0);
            String token = pc.getString("token", null);
            if (token != null) {
                try (Socket open = new Socket("127.0.0.1", pc.getInt("port", 0))) {
                    socket = open;
                    if (link != me) return;
                    open.setSoTimeout(6000);
                    open.getOutputStream().write((token + "\n").getBytes(StandardCharsets.UTF_8));
                    BufferedReader lines = new BufferedReader(
                            new InputStreamReader(open.getInputStream(), StandardCharsets.UTF_8));
                    String said;
                    while (link == me && (said = lines.readLine()) != null) {
                        String state = said;
                        runOnUiThread(() -> show(state));
                    }
                } catch (IOException e) {
                    // The PC isn't there yet; try again.
                }
                socket = null;
            }
            runOnUiThread(this::away);
            try {
                Thread.sleep(1000);
            } catch (InterruptedException e) {
                return;
            }
        }
    }

    private void send(String command) {
        sender.execute(() -> {
            Socket open = socket;
            if (open == null) return;
            try {
                open.getOutputStream().write((command + "\n").getBytes(StandardCharsets.UTF_8));
            } catch (IOException e) {
                close(open);
            }
        });
    }

    private static void close(Socket open) {
        try {
            if (open != null) open.close();
        } catch (IOException e) {
            // Closed already.
        }
    }

    private void away() {
        say("Not connected to your PC", SOFT, "Open EQcall on the PC, with this phone plugged in.");
        move(false);
        paint(party, "Move party to PC", RAISED, SOFT, false);
        paint(friends, "Mute", RAISED, SOFT, false);
        paint(mic, "Mute", RAISED, SOFT, false);
        paint(music, "Stop sharing", RAISED, SOFT, false);
    }

    /** One line from the PC: party, mic muted, friends muted, music shared, why it failed. */
    private void show(String line) {
        String[] parts = line.split(" ", 5);
        if (parts.length < 4) return;
        String state = parts[0];
        boolean on = state.equals("live") || state.equals("connecting");
        switch (state) {
            case "live" -> say("The party is on your PC", LIME, "");
            case "connecting" -> say("Moving the party...", AMBER, "");
            case "failed" -> say("It didn't work", RED, parts.length > 4 ? parts[4] : "");
            default -> say("The party is on this phone", INK, "Join a PS party, then move it.");
        }
        move(state.equals("live"));
        if (on) {
            paint(party, "Send back to phone", RAISED, INK, true);
        } else {
            paint(party, state.equals("failed") ? "Try again" : "Move party to PC", LIME, GROUND, true);
        }
        muting(mic, parts[1].equals("1"));
        muting(friends, parts[2].equals("1"));
        boolean sharing = parts[3].equals("1");
        paint(music, "Stop sharing", RAISED, sharing ? INK : SOFT, sharing);
    }

    private void muting(Button button, boolean muted) {
        paint(button, muted ? "Muted" : "Mute", muted ? RED : RAISED, muted ? GROUND : INK, true);
    }

    private void say(String what, int color, String more) {
        if (!what.contentEquals(status.getText())) status.setText(what);
        status.setTextColor(color);
        hint.setText(more);
        hint.setVisibility(more.isEmpty() ? View.GONE : View.VISIBLE);
    }

    private void move(boolean live) {
        wave.setVisibility(live ? View.VISIBLE : View.GONE);
        // Holds still when animations are turned off on the phone.
        if (live && ValueAnimator.areAnimatorsEnabled()) moving.start();
        else moving.stop();
    }

    private void paint(Button button, String words, int fill, int ink, boolean enabled) {
        button.setText(words);
        button.setTextColor(ink);
        button.setEnabled(enabled);
        button.setAlpha(enabled ? 1f : 0.5f);
        button.setBackground(new RippleDrawable(ColorStateList.valueOf(0x33FFFFFF), box(fill, 12), null));
    }

    /** The eight pictures of wave.png, one after another. */
    private AnimationDrawable frames() {
        Bitmap all = BitmapFactory.decodeResource(getResources(), R.drawable.wave);
        int width = all.getWidth() / 8;
        AnimationDrawable animation = new AnimationDrawable();
        for (int i = 0; i < 8; i++) {
            Bitmap one = Bitmap.createBitmap(all, i * width, 0, width, all.getHeight());
            animation.addFrame(new BitmapDrawable(getResources(), one), 125);
        }
        animation.setOneShot(false);
        return animation;
    }

    private Button strip(LinearLayout page, int icon, String name, int color, String command) {
        LinearLayout row = row();
        row.setBackground(box(PANEL, 16));
        row.setPadding(dp(16), dp(12), dp(12), dp(12));
        row.addView(picture(icon, 48));
        TextView label = text(name, 18, color);
        label.setTypeface(Typeface.DEFAULT_BOLD);
        label.setPadding(dp(12), 0, dp(8), 0);
        row.addView(label, new LinearLayout.LayoutParams(0, -2, 1));
        Button button = button(v -> send(command));
        // "Mute" alone doesn't say what it mutes.
        button.setAccessibilityDelegate(new View.AccessibilityDelegate() {
            @Override
            public void onInitializeAccessibilityNodeInfo(View host, android.view.accessibility.AccessibilityNodeInfo info) {
                super.onInitializeAccessibilityNodeInfo(host, info);
                info.setContentDescription(name + ": " + button.getText());
            }
        });
        row.addView(button, new LinearLayout.LayoutParams(dp(140), -2));
        page.addView(row, gap(12));
        return button;
    }

    private Button button(View.OnClickListener pressed) {
        Button button = new Button(this);
        button.setAllCaps(false);
        button.setTextSize(16);
        button.setMinHeight(dp(56));
        button.setMinimumHeight(dp(56));
        button.setStateListAnimator(null);
        button.setOnClickListener(pressed);
        return button;
    }

    private ImageView picture(int drawable, int side) {
        ImageView image = new ImageView(this);
        image.setImageResource(drawable);
        image.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        image.setLayoutParams(new LinearLayout.LayoutParams(dp(side), dp(side)));
        return image;
    }

    private TextView text(String words, int size, int color) {
        TextView view = new TextView(this);
        view.setText(words);
        view.setTextSize(size);
        view.setTextColor(color);
        return view;
    }

    private LinearLayout column() {
        LinearLayout layout = new LinearLayout(this);
        layout.setOrientation(LinearLayout.VERTICAL);
        return layout;
    }

    private LinearLayout row() {
        LinearLayout layout = new LinearLayout(this);
        layout.setGravity(Gravity.CENTER_VERTICAL);
        return layout;
    }

    private LinearLayout.LayoutParams gap(int above) {
        LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, -2);
        params.topMargin = dp(above);
        return params;
    }

    private static GradientDrawable box(int color, int radius) {
        GradientDrawable shape = new GradientDrawable();
        shape.setColor(color);
        shape.setCornerRadius(radius * android.content.res.Resources.getSystem().getDisplayMetrics().density);
        return shape;
    }

    private int dp(int value) {
        return Math.round(value * getResources().getDisplayMetrics().density);
    }
}
