package com.benfach.ekdys.client

import org.junit.Assert.assertEquals
import org.junit.Test

class AccountExitWatchTest {
    @Test fun pausingForARequestDiscardsLateEventsEvenAfterTheSameSessionResumes() {
        var removals = 0
        var exits = 0
        fun listen() = AccountExitWatch({ removals++ }) { exits++ }

        val before = listen()
        before.close()
        before.disconnected()
        val resumed = listen()
        before.disconnected()
        before.close()
        assertEquals(1, removals)
        assertEquals(0, exits)

        resumed.disconnected()
        resumed.disconnected()
        resumed.close()
        assertEquals(2, removals)
        assertEquals(1, exits)
    }

    @Test fun disconnectUnregistersBeforeTheCallbackCanRestoreAnotherSession() {
        val events = mutableListOf<String>()
        lateinit var restored: AccountExitWatch
        lateinit var original: AccountExitWatch
        original = AccountExitWatch({ events.add("remove original") }) {
            events.add("restore")
            restored = AccountExitWatch({ events.add("remove restored") }) { events.add("end") }
            original.close()
        }

        original.disconnected()
        original.disconnected()
        restored.disconnected()
        assertEquals(listOf("remove original", "restore", "remove restored", "end"), events)
    }

    @Test fun removalItselfCannotTriggerTheCancelledCallback() {
        var removals = 0
        lateinit var watch: AccountExitWatch
        watch = AccountExitWatch({
            removals++
            watch.disconnected()
        }) { error("cancelled registration fired") }
        watch.close()
        assertEquals(1, removals)
    }
}
