package com.benfach.ekdys.client

import android.content.Context
import android.os.Handler
import android.os.Looper
import android.os.ParcelFileDescriptor
import android.system.Os
import android.system.OsConstants
import io.flutter.plugin.common.MethodChannel
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors

internal class PluginRuntime(private val context: Context, private val channel: MethodChannel,
                             private val executable: () -> String?) {
    private data class Child(val pid: Int, val input: ParcelFileDescriptor.AutoCloseOutputStream,
                             val output: ParcelFileDescriptor.AutoCloseInputStream) {
        @Volatile var exited = false
    }
    private val ui = Handler(Looper.getMainLooper())
    private val writer = Executors.newSingleThreadExecutor()
    private val reader = Executors.newSingleThreadExecutor()
    private val waiter = Executors.newSingleThreadExecutor()
    private var child: Child? = null

    init {
        channel.setMethodCallHandler { call, result ->
            try {
                if (call.method == "start") {
                    check(child?.exited != false)
                    val root = call.arguments as String
                    val custody = try {
                        ApprovalCustody.channel(context, root)
                    } catch (_: Exception) {
                        result.error("gui_permission_state_unavailable", null, null)
                        return@setMethodCallHandler
                    }
                    val process = custody.use { keeper ->
                        val input = ParcelFileDescriptor.createPipe()
                        val output = ParcelFileDescriptor.createPipe()
                        try {
                            val pid = AccountTransport.spawn(requireNotNull(executable()), root, 2,
                                input[0].fd, output[1].fd, keeper.fd)
                            check(pid > 0)
                            Child(pid, ParcelFileDescriptor.AutoCloseOutputStream(input[1]),
                                ParcelFileDescriptor.AutoCloseInputStream(output[0]))
                        } catch (error: Throwable) {
                            input[1].close()
                            output[0].close()
                            throw error
                        } finally {
                            input[0].close()
                            output[1].close()
                        }
                    }
                    child?.output?.close()
                    child = process
                    result.success(process.pid)
                } else {
                    val process = requireNotNull(child)
                    val args = call.arguments as List<*>
                    require(args.size == 2 && args.first() == process.pid)
                    when (call.method) {
                        "read" -> run(reader, result) {
                            val bytes = ByteArray(32768)
                            val size = process.output.read(bytes)
                            if (size < 0) null else bytes.copyOf(size)
                        }
                        "write" -> run(writer, result) {
                            val bytes = args[1] as ByteArray
                            require(bytes.size <= 2 * 1024 * 1024)
                            process.input.write(bytes)
                            null
                        }
                        "finishInput" -> run(writer, result) { process.input.close(); null }
                        "wait" -> run(waiter, result) {
                            val clean = AccountTransport.join(process.pid)
                            process.exited = true
                            if (clean) 0 else 1
                        }
                        "stop" -> {
                            if (!process.exited) Os.kill(process.pid,
                                if (args[1] == true) OsConstants.SIGKILL else OsConstants.SIGTERM)
                            result.success(null)
                        }
                        else -> result.notImplemented()
                    }
                }
            } catch (_: Exception) {
                result.error("gui_runtime_unavailable", null, null)
            }
        }
    }

    private fun run(executor: ExecutorService, result: MethodChannel.Result, work: () -> Any?) {
        executor.execute {
            val value = runCatching(work)
            ui.post { value.fold(result::success) { result.error("gui_channel_failed", null, null) } }
        }
    }

    fun close() {
        channel.setMethodCallHandler(null)
        child?.let {
            runCatching { it.input.close() }
            if (!it.exited) runCatching { Os.kill(it.pid, OsConstants.SIGTERM) }
            runCatching { it.output.close() }
        }
        reader.shutdown()
        writer.shutdown()
        waiter.shutdown()
    }
}
