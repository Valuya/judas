package be.valuya.judas.tv

import android.app.Activity
import android.content.Intent
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.text.format.DateUtils
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.widget.BaseAdapter
import android.widget.LinearLayout
import android.widget.LinearLayout.LayoutParams
import android.widget.ListView
import android.widget.TextView
import org.json.JSONObject

/** The events of the camera, and the way to its live view. Nothing here wakes the camera up. */
class HomeActivity : Activity() {
    private val vault by lazy { Vault(this) }
    private val clock = Handler(Looper.getMainLooper())
    private val events = Events()
    private lateinit var battery: TextView
    private lateinit var message: TextView

    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        val watch = button(R.string.watch) {
            startActivity(Intent(this, LiveActivity::class.java))
        }
        val account = button(R.string.account) {
            startActivity(Intent(this, SignInActivity::class.java))
        }
        battery = text(16f, R.color.faint)
        val menu = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            addView(text(34f).apply { setText(R.string.app_name) })
            addView(battery, spaced())
            addView(watch, spaced())
            addView(account, spaced())
        }
        message = text(18f, R.color.faint).apply { setText(R.string.loading) }
        val list = ListView(this).apply {
            adapter = events
            divider = null
            dividerHeight = dp(8)
            setSelector(android.R.color.transparent)
            itemsCanFocus = true
        }
        val right = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            addView(text(20f).apply { setText(R.string.events) })
            addView(message, spaced())
            addView(list, spaced())
        }
        setContentView(LinearLayout(this).apply {
            // Televisions may cut the edges off.
            setPadding(dp(48), dp(27), dp(48), dp(27))
            addView(menu, LayoutParams(dp(260), ViewGroup.LayoutParams.MATCH_PARENT))
            addView(right, LayoutParams(0, ViewGroup.LayoutParams.MATCH_PARENT, 1f).apply {
                marginStart = dp(40)
            })
        })
        watch.requestFocus()
        if (state == null && vault.secret.isEmpty()) account.performClick()
    }

    override fun onStart() {
        super.onStart()
        refresh()
    }

    override fun onStop() {
        super.onStop()
        clock.removeCallbacksAndMessages(null)
    }

    private fun refresh() {
        clock.removeCallbacksAndMessages(null)
        val session = vault.session
        if (session.isEmpty()) {
            events.show(emptyList())
            battery.visibility = View.GONE
            message.visibility = View.VISIBLE
            message.setText(R.string.events_need_account)
            return
        }
        clock.postDelayed(::refresh, REFRESH_MILLIS)
        val since = System.currentTimeMillis() - 7 * DateUtils.DAY_IN_MILLIS
        aside({ Native.movements(vault.identity(), session, since).let(::JSONObject) }) { answer ->
            val error = answer.errorText()
            if (error == null) {
                val movements = answer.getJSONArray("movements")
                events.show(
                    List(movements.length(), movements::getJSONObject)
                        .sortedByDescending { it.getLong("time") },
                )
            }
            // What is already on the screen stays there when a refresh fails.
            message.visibility = if (events.isEmpty || error != null) View.VISIBLE else View.GONE
            message.setText(error ?: R.string.no_events)
        }
        aside({ JSONObject(Native.battery(vault.identity(), session)) }) { answer ->
            battery.visibility = if (answer.has("percent")) View.VISIBLE else View.GONE
            val text =
                if (answer.optBoolean("charging")) R.string.battery_charging else R.string.battery
            battery.text = getString(text, answer.optInt("percent"))
        }
    }

    private fun button(name: Int, action: () -> Unit) = text(20f).focusable().apply {
        setText(name)
        gravity = Gravity.CENTER_VERTICAL
        setPadding(dp(20), dp(14), dp(20), dp(14))
        setOnClickListener { action() }
    }

    private fun spaced() =
        LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT)
            .apply { topMargin = dp(16) }

    private inner class Events : BaseAdapter() {
        private var movements = emptyList<JSONObject>()

        fun show(new: List<JSONObject>) {
            // Redrawing would take the focus away from the row that has it.
            if (new.map(JSONObject::toString) == movements.map(JSONObject::toString)) return
            movements = new
            notifyDataSetChanged()
        }

        override fun getCount() = movements.size
        override fun getItem(position: Int) = movements[position]
        override fun getItemId(position: Int) = movements[position].getLong("time")
        override fun hasStableIds() = true

        override fun getView(position: Int, old: View?, parent: ViewGroup): View {
            val row = old as TextView? ?: text(18f).focusable().apply {
                setPadding(dp(20), dp(12), dp(20), dp(12))
            }
            val movement = movements[position]
            val name = when (movement.getString("kind")) {
                "animal" -> R.string.animal
                "person" -> R.string.person
                else -> R.string.movement
            }
            val format = DateUtils.FORMAT_SHOW_WEEKDAY or DateUtils.FORMAT_SHOW_DATE or
                DateUtils.FORMAT_SHOW_TIME
            val time =
                DateUtils.formatDateTime(this@HomeActivity, movement.getLong("time"), format)
            row.text = getString(R.string.event, getString(name), time)
            return row
        }
    }

    private companion object {
        const val REFRESH_MILLIS = 60_000L
    }
}
