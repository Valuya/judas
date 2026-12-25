package be.valuya.judas.tv

import android.content.Context
import android.icu.util.TimeZone
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import java.io.IOException
import java.security.GeneralSecurityException
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import org.json.JSONObject

/** What the app remembers, encrypted with a key that never leaves this device. */
class Vault(private val context: Context) {
    private val preferences = context.getSharedPreferences("vault", Context.MODE_PRIVATE)

    /** What opens the cameras on the local network. */
    var secret by Encrypted("secret")

    /** The session with TP-Link's cloud, empty without an email. */
    var session by Encrypted("session")

    var address: String
        get() = preferences.getString("address", null).orEmpty()
        set(value) = preferences.edit().putString("address", value).apply()

    /** What each request to TP-Link's cloud needs. */
    fun identity(): String {
        val keys = try {
            context.assets.open("tapo-app.json").bufferedReader().use { JSONObject(it.readText()) }
        } catch (_: IOException) {
            JSONObject()
        }
        // The language of a television says little about where it is.
        val region = TimeZone.getRegion(TimeZone.getDefault().id)
        return JSONObject()
            .put("keys", keys)
            .put("terminal", terminal())
            .put("country", if (region.length == 2) region else "US")
            .toString()
    }

    private fun terminal(): String = synchronized(Vault::class.java) {
        preferences.getString("terminal", null)
            ?: JSONObject(Native.newTerminal()).getString("terminal")
                .also { preferences.edit().putString("terminal", it).apply() }
    }

    private inner class Encrypted(private val name: String) {
        operator fun getValue(owner: Vault, property: Any?): String {
            val stored = preferences.getString(name, null) ?: return ""
            return try {
                val bytes = Base64.decode(stored, Base64.NO_WRAP)
                val cipher = Cipher.getInstance(TRANSFORMATION)
                cipher.init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(128, bytes, 0, IV_SIZE))
                String(cipher.doFinal(bytes, IV_SIZE, bytes.size - IV_SIZE))
            } catch (_: GeneralSecurityException) {
                "" // The key is gone: signing in again makes a new one.
            }
        }

        operator fun setValue(owner: Vault, property: Any?, value: String) {
            val cipher = Cipher.getInstance(TRANSFORMATION)
            cipher.init(Cipher.ENCRYPT_MODE, key())
            val stored = cipher.iv + cipher.doFinal(value.toByteArray())
            preferences.edit().putString(name, Base64.encodeToString(stored, Base64.NO_WRAP)).apply()
        }
    }

    private fun key(): SecretKey {
        val store = KeyStore.getInstance(STORE).apply { load(null) }
        (store.getKey(KEY, null) as SecretKey?)?.let { return it }
        val purposes = KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT
        val parameters = KeyGenParameterSpec.Builder(KEY, purposes)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .build()
        return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, STORE)
            .apply { init(parameters) }
            .generateKey()
    }

    private companion object {
        const val STORE = "AndroidKeyStore"
        const val KEY = "vault"
        const val TRANSFORMATION = "AES/GCM/NoPadding"
        const val IV_SIZE = 12
    }
}
