package dev.linkable.core.transport

import java.security.cert.CertificateException
import java.security.cert.X509Certificate

/** Use the bytes in the certificate. Some providers re-encode PublicKey.encoded. */
fun certificateSpki(certificate: X509Certificate): ByteArray {
    val tbs = certificate.tbsCertificate
    var position = 0

    fun read(tag: Int): IntRange {
        val start = position
        if (position + 2 > tbs.size || (tbs[position++].toInt() and 0xff) != tag) {
            throw CertificateException("Invalid Linkable certificate")
        }
        val first = tbs[position++].toInt() and 0xff
        var length = first.toLong()
        if (first >= 128) {
            val count = first - 128
            if (count !in 1..4 || count > tbs.size - position) throw CertificateException("Invalid Linkable certificate")
            length = 0
            repeat(count) { length = (length shl 8) or (tbs[position++].toLong() and 0xff) }
        }
        if (length > tbs.size - position) throw CertificateException("Invalid Linkable certificate")
        return start until (position + length.toInt())
    }

    val sequence = read(0x30)
    if (sequence.last != tbs.lastIndex || position >= tbs.size) throw CertificateException("Invalid Linkable certificate")
    if ((tbs[position].toInt() and 0xff) == 0xa0) position = read(0xa0).last + 1
    for (tag in intArrayOf(0x02, 0x30, 0x30, 0x30, 0x30)) position = read(tag).last + 1
    return tbs.sliceArray(read(0x30))
}

/**
 * True for an uncompressed P-256 key. Such a SubjectPublicKeyInfo always starts with the same bytes, so this does not
 * depend on how the platform's crypto provider describes curves.
 */
internal fun isP256(spki: ByteArray): Boolean =
    spki.size == P256_SPKI_SIZE && P256_SPKI_START.indices.all { spki[it] == P256_SPKI_START[it] }

private const val P256_SPKI_SIZE = 91
private val P256_SPKI_START = intArrayOf(
    0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce,
    0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00, 0x04,
).map(Int::toByte).toByteArray()
