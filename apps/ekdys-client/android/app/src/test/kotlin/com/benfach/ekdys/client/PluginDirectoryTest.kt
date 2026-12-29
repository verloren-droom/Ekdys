package com.benfach.ekdys.client

import org.junit.Assert.*
import org.junit.Test

class PluginDirectoryTest {
    @Test fun unselectedScriptsAndUndeclaredPacksDoNotAffectSelection() {
        val directory = PluginDirectory<String>()
        directory.entry("plugin.lua") { null }
        directory.entry("plugin.lua") { "lua" }
        directory.entry("plugin.json") { "manifest" }
        directory.entry("plugin.js") { "js" }
        directory.entry("resources-0.bin") { error("Undeclared pack") }
        assertEquals("manifest", directory.manifest)
        assertEquals("js", directory.source("plugin.js"))
        assertNull(directory.source("plugin.lua"))
        assertNull(directory.source("plugin.json"))
        assertTrue(directory.parts(0).isEmpty())
    }

    @Test fun selectedFilesMustBeUniqueAndRegular() {
        for (name in listOf("plugin.json", "plugin.js", "plugin.lua")) {
            val directory = PluginDirectory<String>()
            directory.entry(name) { "first" }
            directory.entry(name) { "second" }
            directory.entry(name) { "third" }
            assertNull(if (name == "plugin.json") directory.manifest else directory.source(name))
            val folder = PluginDirectory<String>()
            folder.entry(name) { null }
            assertNull(if (name == "plugin.json") folder.manifest else folder.source(name))
        }
    }

    @Test fun retainOnlyCanonicalFilenamesInsideTheDeclaredRange() {
        val directory = PluginDirectory<String>()
        for (name in listOf("resources-2.bin", "resources-2.bin", "resources-00.bin",
            "resources-1.BIN", "resources-99999999999999999999.bin", "resources--1.bin")) {
            directory.pack(name, 2) { error("Unexpected file lookup") }
        }
        directory.pack("resources-1.bin", 2) { "second" }
        directory.pack("resources-0.bin", 2) { "first" }
        assertEquals(mapOf(0L to "first", 1L to "second"), directory.parts(2))
    }

    @Test fun declaredPackMustBePresentUniqueAndRegular() {
        val directory = PluginDirectory<String>()
        assertThrows(IllegalArgumentException::class.java) { directory.parts(Long.MAX_VALUE) }
        assertThrows(IllegalArgumentException::class.java) { directory.pack("resources-0.bin", 1) { null } }
        directory.pack("resources-0.bin", 1) { "first" }
        assertThrows(IllegalArgumentException::class.java) { directory.pack("resources-0.bin", 1) { "other" } }
    }

    @Test fun packCountRoundsUpWithoutAllocatingOrOverflowingOnLargeDeclarations() {
        assertEquals(0L, PluginDirectory.packCount(0, 1) { error("No entries") })
        assertEquals(1L, PluginDirectory.packCount(2, 64 * 1024) { 32 * 1024L })
        assertEquals(2L, PluginDirectory.packCount(2, 64 * 1024) { 32 * 1024L + it })
        assertEquals(Long.MAX_VALUE, PluginDirectory.packCount(1, 1) { Long.MAX_VALUE })
        assertThrows(ArithmeticException::class.java) {
            PluginDirectory.packCount(2, 1) { Long.MAX_VALUE }
        }
        assertThrows(IllegalArgumentException::class.java) { PluginDirectory.packCount(1, 0) { 1 } }
        assertThrows(IllegalArgumentException::class.java) { PluginDirectory.packCount(1, 1) { 0 } }
    }
}
