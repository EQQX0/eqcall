// SPDX-License-Identifier: GPL-3.0-or-later
package com.eqq.eqcall;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.ServiceInfo;
import android.os.IBinder;

import java.io.BufferedReader;
import java.io.IOException;
import java.io.InputStreamReader;
import java.net.Socket;
import java.nio.charset.StandardCharsets;
import java.util.Objects;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

/** Stays connected to the PC, also while the app is closed, with a notification saying so. */
public class Link extends Service {
    private static final int ONGOING = 1;

    /** The PC's last line, null while it isn't there. */
    static volatile String said;
    /** Set by the screen while it shows. */
    static volatile Runnable changed;

    private static final ExecutorService sender = Executors.newSingleThreadExecutor();
    private static volatile Socket socket;
    private volatile Thread reading;

    static void start(Context context) {
        context.startForegroundService(new Intent(context, Link.class));
    }

    static void send(String command) {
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

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        // Quiet: it's there to keep the app alive, not to be read out.
        getSystemService(NotificationManager.class).createNotificationChannel(
                new NotificationChannel("link", "Connection to your PC", NotificationManager.IMPORTANCE_LOW));
        startForeground(ONGOING, notification(), ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE);
        if (reading == null) {
            reading = new Thread(this::listen);
            reading.start();
        }
        return START_STICKY;
    }

    @Override
    public void onDestroy() {
        Thread was = reading;
        reading = null;
        if (was != null) was.interrupt();
        close(socket);
    }

    private void listen() {
        Thread me = Thread.currentThread();
        while (reading == me) {
            SharedPreferences pc = getSharedPreferences("pc", 0);
            String token = pc.getString("token", null);
            if (token != null) {
                try (Socket open = new Socket("127.0.0.1", pc.getInt("port", 0))) {
                    socket = open;
                    if (reading != me) return;
                    open.setSoTimeout(6000);
                    open.getOutputStream().write((token + "\n").getBytes(StandardCharsets.UTF_8));
                    BufferedReader lines = new BufferedReader(
                            new InputStreamReader(open.getInputStream(), StandardCharsets.UTF_8));
                    String line;
                    while (reading == me && (line = lines.readLine()) != null) tell(line);
                } catch (IOException e) {
                    // The PC isn't there yet; try again.
                }
                socket = null;
            }
            if (reading != me) return;
            tell(null);
            try {
                Thread.sleep(2000);
            } catch (InterruptedException e) {
                return;
            }
        }
    }

    private void tell(String line) {
        if (Objects.equals(line, said)) return;
        said = line;
        getSystemService(NotificationManager.class).notify(ONGOING, notification());
        Runnable screen = changed;
        if (screen != null) screen.run();
    }

    private Notification notification() {
        String line = said;
        String words = line == null ? "Waiting for your PC"
                : line.startsWith("live ") ? "The party is on your PC"
                : line.startsWith("connecting ") ? "Moving the party..."
                : line.startsWith("failed ") ? "Moving the party didn't work"
                : "Connected to your PC";
        PendingIntent open = PendingIntent.getActivity(this, 0, new Intent(this, Main.class),
                PendingIntent.FLAG_IMMUTABLE);
        return new Notification.Builder(this, "link")
                .setSmallIcon(R.drawable.stat)
                .setContentTitle(words)
                .setContentIntent(open)
                .setOngoing(true)
                .setOnlyAlertOnce(true)
                .setForegroundServiceBehavior(Notification.FOREGROUND_SERVICE_IMMEDIATE)
                .build();
    }

    private static void close(Socket open) {
        try {
            if (open != null) open.close();
        } catch (IOException e) {
            // Closed already.
        }
    }
}
