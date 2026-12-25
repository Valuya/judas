package be.valuya.judas.tv

import android.app.Activity
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.view.Gravity
import android.view.KeyEvent
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.WindowManager
import android.widget.FrameLayout
import android.widget.TextView
import android.widget.Toast

/** The live view. The camera is only open while this screen is visible, and never for long. */
class LiveActivity : Activity(), SurfaceHolder.Callback {
    private val vault by lazy { Vault(this) }
    private val clock = Handler(Looper.getMainLooper())
    private lateinit var surface: SurfaceView
    private lateinit var message: TextView
    private var player: Player? = null
    private var highDefinition = true

    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        surface = SurfaceView(this)
        surface.holder.addCallback(this)
        message = text(20f).apply {
            setPadding(dp(24), dp(12), dp(24), dp(12))
            setBackgroundColor(0xB0000000.toInt())
        }
        setContentView(FrameLayout(this).apply {
            setBackgroundColor(0xFF000000.toInt())
            addView(surface, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT, Gravity.CENTER))
            addView(
                message,
                FrameLayout.LayoutParams(
                    WRAP_CONTENT, WRAP_CONTENT, Gravity.BOTTOM or Gravity.CENTER_HORIZONTAL,
                ).apply { bottomMargin = dp(27) },
            )
        })
    }

    override fun surfaceCreated(holder: SurfaceHolder) = play()

    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) = Unit

    override fun surfaceDestroyed(holder: SurfaceHolder) = stop()

    override fun onKeyDown(code: Int, event: KeyEvent): Boolean {
        closeLater()
        if (code != KeyEvent.KEYCODE_DPAD_CENTER && code != KeyEvent.KEYCODE_ENTER) {
            return super.onKeyDown(code, event)
        }
        if (event.repeatCount == 0) {
            highDefinition = !highDefinition
            stop()
            play()
        }
        return true
    }

    private fun play() {
        say(R.string.connecting)
        closeLater()
        player = Player(vault, surface.holder.surface, highDefinition, ::playing, ::failed)
            .also { it.start() }
    }

    private fun stop() {
        clock.removeCallbacksAndMessages(null)
        player?.close()
        player = null
    }

    /** The first picture is there: [width] and [height] tell its shape. */
    private fun playing(from: Player, width: Int, height: Int) = runOnUiThread {
        if (from != player) return@runOnUiThread
        val screen = surface.parent as View
        val scale = minOf(screen.width / width.toFloat(), screen.height / height.toFloat())
        surface.layoutParams = surface.layoutParams.apply {
            this.width = (width * scale).toInt()
            this.height = (height * scale).toInt()
        }
        val definition =
            if (highDefinition) R.string.high_definition else R.string.standard_definition
        message.text = getString(R.string.event, getString(definition), getString(R.string.live_help))
        clock.postDelayed({ message.visibility = View.GONE }, HELP_MILLIS)
    }

    private fun failed(from: Player, error: Int) = runOnUiThread {
        if (from == player) say(error)
    }

    private fun say(text: Int) {
        message.setText(text)
        message.visibility = View.VISIBLE
    }

    private fun closeLater() {
        clock.removeCallbacks(closing)
        clock.postDelayed(closing, LONGEST_MILLIS)
    }

    private val closing = Runnable {
        Toast.makeText(this, R.string.closed_to_save_battery, Toast.LENGTH_LONG).show()
        finish()
    }

    private companion object {
        const val HELP_MILLIS = 5_000L
        const val LONGEST_MILLIS = 5 * 60_000L
    }
}
