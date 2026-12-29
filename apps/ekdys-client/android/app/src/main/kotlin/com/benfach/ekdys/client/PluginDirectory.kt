package com.benfach.ekdys.client

/** Only the manifest can select a script or give numbered files meaning. */
internal class PluginDirectory<T : Any> {
    private val entries = mutableMapOf<String, T?>()
    private val packs = mutableMapOf<Long, T>()

    inline fun entry(name: String, file: () -> T?) {
        if (name != "plugin.json" && name != "plugin.js" && name != "plugin.lua") return
        // A duplicate is ambiguous only if this entry is actually selected.
        entries[name] = if (name in entries) null else file()
    }

    val manifest: T? get() = entries["plugin.json"]

    fun source(main: String) = if (main == "plugin.js" || main == "plugin.lua") entries[main] else null

    inline fun pack(name: String, count: Long, file: () -> T?) {
        val number = packName.matchEntire(name)?.groupValues?.get(1)?.toLongOrNull() ?: return
        if (number >= count) return
        require(packs.put(number, requireNotNull(file())) == null)
    }

    fun parts(count: Long): Map<Long, T> {
        require(packs.size.toLong() == count)
        return packs
    }

    companion object {
        // Only derive the filename range. The shared reader validates layout and content.
        inline fun packCount(entries: Int, pack: Long, bytes: (Int) -> Long): Long {
            require(pack > 0)
            var total = 0L
            for (index in 0 until entries) {
                val size = bytes(index)
                require(size > 0)
                total = Math.addExact(total, size)
            }
            return if (total == 0L) 0 else 1 + (total - 1) / pack
        }

        private val packName = Regex("""resources-(0|[1-9][0-9]*)\.bin""")
    }
}
