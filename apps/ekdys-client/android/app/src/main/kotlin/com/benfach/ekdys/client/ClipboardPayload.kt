package com.benfach.ekdys.client

// ClipData travels through Binder, whose transaction budget is shared.
internal const val clipboardAttachmentLimit = 128 * 1024

/** Borrow an application-owned copy only until Binder or Flutter encodes it. */
internal inline fun useClipboardPayload(
    data: ByteArray?,
    name: Any?,
    consume: (ByteArray, String?) -> Boolean,
): Boolean {
    if (data == null) return false
    return try {
        if (data.size !in 1..clipboardAttachmentLimit) return false
        if (name != null && (name !is String || name.toByteArray().size !in 1..64)) return false
        consume(data, name)
    } finally {
        data.fill(0)
    }
}
