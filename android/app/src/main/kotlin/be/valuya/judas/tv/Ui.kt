package be.valuya.judas.tv

import android.app.Activity
import android.content.Context
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.StateListDrawable
import android.view.View
import android.widget.TextView
import kotlin.concurrent.thread
import org.json.JSONObject

fun Context.dp(value: Int) = (value * resources.displayMetrics.density).toInt()

fun Context.text(size: Float, color: Int = android.R.color.white) = TextView(this).apply {
    textSize = size
    setTextColor(getColor(color))
}

/** Something the remote control can stop on: it lights up when it has the focus. */
fun <T : View> T.focusable(): T = apply {
    isFocusable = true
    background = StateListDrawable().apply {
        addState(intArrayOf(android.R.attr.state_focused), card(R.color.accent))
        addState(intArrayOf(), card(R.color.card))
    }
    if (this is TextView) {
        setTextColor(context.getColorStateList(R.color.on_card))
    }
}

private fun View.card(color: Int) = GradientDrawable().apply {
    cornerRadius = context.dp(8).toFloat()
    setColor(context.getColor(color))
}

/** Runs [work] aside, then [show] on the screen if it is still there. */
fun Activity.aside(work: () -> JSONObject, show: (JSONObject) -> Unit) {
    thread {
        val answer = work()
        runOnUiThread { if (!isDestroyed) show(answer) }
    }
}

/** What to tell when an answer of [Native] holds an error, or null. */
fun JSONObject.errorText(): Int? = when (optString("error")) {
    "" -> null
    "unknown_account" -> R.string.error_unknown_account
    "wrong_password" -> R.string.error_wrong_password
    "locked" -> R.string.error_locked
    "expired" -> R.string.error_expired
    "no_keys" -> R.string.error_no_keys
    "rejected" -> R.string.error_rejected
    "not_found" -> R.string.error_not_found
    "camera" -> R.string.error_camera
    else -> R.string.error_cloud
}
