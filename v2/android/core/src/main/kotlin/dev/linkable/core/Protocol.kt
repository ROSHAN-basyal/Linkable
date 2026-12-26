package dev.linkable.core

/** Constants of docs/PROTOCOL.md. */
object Protocol {
    const val VERSION = 2
    const val DEFAULT_PORT = 47820
    const val ALPN = "linkable/2"
    const val SERVICE_TYPE = "_linkable2._tcp"
    const val MAX_PAYLOAD = 1024 * 1024
}
