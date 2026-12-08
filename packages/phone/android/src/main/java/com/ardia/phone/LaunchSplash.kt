package com.ardia.phone

import android.app.Activity
import android.os.SystemClock
import com.facebook.react.ReactRootView

object LaunchSplash {
    const val MAX_HOLD_MILLIS = 5_000L

    @Volatile
    private var ready = false

    @Volatile
    private var startedAt = 0L

    fun begin(nowMillis: Long = SystemClock.uptimeMillis()) {
        ready = false
        startedAt = nowMillis
    }

    fun interfaceDrawn() {
        ready = true
    }

    fun shouldKeepOnScreen(activity: Activity): Boolean =
        shouldKeepOnScreen(mounted = FirstScreenDrawn.hasMountedRoot(activity.window.decorView) { it is ReactRootView })

    internal fun shouldKeepOnScreen(mounted: Boolean = true, nowMillis: Long = SystemClock.uptimeMillis()): Boolean =
        !(ready && mounted) && (nowMillis - startedAt) < MAX_HOLD_MILLIS
}
