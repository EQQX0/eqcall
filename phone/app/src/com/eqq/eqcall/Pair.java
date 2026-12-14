// SPDX-License-Identifier: GPL-3.0-or-later
package com.eqq.eqcall;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;

/** Keeps the port and secret the PC sends over adb. */
public class Pair extends BroadcastReceiver {
    @Override
    public void onReceive(Context context, Intent intent) {
        context.getSharedPreferences("pc", 0).edit()
                .putInt("port", intent.getIntExtra("port", 0))
                .putString("token", intent.getStringExtra("token"))
                .apply();
        try {
            Link.start(context);
        } catch (IllegalStateException e) {
            // Android refuses from the background unless the app is left unrestricted.
        }
    }
}
