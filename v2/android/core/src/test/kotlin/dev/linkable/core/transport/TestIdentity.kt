package dev.linkable.core.transport

import java.io.ByteArrayInputStream
import java.net.Socket
import java.security.KeyPair
import java.security.KeyPairGenerator
import java.security.Principal
import java.security.PrivateKey
import java.security.Signature
import java.security.cert.CertificateFactory
import java.security.cert.X509Certificate
import java.security.spec.ECGenParameterSpec
import javax.net.ssl.SSLEngine
import javax.net.ssl.X509ExtendedKeyManager

/** A self-signed certificate like the ones both devices make. The JDK has no public API for that, so it is built here. */
internal class TestIdentity(curve: String = "secp256r1") {
    private val keys: KeyPair = KeyPairGenerator.getInstance("EC").run {
        initialize(ECGenParameterSpec(curve))
        generateKeyPair()
    }
    val spki: ByteArray get() = keys.public.encoded
    val certificate: X509Certificate = selfSigned()

    /** Presents the certificate only if [present]; the other side always asks for one. */
    fun keyManager(present: Boolean = true) = object : X509ExtendedKeyManager() {
        private val alias = if (present) "linkable" else null
        override fun getClientAliases(type: String?, issuers: Array<Principal>?) = alias?.let { arrayOf(it) }
        override fun chooseClientAlias(types: Array<String>?, issuers: Array<Principal>?, socket: Socket?) = alias
        override fun getServerAliases(type: String?, issuers: Array<Principal>?) = alias?.let { arrayOf(it) }
        override fun chooseServerAlias(type: String?, issuers: Array<Principal>?, socket: Socket?) = alias
        override fun chooseEngineClientAlias(types: Array<String>?, issuers: Array<Principal>?, engine: SSLEngine?) = alias
        override fun chooseEngineServerAlias(type: String?, issuers: Array<Principal>?, engine: SSLEngine?) = alias
        override fun getCertificateChain(name: String?) = arrayOf(certificate)
        override fun getPrivateKey(name: String?): PrivateKey = keys.private
    }

    private fun selfSigned(): X509Certificate {
        val algorithm = der(0x30, der(0x06, hex("2a8648ce3d040302")))
        val name = der(0x30, der(0x31, der(0x30, der(0x06, hex("550403")), der(0x0c, "Linkable".encodeToByteArray()))))
        val time = der(0x30, der(0x17, "250101000000Z".encodeToByteArray()), der(0x17, "450101000000Z".encodeToByteArray()))
        val body = der(
            0x30, der(0xa0, der(0x02, byteArrayOf(2))), der(0x02, byteArrayOf(1)), algorithm, name, time, name, keys.public.encoded,
        )
        val signature = Signature.getInstance("SHA256withECDSA").run {
            initSign(keys.private)
            update(body)
            sign()
        }
        val whole = der(0x30, body, algorithm, der(0x03, byteArrayOf(0), signature))
        return CertificateFactory.getInstance("X.509").generateCertificate(ByteArrayInputStream(whole)) as X509Certificate
    }

    private fun hex(text: String) = text.chunked(2).map { it.toInt(16).toByte() }.toByteArray()

    private fun der(tag: Int, vararg parts: ByteArray): ByteArray {
        val body = parts.fold(ByteArray(0), ByteArray::plus)
        val length = when {
            body.size < 128 -> byteArrayOf(body.size.toByte())
            body.size < 256 -> byteArrayOf(0x81.toByte(), body.size.toByte())
            else -> byteArrayOf(0x82.toByte(), (body.size shr 8).toByte(), body.size.toByte())
        }
        return byteArrayOf(tag.toByte()) + length + body
    }
}
