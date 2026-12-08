package com.ardia.phone

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class LaunchSplashTest {
    @Test
    fun holdsUntilInterfaceDrawnAndMounted() {
        LaunchSplash.begin(nowMillis = 1_000L)
        assertTrue(LaunchSplash.shouldKeepOnScreen(mounted = false, nowMillis = 1_000L))
        assertTrue(LaunchSplash.shouldKeepOnScreen(mounted = true, nowMillis = 2_000L))
        LaunchSplash.interfaceDrawn()
        assertTrue(LaunchSplash.shouldKeepOnScreen(mounted = false, nowMillis = 3_500L))
        assertFalse(LaunchSplash.shouldKeepOnScreen(mounted = true, nowMillis = 3_500L))
    }

    @Test
    fun releasesAfterMaximumHoldDuration() {
        LaunchSplash.begin(nowMillis = 1_000L)
        assertTrue(LaunchSplash.shouldKeepOnScreen(mounted = false, nowMillis = 1_000L + LaunchSplash.MAX_HOLD_MILLIS - 1L))
        assertFalse(LaunchSplash.shouldKeepOnScreen(mounted = false, nowMillis = 1_000L + LaunchSplash.MAX_HOLD_MILLIS))
    }

    @Test
    fun beginResetsReadyStateForNextLaunch() {
        LaunchSplash.begin(nowMillis = 1_000L)
        LaunchSplash.interfaceDrawn()
        assertFalse(LaunchSplash.shouldKeepOnScreen(mounted = true, nowMillis = 1_500L))
        LaunchSplash.begin(nowMillis = 2_000L)
        assertTrue(LaunchSplash.shouldKeepOnScreen(mounted = true, nowMillis = 2_100L))
    }
}
