package com.ardia.browser

import android.content.Context
import android.view.View
import android.webkit.WebView

class PageMediaWebView(context: Context) : WebView(context) {
    private val window = PageMediaWindow { super.onWindowVisibilityChanged(it) }

    var holdsWindowVisible: Boolean
        get() = window.holding
        set(value) = window.hold(value)

    override fun onWindowVisibilityChanged(visibility: Int) {
        window.changed(visibility)
    }
}

class PageMediaWindow(private val deliver: (Int) -> Unit) {
    private var real: Int? = null
    private var passed: Int? = null

    var holding = false
        private set

    fun changed(visibility: Int) {
        real = visibility
        if (holding) passOnce(View.VISIBLE) else pass(visibility)
    }

    fun hold(on: Boolean) {
        if (holding == on) return
        holding = on
        if (on) passOnce(View.VISIBLE) else real?.let(::passOnce)
    }

    private fun passOnce(visibility: Int) {
        if (passed != visibility) pass(visibility)
    }

    private fun pass(visibility: Int) {
        passed = visibility
        deliver(visibility)
    }
}
