package dev.linkable.core.pairing

import java.security.MessageDigest

private val HEX = "0123456789abcdef"

fun sha256(vararg parts: ByteArray): ByteArray = MessageDigest.getInstance("SHA-256").run {
    parts.forEach(::update)
    digest()
}

fun ByteArray.hex(): String = buildString(size * 2) {
    this@hex.forEach { byte ->
        append(HEX[(byte.toInt() and 0xff) shr 4])
        append(HEX[byte.toInt() and 0x0f])
    }
}

fun deviceId(spki: ByteArray): String = sha256(spki).hex()

fun pairCommit(phoneNonce: ByteArray): ByteArray {
    require(phoneNonce.size == 32)
    return sha256("LK2-commit".encodeToByteArray(), phoneNonce)
}

/** Protocol inputs are the two SPKI hashes followed by the two nonces, each exactly 32 bytes. */
fun pairCode(phoneSpkiHash: ByteArray, pcSpkiHash: ByteArray, phoneNonce: ByteArray, pcNonce: ByteArray): String {
    require(phoneSpkiHash.size == 32 && pcSpkiHash.size == 32 && phoneNonce.size == 32 && pcNonce.size == 32)
    val digest = sha256("LK2-sas".encodeToByteArray(), phoneSpkiHash, pcSpkiHash, phoneNonce, pcNonce)
    var digits = 0L
    // Work modulo one million throughout to preserve the unsigned big-endian interpretation.
    for (index in 0 until 8) digits = ((digits shl 8) + (digest[index].toInt() and 0xff)) % 1_000_000L
    return digits.toString().padStart(6, '0')
}
