package com.benfach.ekdys.client

// All results arrive on the same Activity. Keep a single code per result owner.
internal enum class ActivityRequest {
    SELECT_DOCUMENT,
    EXPORT_ATTACHMENT,
    SAVE_UPDATE,
    INSTALL_UPDATE,
    ALLOW_INSTALL;

    val code: Int get() = 5138 + ordinal
}
