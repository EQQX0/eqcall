// SPDX-License-Identifier: GPL-3.0-or-later
package com.eqq.eqcall;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;

/** Brings the connection back after the phone restarts or the app is updated. */
public class Boot extends BroadcastReceiver {
    @Override
    public void onReceive(Context context, Intent intent) {
        String action = intent.getAction();
        boolean ours = Intent.ACTION_BOOT_COMPLETED.equals(action)
                || Intent.ACTION_MY_PACKAGE_REPLACED.equals(action);
        if (ours && context.getSharedPreferences("pc", 0).contains("token")) Link.start(context);
    }
}
