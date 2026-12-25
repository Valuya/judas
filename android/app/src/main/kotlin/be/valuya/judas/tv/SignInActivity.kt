package be.valuya.judas.tv

import android.app.Activity
import android.os.Bundle
import android.text.InputType
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.inputmethod.EditorInfo
import android.widget.Button
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.LinearLayout.LayoutParams
import android.widget.ScrollView
import android.widget.TextView
import org.json.JSONObject

/** Signs in with a TP-Link account, or only keeps its password for the local network. */
class SignInActivity : Activity() {
    private val vault by lazy { Vault(this) }
    private lateinit var email: EditText
    private lateinit var password: EditText
    private lateinit var address: EditText
    private lateinit var code: EditText
    private lateinit var message: TextView
    private lateinit var button: Button

    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        val word = InputType.TYPE_CLASS_TEXT
        email = field(R.string.email, word or InputType.TYPE_TEXT_VARIATION_EMAIL_ADDRESS)
        password = field(R.string.password, word or InputType.TYPE_TEXT_VARIATION_PASSWORD)
        address = field(R.string.address, word or InputType.TYPE_TEXT_VARIATION_URI)
        address.setText(vault.address)
        code = field(R.string.code, InputType.TYPE_CLASS_NUMBER).apply { visibility = View.GONE }
        message = text(16f, R.color.faint).apply { setText(R.string.email_hint) }
        button = Button(this).focusable().apply {
            setText(R.string.sign_in)
            setOnClickListener { submit() }
        }
        val form = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.CENTER_HORIZONTAL
            setPadding(0, dp(27), 0, dp(27))
            val title = text(28f).apply { setText(R.string.sign_in) }
            for (view in listOf(title, message, email, password, address, code, button)) {
                addView(
                    view,
                    LayoutParams(dp(460), ViewGroup.LayoutParams.WRAP_CONTENT)
                        .apply { topMargin = dp(10) },
                )
            }
        }
        setContentView(ScrollView(this).apply { addView(form) })
        email.requestFocus()
    }

    private fun field(name: Int, type: Int) = EditText(this).apply {
        setHint(name)
        inputType = type
        imeOptions = EditorInfo.IME_ACTION_NEXT
    }

    private fun submit() {
        val identity = vault.identity()
        val email = email.text.trim().toString()
        val password = password.text.toString()
        val asksForCode = code.visibility == View.VISIBLE
        if (!asksForCode && password.isEmpty()) {
            this.password.requestFocus()
            return
        }
        button.isEnabled = false
        message.setText(R.string.signing_in)
        aside({
            JSONObject(
                when {
                    asksForCode -> Native.confirm(identity, code.text.trim().toString())
                    email.isEmpty() -> Native.secret(password)
                    else -> Native.signIn(identity, email, password)
                },
            )
        }, ::answered)
    }

    private fun answered(answer: JSONObject) {
        button.isEnabled = true
        val error = answer.errorText()
        when {
            error != null -> message.setText(error)
            answer.has("code") -> askForCode(answer.getString("code"))
            else -> {
                vault.secret = answer.getString("secret")
                vault.session = answer.optString("session")
                vault.address = address.text.trim().toString()
                finish()
            }
        }
    }

    private fun askForCode(source: String) {
        message.setText(
            when (source) {
                "tapo" -> R.string.code_tapo
                "email" -> R.string.code_email
                "phone" -> R.string.code_phone
                else -> R.string.code_authenticator
            },
        )
        for (view in listOf(email, password, address)) view.visibility = View.GONE
        code.visibility = View.VISIBLE
        code.requestFocus()
    }
}
