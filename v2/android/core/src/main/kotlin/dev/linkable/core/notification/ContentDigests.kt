package dev.linkable.core.notification

import java.security.MessageDigest
import java.util.Base64

/**
 * Salted fingerprints of notification content. The salt stays on this phone, so they cannot be guessed from outside.
 * They include the key of the notification: the same words in two chats are two messages.
 */
class ContentDigests(salt: ByteArray) {
    private val salt = salt.copyOf()

    init {
        require(salt.size >= 32)
    }

    /** A chat message. Its time makes it unique for good. */
    fun message(key: String, time: Long, sender: String, text: String): String =
        MESSAGE + digest("message", key, time.toString(), sender, text)

    /** The same words can be news again later, see [newAgainAfter]. */
    fun text(key: String, title: String, text: String): String = TEXT + digest("text", key, title, text)

    /** A whole post as the PC compares it with the one before (docs/PROTOCOL.md 3.3, repeated posts). */
    fun post(key: String, title: String, text: String): String = POST + digest("post", key, title, text)

    /** [count] tells equal lines of one list apart. */
    fun line(key: String, line: String, count: Int): String = LINE + digest("line", key, line, count.toString())

    fun digest(vararg fields: String): String {
        val digest = MessageDigest.getInstance("SHA-256")
        digest.update(salt)
        // Length-prefixing keeps arbitrary text and separator characters unambiguous.
        for (field in fields) {
            val bytes = field.toByteArray(Charsets.UTF_8)
            for (shift in 24 downTo 0 step 8) digest.update((bytes.size ushr shift).toByte())
            digest.update(bytes)
        }
        return Base64.getUrlEncoder().withoutPadding().encodeToString(digest.digest().copyOf(DIGEST_BYTES))
    }

    companion object {
        private const val MESSAGE = "m"
        private const val TEXT = "t"
        private const val LINE = "l"
        private const val POST = "p"
        private const val DIGEST_BYTES = 16
        private val SHAPE = Regex("[mtlp][A-Za-z0-9_-]{22}")

        /** How long content must have been gone from the phone to be new again (rule 3). Null: it never is. */
        fun newAgainAfter(hash: String): Long? = when {
            // A second "Missed call, Mom" is a second call.
            hash.startsWith(TEXT) -> 2 * 60_000L
            // Mail apps list old lines again when a newer mail has been read.
            hash.startsWith(LINE) -> 12 * 60 * 60_000L
            else -> null
        }

        fun isDigest(value: String): Boolean = SHAPE.matches(value)
    }
}
