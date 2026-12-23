package com.benfach.ekdys.client

import android.content.Context
import android.os.Handler
import android.os.Looper
import android.os.ParcelFileDescriptor
import android.system.ErrnoException
import android.system.Os
import android.system.OsConstants
import io.flutter.plugin.common.MethodChannel
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors

internal class PluginRuntime(private val context: Context, private val channel: MethodChannel,
                             private val executable: () -> String?) {
    private data class Child(val pid: Int, val input: ParcelFileDescriptor.AutoCloseOutputStream,
                             val output: ParcelFileDescriptor.AutoCloseInputStream) {
        @Volatile var exitCode: Int? = null
            private set
        var waiting: MethodChannel.Result? = null

        fun collect(): Int {
            val observed = AccountTransport.awaitExit(pid)
            return synchronized(this) {
                if (!observed && exitCode == null) {
                    // A failed waitid observation does not end ownership of the child.
                    runCatching { stop(OsConstants.SIGKILL) }
                }
                val result = AccountTransport.collectExit(pid)
                exitCode = result
                result
            }
        }

        @Synchronized
        fun stop(signal: Int) {
            if (exitCode == null) {
                try {
                    Os.kill(pid, signal)
                } catch (error: ErrnoException) {
                    if (error.errno != OsConstants.ESRCH) throw error
                }
            }
        }
    }
    private val ui = Handler(Looper.getMainLooper())
    private val writer = Executors.newSingleThreadExecutor()
    private val reader = Executors.newSingleThreadExecutor()
    private val waiter = Executors.newSingleThreadExecutor()
    private var child: Child? = null
    private var lease = 0L
    private var closed = false

    init {
        channel.setMethodCallHandler { call, result ->
            try {
                if (call.method == "launchInfo") {
                    val path = if (!closed && AccountTransport.available) executable() else null
                    if (path == null) {
                        result.error("gui_runtime_unavailable", null, null)
                    } else {
                        result.success(listOf(path, "owned"))
                    }
                } else if (call.method == "start") {
                    check(!closed && lease < Long.MAX_VALUE)
                    check(child?.let { it.exitCode == null } != true)
                    val root = call.arguments as String
                    val custody = try {
                        ApprovalCustody.channel(context, root)
                    } catch (_: Exception) {
                        result.error("gui_permission_state_unavailable", null, null)
                        return@setMethodCallHandler
                    }
                    val process = try {
                        startProcess(root, custody)
                    } finally {
                        runCatching { custody.close() }
                    }
                    observe(process)
                    lease++
                    result.success(listOf(process.pid, lease))
                } else {
                    val process = requireNotNull(child)
                    val args = call.arguments as List<*>
                    require(args.size == 2)
                    val owner = args.first()
                    require(owner == lease || (owner is Int && owner.toLong() == lease))
                    when (call.method) {
                        "read" -> run(process, reader, result) {
                            val bytes = ByteArray(32768)
                            try {
                                val size = process.output.read(bytes)
                                if (size < 0) null else bytes.copyOf(size)
                            } finally {
                                bytes.fill(0)
                            }
                        }
                        "write" -> run(process, writer, result) {
                            val bytes = args[1] as ByteArray
                            try {
                                require(bytes.size <= 2 * 1024 * 1024)
                                process.input.write(bytes)
                            } finally {
                                bytes.fill(0)
                            }
                            null
                        }
                        "finishInput" -> run(process, writer, result) { process.input.close(); null }
                        "wait" -> {
                            val code = process.exitCode
                            if (code != null) reportExit(result, code)
                            else {
                                check(process.waiting == null)
                                process.waiting = result
                            }
                        }
                        "stop" -> {
                            process.stop(if (args[1] == true) OsConstants.SIGKILL else OsConstants.SIGTERM)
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

    private fun startProcess(root: String, keeper: ParcelFileDescriptor): Child {
        val (childInput, parentInput) = ParcelFileDescriptor.createPipe()
        try {
            val (parentOutput, childOutput) = ParcelFileDescriptor.createPipe()
            try {
                val pid = AccountTransport.spawn(requireNotNull(executable()), root, 2,
                    childInput.fd, childOutput.fd, keeper.fd)
                if (pid > 0) {
                    return Child(pid, ParcelFileDescriptor.AutoCloseOutputStream(parentInput),
                        ParcelFileDescriptor.AutoCloseInputStream(parentOutput))
                }
                error("CLI start failed")
            } catch (error: Throwable) {
                runCatching { parentOutput.close() }
                throw error
            } finally {
                runCatching { childOutput.close() }
            }
        } catch (error: Throwable) {
            runCatching { parentInput.close() }
            throw error
        } finally {
            runCatching { childInput.close() }
        }
    }

    private fun observe(process: Child) {
        child?.let {
            runCatching { it.input.close() }
            runCatching { it.output.close() }
        }
        child = process
        // Reap even when Flutter closes its engine before asking for exitCode.
        // waitid leaves the PID owned until collect serializes waitpid with stop.
        waiter.execute {
            val exit = process.collect()
            ui.post {
                if (!closed) process.waiting?.let { reportExit(it, exit) }
                process.waiting = null
            }
        }
    }

    private fun run(process: Child, executor: ExecutorService, result: MethodChannel.Result, work: () -> Any?) {
        executor.execute {
            val value = runCatching(work)
            ui.post {
                try {
                    if (closed) return@post
                    if (child === process && value.isSuccess) result.success(value.getOrNull())
                    else result.error("gui_channel_failed", null, null)
                } finally {
                    (value.getOrNull() as? ByteArray)?.fill(0)
                }
            }
        }
    }

    private fun reportExit(reply: MethodChannel.Result, status: Int) {
        if (status >= 0) reply.success(status)
        else reply.error("gui_cleanup_failed", null, null)
    }

    fun close() {
        if (closed) return
        closed = true
        channel.setMethodCallHandler(null)
        child?.let {
            it.waiting = null
            runCatching { it.stop(OsConstants.SIGKILL) }
            runCatching { it.input.close() }
            runCatching { it.output.close() }
        }
        child = null
        reader.shutdown()
        writer.shutdown()
        waiter.shutdown()
    }
}
