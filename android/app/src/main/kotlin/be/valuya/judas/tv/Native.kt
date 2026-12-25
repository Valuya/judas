package be.valuya.judas.tv

/** `crates/android`: every function blocks, and the texts it returns are JSON objects. */
object Native {
    init {
        System.loadLibrary("judas")
    }

    @JvmStatic external fun newTerminal(): String
    @JvmStatic external fun signIn(identity: String, email: String, password: String): String
    @JvmStatic external fun confirm(identity: String, code: String): String
    @JvmStatic external fun secret(password: String): String
    @JvmStatic external fun movements(identity: String, session: String, since: Long): String
    @JvmStatic external fun battery(identity: String, session: String): String
    @JvmStatic external fun open(address: String, secret: String, highDefinition: Boolean): String
    @JvmStatic external fun next(handle: Long): ByteArray?
    @JvmStatic external fun close(handle: Long)
}
