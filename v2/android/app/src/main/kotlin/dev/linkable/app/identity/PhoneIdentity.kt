package dev.linkable.app.identity

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import dev.linkable.core.transport.certificateSpki
import java.net.Socket
import java.security.KeyPairGenerator
import java.security.KeyStore
import java.security.Principal
import java.security.PrivateKey
import java.security.cert.X509Certificate
import java.security.spec.ECGenParameterSpec
import javax.net.ssl.SSLEngine
import javax.net.ssl.X509ExtendedKeyManager

internal class PhoneIdentity private constructor(
    private val key: PrivateKey,
    private val certificate: X509Certificate,
) : X509ExtendedKeyManager() {
    val spki: ByteArray
        get() = certificateSpki(certificate)

    override fun getClientAliases(keyType: String?, issuers: Array<out Principal>?): Array<String>? =
        if (keyType == "EC") arrayOf(ALIAS) else null

    override fun chooseClientAlias(
        keyType: Array<out String>?, issuers: Array<out Principal>?, socket: Socket?,
    ): String? = ALIAS.takeIf { keyType?.contains("EC") == true }

    override fun chooseEngineClientAlias(
        keyType: Array<out String>?, issuers: Array<out Principal>?, engine: SSLEngine?,
    ): String? = ALIAS.takeIf { keyType?.contains("EC") == true }

    override fun getCertificateChain(alias: String?): Array<X509Certificate>? =
        if (alias == ALIAS) arrayOf(certificate) else null

    override fun getPrivateKey(alias: String?): PrivateKey? = key.takeIf { alias == ALIAS }
    override fun getServerAliases(keyType: String?, issuers: Array<out Principal>?): Array<String>? = null
    override fun chooseServerAlias(
        keyType: String?, issuers: Array<out Principal>?, socket: Socket?,
    ): String? = null

    companion object {
        private const val ALIAS = "linkable2-device"
        private const val PROVIDER = "AndroidKeyStore"

        @Synchronized
        fun load(): PhoneIdentity {
            val store = KeyStore.getInstance(PROVIDER).apply { load(null) }
            if (!store.containsAlias(ALIAS)) {
                val generator = KeyPairGenerator.getInstance(KeyProperties.KEY_ALGORITHM_EC, PROVIDER)
                generator.initialize(
                    KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_SIGN or KeyProperties.PURPOSE_VERIFY)
                        .setAlgorithmParameterSpec(ECGenParameterSpec("secp256r1"))
                        // Conscrypt hashes some TLS signatures before dispatching to the key provider.
                        .setDigests(KeyProperties.DIGEST_NONE, KeyProperties.DIGEST_SHA256)
                        .build(),
                )
                generator.generateKeyPair()
            }
            val entry = store.getEntry(ALIAS, null) as? KeyStore.PrivateKeyEntry
                ?: error("Device identity is unavailable")
            val certificate = entry.certificate as? X509Certificate ?: error("Device certificate is unavailable")
            return PhoneIdentity(entry.privateKey, certificate)
        }
    }
}
