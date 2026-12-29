package com.benfach.ekdys.client

import android.app.AlertDialog
import android.content.Context
import android.content.res.ColorStateList
import android.content.res.Configuration
import android.graphics.Color
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.graphics.drawable.StateListDrawable
import android.graphics.Typeface
import android.os.Handler
import android.os.Looper
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.text.InputFilter
import android.text.InputType
import android.text.TextWatcher
import android.text.Editable
import android.text.TextUtils
import android.view.Gravity
import android.view.View
import android.view.WindowManager
import android.view.accessibility.AccessibilityNodeInfo
import android.view.inputmethod.InputMethodManager
import android.view.inputmethod.EditorInfo
import android.widget.Button
import android.widget.EditText
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import io.flutter.plugin.common.JSONUtil
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel
import java.security.MessageDigest
import java.security.KeyStore
import java.util.concurrent.CompletableFuture
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import javax.crypto.KeyGenerator
import javax.crypto.Mac
import javax.crypto.SecretKey
import org.json.JSONObject

/** Only the native account UI receives secrets. The CLI owns server selection and authentication. */
internal class AccountLogin(
    private val activity: MainActivity,
    private val channel: MethodChannel,
    private val executable: () -> String?,
) {
    private data class DirectoryIdentity(val authority: String, val deployment: String)

    private val io = Executors.newSingleThreadExecutor()
    private val ui = Handler(Looper.getMainLooper())
    private val savedAccount = SavedAccount(activity)
    @Volatile private var generation = Any()
    @Volatile private var session: AndroidAccountSession? = null
    @Volatile private var participant: Participant? = null
    private var pending: MethodChannel.Result? = null
    private val available: Boolean
        get() = executable() != null && AccountTransport.available
    private var dialog: AlertDialog? = null
    private var errorDialog: AlertDialog? = null
    private var privateDialog = false
    var screenPrivacyEnabled = false
        set(value) {
            field = value
            dialog?.let(::applyDialogPrivacy)
            errorDialog?.let(::applyDialogPrivacy)
        }
    private var attempt: Int? = null
    private var user: String? = null
    private var directory: DirectoryIdentity? = null
    private class Administrator(val user: String, val token: String, val digest: String, val profile: String, val library: String?)
    private class Participant(val session: AndroidAccountSession) {
        var sequence = 0 // Accessed only by the account I/O executor.
    }
    private var administrator: Administrator? = null
    private var sequence = 0
    private var signInDigest: String? = null
    private var pendingRegistration: Pair<String, String>? = null
    private var exitWatch: AccountExitWatch? = null
    private data class Recovery(val digest: String, val user: String, val token: String)
    private var recovery: Recovery? = null
    private val retainedAccounts = mutableListOf<Recovery>()
    private data class PreviousAccount(
        val attempt: Int, val generation: Any, val session: AndroidAccountSession?,
        val user: String?, val directory: DirectoryIdentity?, val sequence: Int,
        val digest: String?, val administrator: Administrator?,
        val participant: Participant?, val recovery: Recovery?,
    )
    private var previousAccount: PreviousAccount? = null
    private val mailboxLocal = Regex("[A-Za-z0-9.!#\$%&'*+/=?^_`{|}~-]{1,64}")
    private val mailboxDomainLabel = Regex("[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?")
    private fun validMailbox(value: String): Boolean {
        if (value.length > 254) return false
        val parts = value.split('@')
        if (parts.size != 2) return false
        val (local, domain) = parts
        return local.matches(mailboxLocal) && !local.startsWith('.') && !local.endsWith('.') &&
            ".." !in local && domain.split('.').all(mailboxDomainLabel::matches)
    }
    private val accountId = Regex("user:[0-9a-f]{32}")

    private fun validUserPassword(value: String): Boolean {
        val bytes = value.toByteArray(Charsets.UTF_8)
        return try {
            value.codePointCount(0, value.length) >= 8 && bytes.size <= 64 &&
                value.codePoints().noneMatch(::invalidPasswordCodePoint)
        } finally {
            bytes.fill(0)
        }
    }

    private fun invalidPasswordCodePoint(point: Int): Boolean = when (point) {
        0x00ad, 0x034f, 0x061c, in 0x115f..0x1160, in 0x17b4..0x17b5,
        in 0x180b..0x180f, in 0x200b..0x200f, in 0x2028..0x202e, in 0x2060..0x206f,
        0x2800, 0x3164, in 0xd800..0xf8ff, in 0xfe00..0xfe0f, 0xfeff,
        0xffa0, in 0xfff0..0xffff, in 0x13430..0x13455, in 0x1bca0..0x1bca3,
        in 0x1d173..0x1d17a, in 0xe0000..0xe0fff, in 0xf0000..0x10ffff -> true
        else -> Character.isSpaceChar(point) || Character.isWhitespace(point) ||
            Character.isISOControl(point) || (point and 0xfffe) == 0xfffe
    }

    init {
        channel.setMethodCallHandler(::handle)
    }

    private fun MethodCall.field(key: String): String {
        val value = requireNotNull(argument<String>(key))
        require(value.length in 1..4096 && '\u0000' !in value)
        return value
    }

    private fun MethodCall.digest(key: String): String =
        field(key).also { require(it.matches(Regex("[0-9a-f]{64}"))) }

    private fun failure(result: MethodChannel.Result, code: String = "account_connection_failed") {
        result.error(code, null, null)
    }

    private fun complete(token: Any, result: Any? = null, error: String? = null) {
        if (generation != token) return
        val callback = pending ?: return
        pending = null
        if (error == null) callback.success(result) else failure(callback, error)
    }

    fun handle(call: MethodCall, result: MethodChannel.Result) {
        try {
            when (call.method) {
                "capabilities" -> result.success(
                    if (available) listOf(
                        "ordinarySignIn", "administratorSignIn", "accountEmail",
                        "accountWorkspace", "keepSessionWhenHidden",
                    ) else emptyList<String>(),
                )
                "signInAdministrator" -> switchableSignIn(call, result, management = true)
                "resumeAdministrator" -> signIn(call, result, restoring = true, management = true)
                "manageAdministrator" -> manage(call, result, logout = false)
                "signIn" -> switchableSignIn(call, result)
                "resume" -> signIn(call, result, restoring = true)
                "forgetLogin" -> io.execute {
                    val removed = savedAccount.remove()
                    ui.post { if (removed) result.success(null) else failure(result, "account_storage_failed") }
                }
                "forgetRecentLogin" -> {
                    val id = call.field("id")
                    val digest = call.digest("digest")
                    retainedAccounts.removeAll { it.user == id && it.digest == digest }
                    result.success(null)
                }
                "changePassword" -> changePassword(call, result)
                "checkSession" -> accountCommand(AccountCommand.CHECK, result)
                "signOut" -> if (administrator == null) accountCommand(AccountCommand.LOGOUT, result)
                             else manage(call, result, logout = true)
                "profile" -> accountCommand(AccountCommand.PROFILE, result)
                "workspace" -> {
                    val fields = requireNotNull(call.arguments as? Map<*, *>)
                    require(fields.keys == setOf("attempt", "request") && fields["attempt"] == attempt)
                    val request = requireNotNull(call.argument<Map<String, Any?>>("request"))
                    val owner = administrator
                    if (owner == null) accountCommand(AccountCommand.WORKSPACE, result, workspace = JSONObject(request))
                    else participantWorkspace(owner, JSONObject(request), result)
                }
                "setNickname" -> {
                    check(administrator == null)
                    val nickname = requireNotNull(call.arguments as? String)
                    require(nickname.toByteArray(Charsets.UTF_8).size <= 128)
                    accountCommand(AccountCommand.SET_NICKNAME, result, nickname = nickname)
                }
                "announcement" -> {
                    val poll = requireNotNull(call.arguments as? Map<*, *>)
                    val required = setOf("ack", "showing")
                    require(poll.keys.containsAll(required) && required.map(poll::get).all {
                        it == null || (it is String && decodeHex(it, 16) != null)
                    })
                    val request = JSONObject().put("ack", poll["ack"] ?: JSONObject.NULL)
                        .put("showing", poll["showing"] ?: JSONObject.NULL)
                    if (poll.size != 2) {
                        require(poll.size == 3 && poll["ack"] == null && poll["showing"] == null)
                        val history = requireNotNull(poll["history"] as? Map<*, *>)
                        val rule = history["rule"]
                        require(history.keys == setOf("rule") &&
                            (rule == null || (rule is String && decodeHex(rule, 16) != null)))
                        request.put("history", JSONObject().put("rule", rule ?: JSONObject.NULL))
                    }
                    accountCommand(AccountCommand.ANNOUNCEMENT, result, poll = request)
                }
                "withdrawAvatar" -> {
                    check(administrator == null)
                    val id = call.arguments as String
                    require(id.matches(Regex("[0-9a-f]{32}")))
                    accountCommand(AccountCommand.WITHDRAW_AVATAR,result,submission=id)
                }
                "setAvatar" -> {
                    check(administrator == null)
                    val pixels = call.arguments as? ByteArray
                    require(pixels != null && AndroidAccountSession.acceptsAvatar(pixels.size))
                    accountCommand(AccountCommand.SET_AVATAR, result, pixels)
                }
                "cancel" -> {
                    retirePrevious()
                    cancel(result)
                }
                else -> result.notImplemented()
            }
        } catch (_: Exception) {
            if (pending === result) cancel() else failure(result)
        }
    }

    private fun begin(result: MethodChannel.Result): Any {
        check(pending == null && attempt == null && available && AccountTransport.protectInput())
        pending = result
        return Any().also { generation = it }
    }

    private fun input(
        context: Context, label: String, secret: Boolean, limit: Int,
    ) = EditText(context).apply {
        hint = label
        id = View.generateViewId()
        filters = arrayOf(InputFilter.LengthFilter(limit))
        setSingleLine(true)
        inputType = InputType.TYPE_CLASS_TEXT or when {
            secret -> InputType.TYPE_TEXT_VARIATION_PASSWORD
            else -> InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
        }
        if (secret) {
            isSaveEnabled = false
            if (android.os.Build.VERSION.SDK_INT >= 26) {
                importantForAutofill = View.IMPORTANT_FOR_AUTOFILL_NO
            }
        }
        imeOptions = EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING or EditorInfo.IME_FLAG_NO_EXTRACT_UI
    }

    private fun showPrompt(
        builder: AlertDialog.Builder, inputs: List<EditText>, sensitive: Boolean = false,
    ): AlertDialog {
        val alert = builder.create()
        alert.setOnDismissListener {
            inputs.forEach { it.text.clear() }
            if (dialog === alert) dialog = null
        }
        dialog = alert
        privateDialog = sensitive
        applyDialogPrivacy(alert)
        alert.show()
        applyDialogPrivacy(alert)
        return alert
    }

    private fun applyDialogPrivacy(alert: AlertDialog) {
        val window = alert.window ?: return
        val flag = WindowManager.LayoutParams.FLAG_SECURE
        if (screenPrivacyEnabled || privateDialog) window.addFlags(flag) else window.clearFlags(flag)
    }

    private fun showAccountError(call: MethodCall, message: String, field: EditText? = null) {
        if (errorDialog?.isShowing == true) {
            errorDialog?.setMessage(message)
            return
        }
        val alert = AlertDialog.Builder(dialog?.context ?: activity)
            .setTitle(call.field("title"))
            .setMessage(message)
            .setPositiveButton(call.field("cancel"), null)
            .create()
        errorDialog = alert
        alert.setOnDismissListener {
            if (errorDialog === alert) errorDialog = null
            field?.requestFocus()
        }
        applyDialogPrivacy(alert)
        alert.show()
        applyDialogPrivacy(alert)
    }

    private fun submitPrompt(token: Any, action: () -> Unit) {
        if (generation != token) return
        try {
            action()
        } catch (_: Exception) {
            complete(token, error = "account_connection_failed")
        }
    }

    private fun dp(value: Int) = (value * activity.resources.displayMetrics.density + 0.5f).toInt()

    private enum class AccountPage { LOGIN, REGISTRATION, RECOVERY }

    private data class AccountColors(
        val surface: Int, val field: Int, val text: Int, val secondary: Int,
        val outline: Int, val tabTrack: Int, val accent: Int, val onAccent: Int,
        val disabled: Int,
    )

    private fun accountColors(dark: Boolean): AccountColors =
        if (dark) AccountColors(
            0xff202124.toInt(), 0xff27282c.toInt(), 0xfff3f4f6.toInt(), 0xffb7bbc4.toInt(),
            0xff626671.toInt(), 0xff2d2f35.toInt(), 0xff8bb9ff.toInt(), 0xff102744.toInt(),
            0xff3b3e46.toInt(),
        ) else AccountColors(
            0xfffbfcfe.toInt(), Color.WHITE, 0xff19212e.toInt(), 0xff545f70.toInt(),
            0xff848e9e.toInt(), 0xffe9edf4.toInt(), 0xff155dc0.toInt(), Color.WHITE,
            0xffe3e7ef.toInt(),
        )

    private fun accountShape(color: Int, radius: Int) = GradientDrawable().apply {
        setColor(color)
        cornerRadius = dp(radius).toFloat()
    }

    private fun accountButton(
        context: Context, colors: AccountColors, label: String, primary: Boolean = false,
    ) = TextView(context).apply {
        text = label
        textSize = if (primary) 16f else 14f
        minHeight = dp(48)
        setPaddingRelative(dp(6), dp(5), dp(6), dp(5))
        gravity = Gravity.CENTER
        setTypeface(typeface, Typeface.BOLD)
        maxLines = 2
        ellipsize = TextUtils.TruncateAt.END
        isFocusable = true
        isClickable = true
        setAccessibilityDelegate(object : View.AccessibilityDelegate() {
            override fun onInitializeAccessibilityNodeInfo(host: View, info: AccessibilityNodeInfo) {
                super.onInitializeAccessibilityNodeInfo(host, info)
                info.className = Button::class.java.name
            }
        })
        setTextColor(ColorStateList(
            arrayOf(intArrayOf(-android.R.attr.state_enabled), intArrayOf()),
            intArrayOf(colors.secondary, if (primary) colors.onAccent else colors.text),
        ))
        val surface = if (primary) StateListDrawable().apply {
            addState(intArrayOf(-android.R.attr.state_enabled), accountShape(colors.disabled, 9))
            addState(intArrayOf(), accountShape(colors.accent, 9))
        } else accountShape(Color.TRANSPARENT, 9)
        background = RippleDrawable(
            ColorStateList.valueOf((colors.text and 0xffffff) or 0x20000000),
            surface,
            accountShape(Color.WHITE, 9),
        )
    }

    private data class EmailSettings(
        val labels: Map<String, String>, val profile: String, val digest: String, val deployment: String,
        val available: Boolean, val configured: Boolean, val approvalRequired: Boolean,
    ) {
        companion object {
            val labelKeys = setOf(
                "mailbox", "registrationCode", "recoveryCode", "send", "sendApplication", "approvalRetry", "codeExpires", "deliveryUnknown",
                "recoveryDelivery", "verificationRetry", "registrationEnded", "recoveryEnded", "registrationFailed",
                "recoveryFailed", "registrationUnknown", "recoveryUnknown", "registrationSent", "created", "recovered",
                "pending-approval", "approved", "rejected", "not-submitted", "email-unavailable", "mail-not-configured", "email-route-unavailable", "mailbox-in-use", "invalid", "confirm",
                "newPassword", "repeatPassword", "invalidPassword", "passwordMismatch", "waitingApproval",
            )
        }
    }

    private fun signInPrompt(
        call: MethodCall, token: Any, initialAccount: String, mail: EmailSettings?,
        submit: (String, String) -> Unit,
    ) {
        val dark = call.argument<Boolean>("darkAppearance")
            ?: (activity.resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK ==
                Configuration.UI_MODE_NIGHT_YES)
        val builder = AlertDialog.Builder(activity, if (dark) R.style.AccountDialogDark else R.style.AccountDialogLight)
        val context = builder.context
        val colors = accountColors(dark)
        val layout = LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            setPaddingRelative(dp(16), dp(20), dp(16), dp(10))
            isFocusableInTouchMode = true
        }
        fun add(view: View, top: Int) {
            layout.addView(view, LinearLayout.LayoutParams(-1, -2).apply { topMargin = dp(top) })
        }
        fun email(key: String) = mail?.labels?.get(key).orEmpty()
        fun nameField(label: String, initial: String) = input(context, label, false, 254).apply {
            setText(initial)
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_EMAIL_ADDRESS
            isSaveEnabled = false
        }
        add(accountHeader(context, colors, call.field("title"), call.field("origin")), 0)
        val tabs = if (mail == null) emptyList() else listOf("submit", "register", "forgotPassword")
            .map { key ->
                accountButton(context, colors, call.field(key)).apply {
                    background = StateListDrawable().apply {
                        addState(intArrayOf(android.R.attr.state_selected), accountShape(colors.accent, 7))
                        addState(intArrayOf(), accountShape(Color.TRANSPARENT, 7))
                    }
                    setTextColor(ColorStateList(
                        arrayOf(intArrayOf(-android.R.attr.state_enabled), intArrayOf(android.R.attr.state_selected), intArrayOf()),
                        intArrayOf(colors.secondary, colors.onAccent, colors.text),
                    ))
                }
            }
        if (tabs.isNotEmpty()) {
            add(LinearLayout(context).apply {
                background = accountShape(colors.tabTrack, 10)
                setPadding(dp(3), dp(3), dp(3), dp(3))
                tabs.forEach { addView(it, LinearLayout.LayoutParams(0, -2, 1f)) }
            }, 16)
        }

        val account = nameField(call.field("id"), initialAccount)
        val password = input(context, call.field("password"), true, 64)
        val pendingMailbox = pendingRegistration?.takeIf { it.first == mail?.digest }?.second
        val mailbox = nameField(email("mailbox"), pendingMailbox ?: initialAccount.takeIf(::validMailbox).orEmpty())
        val code = input(context, email("registrationCode"), true, 16)
        val chosen = input(context, email("newPassword"), true, 64)
        val repeated = input(context, email("repeatPassword"), true, 64)
        val send = accountButton(context, colors, email("send")).apply {
            fontFeatureSettings = "tnum"
            background = StateListDrawable().apply {
                addState(intArrayOf(-android.R.attr.state_enabled), accountShape(colors.disabled, 9))
                addState(intArrayOf(), accountShape(colors.tabTrack, 9))
            }
        }
        val inputs = if (mail == null) listOf(account, password) else listOf(account, password, mailbox, code, chosen, repeated)
        inputs.forEach {
            styleAccountInput(it, colors.accent, colors.outline, colors.field)
            it.setTextColor(colors.text)
            it.setHintTextColor(colors.secondary)
        }
        val passwordRow = SecretInputRow(password, call)
        val codeInputRow = SecretInputRow(code, call)
        val chosenRow = SecretInputRow(chosen, call)
        val repeatedRow = SecretInputRow(repeated, call)
        val secretRows = listOf(passwordRow, codeInputRow, chosenRow, repeatedRow)
        val codeRow = LinearLayout(context).apply {
            gravity = Gravity.CENTER_VERTICAL
            addView(codeInputRow, LinearLayout.LayoutParams(0, -2, 1f).apply { marginEnd = dp(6) })
            addView(send, LinearLayout.LayoutParams(0, -2, .65f))
        }
        val loginRows = listOf(account, passwordRow)
        val emailRows = listOf(mailbox, codeRow, chosenRow, repeatedRow)
        loginRows.forEach { add(it, 12) }
        if (mail != null) emailRows.take(2).forEach { add(it, 12) }

        val message = TextView(context).apply {
            textSize = 14f
            setTextColor(colors.text)
            setPaddingRelative(dp(12), dp(8), dp(12), dp(8))
            background = accountShape(colors.tabTrack, 9).apply { setStroke(dp(1), colors.accent) }
            accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE
        }
        add(message, 10)
        if (mail != null) emailRows.drop(2).forEach { add(it, 12) }
        val primary = accountButton(context, colors, call.field("submit"), primary = true)
        val cancelButton = accountButton(context, colors, call.field("cancel"))
        add(primary, 16)
        add(cancelButton, 6)

        var page = AccountPage.LOGIN
        var registration = pendingMailbox?.let { it to "pending-approval" }
        var busy = false
        var submitting = false
        var codeReply: CompletableFuture<Pair<String, String?>?>? = null
        var cooldownUntil = 0L
        var mailConfigured = mail?.configured == true
        fun mailboxAddress(): String? {
            val entered = mailbox.text.toString().trim()
            return if (validMailbox(entered)) entered.substringBeforeLast('@') + "@" +
                entered.substringAfterLast('@').lowercase() else null
        }
        fun registrationState() = registration?.takeIf { it.first == mailboxAddress() }?.second
        fun checkingApproval() = page == AccountPage.REGISTRATION && registrationState() == "pending-approval"
        fun requestingApproval() = page == AccountPage.REGISTRATION &&
            mail?.approvalRequired == true && registrationState() == null
        fun registrationNotice() = when (val state = registrationState()) {
            "approved" -> if (mailConfigured) email(state) else email(state) + "\n" + email("mail-not-configured")
            null -> if (mailConfigured || requestingApproval()) "" else email("mail-not-configured")
            else -> email(state)
        }
        fun remainingSeconds() =
            ((cooldownUntil - System.nanoTime()).coerceAtLeast(0) + 999_999_999) / 1_000_000_000
        fun canRequest() = mail?.available == true && mailboxAddress() != null &&
            (mailConfigured || requestingApproval() || checkingApproval()) && !busy && remainingSeconds() == 0L &&
            !(page == AccountPage.REGISTRATION &&
                (registrationState() == "rejected" || registrationState() == "mailbox-in-use"))
        fun codeInput(): String? {
            val raw = code.text.toString().trim()
            if (page == AccountPage.RECOVERY) {
                val entered = raw.uppercase()
                return entered.takeIf { raw.all { it.code < 128 } && it.length == 16 &&
                    it.all { character -> character in "ABCDEFGHJKLMNPQRSTUVWXYZ23456789" } }
            }
            return raw.takeIf { it.length == 8 && it.all { character -> character in '0'..'9' } }
        }
        fun updateSendTitle() {
            val remaining = remainingSeconds()
            if (remaining > 0) {
                val time = "${remaining / 60}:${(remaining % 60).toString().padStart(2, '0')}"
                send.text = email("codeExpires").replace("{time}", time)
            } else {
                send.text = email(when {
                    checkingApproval() -> "waitingApproval"
                    requestingApproval() -> "sendApplication"
                    else -> "send"
                })
            }
        }

        var visible = false
        var approvalPoll: Runnable? = null
        var approvalScheduled = false
        var approvalDelay = 8000L
        fun updateApprovalTimer() {
            val poll = approvalPoll ?: return
            if (visible && checkingApproval() && canRequest()) {
                if (!approvalScheduled) approvalScheduled = ui.postDelayed(poll, approvalDelay)
            } else if (approvalScheduled) {
                ui.removeCallbacks(poll)
                approvalScheduled = false
            }
        }
        fun render() {
            updateApprovalTimer()
            loginRows.forEach { it.visibility = if (page == AccountPage.LOGIN) View.VISIBLE else View.GONE }
            emailRows.forEach {
                it.visibility = if (page != AccountPage.LOGIN) View.VISIBLE else View.GONE
            }
            tabs.forEachIndexed { index, tab ->
                val selected = page.ordinal == index
                tab.isSelected = selected
                tab.isEnabled = !busy
            }
            message.visibility = if (message.text.isEmpty()) View.GONE else View.VISIBLE
            val newPassword = chosen.text.toString()
            val ready = codeReply != null && remainingSeconds() > 0 && codeInput() != null &&
                validUserPassword(newPassword) && repeated.text.toString() == newPassword
            when (page) {
                AccountPage.LOGIN -> {
                    primary.text = call.field("submit")
                    primary.isEnabled = account.text.isNotBlank() && password.text.isNotEmpty()
                }
                AccountPage.REGISTRATION -> {
                    primary.text = call.field("register")
                    primary.isEnabled = ready
                }
                AccountPage.RECOVERY -> {
                    primary.text = email("confirm")
                    primary.isEnabled = ready
                }
            }
            code.hint = email(if (page == AccountPage.RECOVERY) "recoveryCode" else "registrationCode")
            updateSendTitle()
            send.isEnabled = canRequest() && !checkingApproval()
            mailbox.isEnabled = mail?.available == true && !busy
            code.isEnabled = codeReply != null
            val canEnterPassword = (page == AccountPage.RECOVERY && mail?.available == true) || codeReply != null
            chosen.isEnabled = canEnterPassword
            repeated.isEnabled = canEnterPassword
            secretRows.forEach { it.syncEnabled() }
            cancelButton.isEnabled = !submitting
        }
        fun switch(next: AccountPage, notice: String = "") {
            val keyboard = context.getSystemService(InputMethodManager::class.java)
            keyboard?.hideSoftInputFromWindow(layout.windowToken, 0)
            page = next
            secretRows.forEach { it.mask() }
            listOf(password, code, chosen, repeated).forEach { it.text.clear() }
            message.text = notice.ifEmpty {
                when {
                    page == AccountPage.LOGIN -> ""
                    mail?.available != true -> email("email-route-unavailable")
                    page == AccountPage.REGISTRATION -> registrationNotice()
                    !mailConfigured -> email("mail-not-configured")
                    else -> ""
                }
            }
            render()
            layout.requestFocus()
            (layout.parent as? ScrollView)?.scrollTo(0, 0)
        }

        val updateCooldown = object : Runnable {
            override fun run() {
                if (!visible || generation != token) return
                if (remainingSeconds() > 0) {
                    updateSendTitle()
                    ui.postDelayed(this, 1000)
                } else {
                    codeReply?.complete(null)
                    codeReply = null
                    render()
                }
            }
        }
        render()
        val scroll = object : ScrollView(context) {
            override fun onVisibilityAggregated(isVisible: Boolean) {
                super.onVisibilityAggregated(isVisible)
                if (visible == isVisible) return
                visible = isVisible
                updateApprovalTimer()
                // The I/O request keeps the original deadline while the form is hidden.
                if (!visible) ui.removeCallbacks(updateCooldown)
                else if (cooldownUntil != 0L) updateCooldown.run()
            }
        }.apply {
            isFillViewport = true
            addView(layout)
        }
        builder.setView(scroll)
        val alert = showPrompt(builder, inputs)
        alert.window?.let { window ->
            window.setBackgroundDrawable(accountShape(colors.surface, 22))
            window.setDimAmount(.58f)
            // The resource configuration width is measured with system bars
            // accounted for. Leave a 16 dp gutter on each side of a phone.
            val available = activity.resources.configuration.screenWidthDp
            window.setLayout(dp((available - 32).coerceIn(1, 420)), -2)
            window.setSoftInputMode(
                WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE or
                    WindowManager.LayoutParams.SOFT_INPUT_STATE_ALWAYS_HIDDEN,
            )
        }
        layout.requestFocus()
        tabs.forEachIndexed { index, tab ->
            tab.setOnClickListener { if (!busy && page.ordinal != index) switch(AccountPage.entries[index]) }
        }
        cancelButton.setOnClickListener { if (!submitting) alert.dismiss() }
        inputs.forEach { field ->
            field.addTextChangedListener(object : TextWatcher {
                override fun beforeTextChanged(value: CharSequence?, start: Int, count: Int, after: Int) {}
                override fun onTextChanged(value: CharSequence?, start: Int, before: Int, count: Int) {
                    if (field === mailbox && !busy && page == AccountPage.REGISTRATION) {
                        message.text = registrationNotice()
                    }
                    render()
                }
                override fun afterTextChanged(value: Editable?) {}
            })
        }

        fun requestMail(query: Boolean) {
            val settings = mail ?: return
            if (!canRequest() || page == AccountPage.LOGIN) return
            val address = mailboxAddress() ?: return
            val recovery = page == AccountPage.RECOVERY
            if (query != checkingApproval()) return
            val apply = !query && requestingApproval()
            cooldownUntil = 0
            busy = true
            if (!query) message.text = ""
            render()
            io.execute {
                var submitted = false
                var answer: Pair<String, String?>? = null
                val outcome = runCatching {
                    val active = open(token, settings.digest, AccountOperation.REGISTRATION)
                    try {
                        val request = JSONObject().put("profile", settings.profile)
                            .put("connectionSha256", settings.digest).put("mailbox", address).put("query", query)
                            .put("recover", recovery).put("proof", registrationProof(settings.deployment, address))
                        if (apply) request.put("apply", true)
                        val receipt = active.register(request, { prompt, deadline ->
                            val awaiting = CompletableFuture<Pair<String, String?>?>()
                            ui.post {
                                if (generation != token || dialog !== alert) {
                                    awaiting.complete(null)
                                } else {
                                    if (!recovery) registration = address to "approved"
                                    cooldownUntil = deadline
                                    ui.removeCallbacks(updateCooldown)
                                    codeReply = awaiting
                                    submitting = false
                                    alert.setCancelable(true)
                                    val promptMessage = email(when (prompt) {
                                        RegistrationCodePrompt.RETRY -> "verificationRetry"
                                        RegistrationCodePrompt.SENT -> if (recovery) "recoveryDelivery" else "registrationSent"
                                        RegistrationCodePrompt.DELIVERY_UNKNOWN -> if (recovery) "recoveryDelivery" else "deliveryUnknown"
                                    })
                                    message.text = if (prompt == RegistrationCodePrompt.RETRY) "" else promptMessage
                                    render()
                                    if (visible) ui.postDelayed(updateCooldown, 1000)
                                    if (prompt == RegistrationCodePrompt.RETRY) {
                                        showAccountError(call, promptMessage, code)
                                    } else code.requestFocus()
                                }
                            }
                            answer = try {
                                awaiting.get((deadline - System.nanoTime()).coerceAtLeast(0), TimeUnit.NANOSECONDS)
                            } catch (_: java.util.concurrent.TimeoutException) {
                                awaiting.complete(null)
                                null
                            }
                            answer?.first
                        }, { answer != null }, { submitted = true }, newPassword = { answer?.second })
                        val joined = active.join()
                        if (session === active) session = null
                        require(receipt == null || joined)
                        val completed = submitted && receipt != null && receipt.optString("role") == "user" &&
                            receipt.optString("id").matches(accountId) &&
                            if (recovery) {
                                receipt.length() == 5 && decodeHex(receipt.optString("password"), 32) != null
                            } else {
                                receipt.length() == 4 && !receipt.has("password")
                            }
                        answer = null
                        completed to receipt?.takeIf { it.length() == 1 }?.optString("state")
                    } finally {
                        if (session === active) release(active)
                    }
                }
                ui.post {
                    if (generation != token || dialog !== alert) return@post
                    codeReply?.complete(null)
                    codeReply = null
                    val terminal = outcome.getOrNull()
                    if (terminal?.first == true) {
                        cooldownUntil = 0
                        ui.removeCallbacks(updateCooldown)
                        if (!recovery) {
                            pendingRegistration = null
                            registration = null
                        }
                        busy = false
                        submitting = false
                        alert.setCancelable(true)
                        account.setText(address)
                        switch(AccountPage.LOGIN, email(if (recovery) "recovered" else "created"))
                        password.requestFocus()
                        return@post
                    }
                    busy = false
                    submitting = false
                    alert.setCancelable(true)
                    val status = when (val state = terminal?.second) {
                        "pending-approval", "approved", "rejected" -> {
                            registration = address to state
                            pendingRegistration = if (state == "pending-approval") settings.digest to address else null
                            state
                        }
                        "not-submitted" -> {
                            pendingRegistration = null
                            registration = null
                            state
                        }
                        "mail-not-configured" -> {
                            mailConfigured = false
                            state
                        }
                        "email-unavailable" -> state
                        "mailbox-in-use" -> {
                            registration = address to state
                            pendingRegistration = null
                            cooldownUntil = 0
                            ui.removeCallbacks(updateCooldown)
                            state
                        }
                        "verification-ended" -> if (recovery) "recoveryEnded" else "registrationEnded"
                        else -> if (cooldownUntil != 0L && remainingSeconds() == 0L) {
                            if (recovery) "recoveryEnded" else "registrationEnded"
                        } else if (submitted) {
                            if (recovery) "recoveryUnknown" else "registrationUnknown"
                        } else if (recovery) "recoveryFailed" else "registrationFailed"
                    }
                    val failure = status !in setOf("pending-approval", "approved", "rejected", "not-submitted")
                    if (query) {
                        approvalDelay = when {
                            failure -> (approvalDelay * 2).coerceAtMost(60000L)
                            status == "pending-approval" -> (approvalDelay * 2).coerceAtMost(30000L)
                            else -> 8000L
                        }
                        val next = when {
                            failure -> email("approvalRetry")
                            status == "approved" -> registrationNotice()
                            else -> email(status)
                        }
                        if (message.text.toString() != next) message.text = next
                        render()
                        return@post
                    }
                    message.text = when {
                        failure -> ""
                        status == "approved" -> registrationNotice()
                        else -> email(status)
                    }
                    code.text.clear()
                    chosen.text.clear()
                    repeated.text.clear()
                    render()
                    if (failure) showAccountError(call, email(status))
                }
            }
        }
        approvalPoll = Runnable {
            approvalScheduled = false
            if (visible && dialog === alert && generation == token && checkingApproval()) requestMail(true)
        }
        send.setOnClickListener { requestMail(false) }
        var signingIn = false
        alert.setOnDismissListener {
            visible = false
            approvalPoll?.let(ui::removeCallbacks)
            approvalPoll = null
            ui.removeCallbacks(updateCooldown)
            codeReply?.complete(null)
            codeReply = null
            inputs.forEach { it.text.clear() }
            if (dialog === alert) {
                dialog = null
                if (generation == token && busy) cancel()
                else if (!signingIn) complete(token)
            }
        }
        primary.setOnClickListener {
            if (page == AccountPage.LOGIN) {
                val who = account.text.toString().trim()
                val secret = password.text.toString()
                if (!validMailbox(who) && !who.matches(accountId)) {
                    showAccountError(call, call.field("invalidAccount"), account)
                    return@setOnClickListener
                }
                if (!validUserPassword(secret)) {
                    showAccountError(call, call.field("invalidPassword"), password)
                    return@setOnClickListener
                }
                signingIn = true
                submitPrompt(token) { submit(who, secret) }
                alert.dismiss()
                return@setOnClickListener
            }
            val awaiting = codeReply ?: return@setOnClickListener
            val entered = codeInput() ?: return@setOnClickListener
            val replacement = validatedPassword(call, chosen, repeated, email("invalidPassword"), email("passwordMismatch"))
                ?: return@setOnClickListener
            if (awaiting.complete(entered to replacement)) {
                codeReply = null
                submitting = true
                alert.setCancelable(false)
                code.text.clear()
                render()
            }
        }
        for ((previous, next) in listOf(account to password, mailbox to chosen, code to chosen, chosen to repeated)) {
            previous.nextFocusForwardId = next.id
            previous.imeOptions = previous.imeOptions or EditorInfo.IME_ACTION_NEXT
            previous.setOnEditorActionListener { _, action, _ ->
                action == EditorInfo.IME_ACTION_NEXT && next.requestFocus()
            }
        }
        listOf(password, repeated).forEach { last ->
            last.imeOptions = last.imeOptions or EditorInfo.IME_ACTION_DONE
            last.setOnEditorActionListener { _, action, _ ->
                action == EditorInfo.IME_ACTION_DONE && primary.isEnabled && primary.performClick()
            }
        }
    }

    private fun open(token: Any, digest: String, operation: AccountOperation = AccountOperation.ACCOUNT, library: String? = null): AndroidAccountSession {
        check(generation == token)
        val owner = library?.let { ApprovalCustody.channel(activity, it) }.use { keeper ->
            AndroidAccountSession(requireNotNull(executable()), digest, operation, keeper)
        }
        session = owner
        try {
            check(generation == token)
            owner.bootstrap()
            return owner
        } catch (error: Exception) {
            release(owner)
            throw error
        }
    }

    private fun registrationProof(deployment: String, mailbox: String): String {
        val alias = "ekdys-registration-applicant"
        val provider = "AndroidKeyStore"
        val store = KeyStore.getInstance(provider).apply { load(null) }
        val key = store.getKey(alias, null) as? SecretKey ?: KeyGenerator
            .getInstance(KeyProperties.KEY_ALGORITHM_HMAC_SHA256, provider).apply {
                init(KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_SIGN).build())
            }.generateKey()
        val mac = Mac.getInstance("HmacSHA256").apply { init(key) }
        val proof = mac.doFinal("Ekdys registration applicant\u0000$deployment\u0000$mailbox".toByteArray())
        return try { proof.joinToString("") { "%02x".format(it) } } finally { proof.fill(0) }
    }

    private fun release(owner: AndroidAccountSession, cancel: Boolean = true): Boolean {
        if (cancel) owner.cancel()
        val closed = owner.join()
        if (session === owner) session = null
        return closed
    }

    private fun identity(
        reply: JSONObject, selection: DirectoryIdentity, who: String, sequence: Int, state: String,
    ): Map<String, Long> {
        val fields = when (state) {
            "profile" -> 12
            "nickname", "avatar-submitted", "avatar-withdrawal", "announcement", "workspace" -> 9
            else -> 8
        }
        require(reply.length() == fields &&
            reply.getInt("sequence") == sequence &&
            reply.getString("state") == state && reply.getString("id") == who &&
            reply.getString("role") == "user" && reply.getString("authentication") == "password" &&
            reply.getString("authority") == selection.authority &&
            reply.getString("deployment") == selection.deployment)
        val traffic = reply.getJSONObject("traffic")
        require(traffic.length() == 3)
        return listOf("uploaded", "downloaded", "elapsedMicros").associateWith(traffic::getLong)
    }

    private fun switchableSignIn(call: MethodCall, result: MethodChannel.Result, management: Boolean = false) {
        val from = call.argument<Int>("switchFrom")
        if (from == null) {
            signIn(call, result, management = management)
            return
        }
        check(from == attempt && previousAccount == null && pending == null
            && (administrator != null || user != null))
        val digest = call.digest("connectionSha256")
        val restoreUser = call.argument<String>("restoreUser")
        val selected = retainedAccounts.firstOrNull { it.digest == digest && it.user == restoreUser }
        val previous = PreviousAccount(from, generation, session, user, directory, sequence,
            signInDigest, administrator, participant, recovery)
        previousAccount = previous
        stopWatchingExit()
        attempt = null
        session = null
        user = null
        directory = null
        sequence = 0
        signInDigest = null
        administrator = null
        participant = null
        recovery = null

        fun finish(value: Any?, error: String?) {
            if (previousAccount !== previous) { result.success(null); return }
            if (value is Map<*, *> && error == null) {
                selected?.let(retainedAccounts::remove)
                previous.recovery?.let { saved ->
                    if (recovery?.user != saved.user || recovery?.digest != saved.digest) {
                        retainedAccounts.removeAll { it.user == saved.user && it.digest == saved.digest }
                        retainedAccounts.add(0, saved)
                        if (retainedAccounts.size > 8) retainedAccounts.removeAt(8)
                    }
                }
                retirePrevious()
            } else {
                previousAccount = null
                generation = previous.generation
                attempt = previous.attempt
                session = previous.session
                user = previous.user
                directory = previous.directory
                sequence = previous.sequence
                signInDigest = previous.digest
                administrator = previous.administrator
                participant = previous.participant
                recovery = previous.recovery
                previous.session?.let { watchExit(it, generation) }
            }
            if (error == null) result.success(value) else failure(result, error)
        }

        fun start(saved: Recovery?) {
            val completion = object : MethodChannel.Result {
                override fun success(value: Any?) {
                    if (saved != null && value == null && previousAccount === previous) start(null)
                    else finish(value, null)
                }
                override fun error(code: String, message: String?, details: Any?) {
                    if (saved != null && previousAccount === previous) start(null)
                    else finish(null, code)
                }
                override fun notImplemented() = finish(null, "account_connection_failed")
            }
            try {
                signIn(call, completion, restoring = saved != null, management = management, savedOverride = saved)
            } catch (_: Exception) {
                if (pending === completion) pending = null
                finish(null, "account_connection_failed")
            }
        }

        start(selected)
    }

    private fun retirePrevious() {
        val previous = previousAccount ?: return
        previousAccount = null
        for (owner in listOfNotNull(previous.session, previous.participant?.session)) {
            owner.cancel()
            io.execute { release(owner) }
        }
    }

    private data class AdministratorRoute(
        val profile: String,
        val digest: String,
        val identity: DirectoryIdentity,
        val selectors: Set<String>,
    ) {
        fun matches(login: String): Boolean {
            val separator = login.lastIndexOf('@')
            val name = if (separator < 0) login else
                login.substring(0, separator + 1) + login.substring(separator + 1).lowercase()
            val input = "Ekdys administrator login route\u0000${identity.authority}\u0000$name"
            val selector = MessageDigest.getInstance("SHA-256").digest(input.toByteArray())
                .joinToString("") { "%02x".format(it.toInt() and 255) }
            return selector in selectors
        }
    }

    private fun signIn(
        call: MethodCall, result: MethodChannel.Result, restoring: Boolean = false,
        management: Boolean = false, savedOverride: Recovery? = null,
    ) {
        val digest = call.digest("connectionSha256")
        val profile = requireNotNull(call.argument<String>("publicProfile"))
        require(profile.toByteArray(Charsets.UTF_8).size <= 131072)
        val values = JSONObject(profile)
        require(values.getString("origin") == call.field("origin"))
        val authority = values.getString("account_authority")
        val deployment = values.getString("account_deployment")
        require(decodeHex(authority, 32) != null && decodeHex(deployment, 32) != null)
        require((values.optString("account_role") == "administrator") == management)
        val selection = DirectoryIdentity(authority, deployment)
        val nativeAttempt = requireNotNull(call.argument<Int>("attempt"))
        val library = call.argument<String>("pluginLibrary")
        require(library == null || (library.startsWith("/") && library.toByteArray(Charsets.UTF_8).size <= 4096 && '\u0000' !in library))
        val initialAccount = requireNotNull(call.argument<String>("initialAccount"))
        require(initialAccount.isEmpty() || validMailbox(initialAccount) || initialAccount.matches(accountId))
        val alternate = call.argument<Map<String, Any>>("management")?.takeUnless { restoring }?.let { fields ->
            require(!management && fields.keys == setOf("selectors", "profile", "digest"))
            val tags = (fields["selectors"] as? List<*>)?.map {
                (it as? String)?.takeIf { tag -> decodeHex(tag, 32) != null } ?: error("account_route_invalid")
            } ?: error("account_route_invalid")
            require(tags.size in 1..2 && tags.toSet().size == tags.size)
            val profile = fields["profile"] as? String ?: error("account_route_invalid")
            val digest = fields["digest"] as? String ?: error("account_route_invalid")
            require(profile.toByteArray(Charsets.UTF_8).size <= 131072 && decodeHex(digest, 32) != null)
            val selected = JSONObject(profile)
            val authority = selected.getString("account_authority")
            val deployment = selected.getString("account_deployment")
            val host = java.net.URI(values.getString("origin")).host
            require(decodeHex(authority, 32) != null && deployment == selection.deployment &&
                selected.getString("account_role") == "administrator" && host != null &&
                java.net.URI(selected.getString("origin")).host == host &&
                listOf("address", "certificate", "roots", "crls", "crl_sha256").all {
                    selected.optString(it) == values.optString(it)
                })
            AdministratorRoute(profile, digest, DirectoryIdentity(authority, deployment), tags.toSet())
        }
        val mail = call.argument<Map<String, String>>("emailLabels")?.takeUnless { restoring }?.let { labels ->
            require(!management && labels.keys == EmailSettings.labelKeys &&
                labels.values.all { it.isNotEmpty() && it.toByteArray(Charsets.UTF_8).size <= 4096 && '\u0000' !in it })
            EmailSettings(labels, profile, digest, deployment, values.has("registration_authority"),
                call.argument<Boolean>("mailConfigured") ?: true,
                call.argument<Boolean>("approvalRequired") ?: false)
        }
        val token = begin(result)
        fun connect(who: String, secret: String, remembered: String?) {
                val route = alternate?.takeIf { it.matches(who) }
                if (management || route != null) {
                    val profile = route?.profile ?: profile
                    val digest = route?.digest ?: digest
                    val selection = route?.identity ?: selection
                    val outcome = runCatching {
                        val request = JSONObject().put("user", who).put("profile", profile)
                            .put("connectionSha256", digest).put("action", "status")
                            .put(if (restoring) "resume" else "password", secret)
                        if (remembered != null) request.put("remember", remembered)
                        val receipt = managementRequest(token, digest, selection, request, null)
                        val subject = if (validMailbox(who)) receipt.remove("accountId") as String else who
                        require(subject.matches(accountId) && receipt.getString("state") in setOf("ready", "stopped")
                            && receipt.getLong("generation") >= 0)
                        if ((remembered != null || savedOverride != null) && generation == token &&
                            !savedAccount.save(digest, subject, remembered ?: secret)) {
                            ui.post { if (generation == token) channel.invokeMethod("sessionStorageUnavailable", nativeAttempt) }
                        }
                        subject to requireNotNull(JSONUtil.unwrap(receipt) as? Map<*, *>)
                    }
                    ui.post {
                        if (generation != token) return@post
                        val authenticated = outcome.getOrNull()
                        if (authenticated == null) {
                            complete(token, error = if (restoring) null else "account_connection_failed")
                        } else {
                            val (subject, status) = authenticated
                            administrator = Administrator(subject, remembered ?: secret, digest, profile, library)
                            recovery = Recovery(digest, subject, remembered ?: secret)
                            attempt = nativeAttempt
                            directory = selection
                            complete(token, mapOf("id" to subject, "role" to "administrator", "status" to status))
                        }
                    }
                    return
                }
                val outcome = runCatching {
                    val owner = open(token, digest, library = library)
                    try {
                        val request = JSONObject()
                            .put("user", who).put(if (restoring) "resume" else "password", secret)
                            .put("profile", profile).put("connectionSha256", digest)
                        if (remembered != null) request.put("remember", remembered)
                        if (library != null) request.put("library", library)
                        val reply = try { owner.request(request) } finally {
                            for (key in listOf("password", "resume", "remember")) request.remove(key)
                        }
                        val subject = reply.getString("id")
                        require(subject.matches(accountId) && (subject == who || !restoring && validMailbox(who)))
                        val traffic = identity(reply, selection, subject, 0, "logged-in")
                        if ((remembered != null || savedOverride != null) && generation == token &&
                            !savedAccount.save(digest, subject, remembered ?: secret)) {
                            ui.post {
                                if (generation == token) channel.invokeMethod("sessionStorageUnavailable", nativeAttempt)
                            }
                        }
                        check(!owner.hasEnded())
                        subject to traffic
                    } catch (error: Exception) {
                        release(owner)
                        throw error
                    }
                }
                ui.post {
                    if (generation != token) return@post
                    val authenticated = outcome.getOrNull()
                    val active = session
                    if (authenticated == null || active == null) {
                        complete(token, error = if (restoring) null else "account_connection_failed")
                        if (generation == token) cancel()
                    } else {
                        val (subject, traffic) = authenticated
                        val resumeToken = if (restoring) secret else remembered
                        user = subject
                        directory = selection
                        signInDigest = digest
                        recovery = resumeToken?.let { Recovery(digest, subject, it) }
                        attempt = nativeAttempt
                        watchExit(active, token)
                        complete(token, mapOf("id" to subject, "traffic" to traffic))
                    }
                }
        }
        if (restoring) {
            io.execute {
                runCatching { savedOverride?.let { it.user to it.token } ?: savedAccount.read(digest) }.fold(
                    onSuccess = { saved ->
                        if (saved == null) ui.post { complete(token) }
                        else connect(saved.first, saved.second, null)
                    },
                    onFailure = { ui.post {
                        if (generation == token) channel.invokeMethod("sessionStorageUnavailable", nativeAttempt)
                        complete(token)
                    } },
                )
            }
        } else signInPrompt(call, token, initialAccount, mail) { who, password ->
            channel.invokeMethod("accountSubmitted", mapOf("attempt" to nativeAttempt, "id" to who))
            io.execute { connect(who, password, savedAccount.token()) }
        }
    }

    private fun accountHeader(context: Context, colors: AccountColors, title: String, origin: String) =
        LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.CENTER_HORIZONTAL
            addView(ImageView(context).apply {
                setImageResource(R.drawable.logo)
                importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
                scaleType = ImageView.ScaleType.FIT_CENTER
            }, LinearLayout.LayoutParams(dp(48), dp(48)))
            addView(TextView(context).apply {
                text = title
                gravity = Gravity.CENTER
                textSize = 24f
                setTextColor(colors.text)
                setTypeface(typeface, Typeface.BOLD)
            }, LinearLayout.LayoutParams(-1, -2).apply { topMargin = dp(8) })
            addView(TextView(context).apply {
                text = origin
                gravity = Gravity.CENTER
                textSize = 13f
                setTextColor(colors.secondary)
                maxLines = 2
            }, LinearLayout.LayoutParams(-1, -2).apply { topMargin = dp(4) })
        }

    private inner class SecretInputRow(
        val input: EditText, call: MethodCall,
    ) : android.widget.FrameLayout(input.context) {
        private val show = call.field("showInput")
        private val hide = call.field("hideInput")
        private val eye = android.widget.ImageButton(context)
        private var revealed = false

        init {
            addView(input, LayoutParams(-1, -2))
            input.setPaddingRelative(dp(13), dp(4), dp(48), dp(4))
            eye.setBackgroundColor(Color.TRANSPARENT)
            eye.imageTintList = input.hintTextColors
            eye.setOnClickListener { if (input.isEnabled) reveal(!revealed) }
            addView(eye, LayoutParams(dp(48), dp(48), Gravity.END or Gravity.CENTER_VERTICAL))
            reveal(false)
        }

        fun syncEnabled() {
            eye.isEnabled = input.isEnabled
            eye.alpha = if (input.isEnabled) 1f else .45f
            if (!input.isEnabled && revealed) reveal(false)
        }

        fun mask() { if (revealed) reveal(false) }

        private fun reveal(value: Boolean) {
            val start = input.selectionStart
            val end = input.selectionEnd
            revealed = value
            input.transformationMethod = if (value) null else android.text.method.PasswordTransformationMethod.getInstance()
            if (start >= 0 && end >= 0) input.setSelection(start, end)
            eye.contentDescription = if (value) hide else show
            eye.setImageResource(if (value) R.drawable.input_hidden else R.drawable.input_visible)
        }

        override fun onWindowFocusChanged(hasWindowFocus: Boolean) {
            super.onWindowFocusChanged(hasWindowFocus)
            if (!hasWindowFocus) mask()
        }
    }

    private fun styleAccountInput(field: EditText, accent: Int, stroke: Int, fill: Int = Color.TRANSPARENT) {
        fun border(color: Int, width: Int) = GradientDrawable().apply {
            cornerRadius = dp(8).toFloat()
            setColor(fill)
            setStroke(dp(width), color)
        }
        field.textSize = 16f
        field.minHeight = dp(48)
        field.background = StateListDrawable().apply {
            addState(intArrayOf(android.R.attr.state_focused), border(accent, 2))
            addState(intArrayOf(), border(stroke, 1))
        }
        field.gravity = Gravity.START or Gravity.CENTER_VERTICAL
        field.setPaddingRelative(dp(13), dp(4), dp(13), dp(4))
    }

    private fun validatedPassword(
        call: MethodCall, password: EditText, repeated: EditText, invalid: String, mismatch: String,
    ): String? {
        val proposed = password.text.toString()
        when {
            !validUserPassword(proposed) -> showAccountError(call, invalid, password)
            proposed != repeated.text.toString() -> showAccountError(call, mismatch, repeated)
            else -> return proposed
        }
        return null
    }

    private fun changePassword(call: MethodCall, result: MethodChannel.Result) {
        check(pending == null && administrator == null && call.argument<Int>("attempt") == attempt)
        val active = requireNotNull(session)
        val selection = requireNotNull(directory)
        val who = requireNotNull(user)
        val digest = requireNotNull(signInDigest)
        val token = generation
        val builder = AlertDialog.Builder(activity)
        val context = builder.context
        val currentPassword = input(context, call.field("currentPassword"), true, 64)
        val password = input(context, call.field("newPassword"), true, 64)
        val repeated = input(context, call.field("repeatPassword"), true, 64)
        val inputs = listOf(currentPassword, password, repeated)
        val theme = context.obtainStyledAttributes(intArrayOf(android.R.attr.colorAccent, android.R.attr.colorControlNormal))
        try {
            inputs.forEach { styleAccountInput(it, theme.getColor(0, Color.BLUE), theme.getColor(1, Color.GRAY)) }
        } finally {
            theme.recycle()
        }
        val layout = LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            setPaddingRelative(dp(24), dp(14), dp(24), dp(8))
            inputs.forEach {
                addView(SecretInputRow(it, call), LinearLayout.LayoutParams(-1, -2).apply { bottomMargin = dp(8) })
            }
        }
        builder.setTitle(call.field("title")).setView(ScrollView(context).apply { addView(layout) })
            .setPositiveButton(call.field("submit"), null).setNegativeButton(call.field("cancel"), null)
        pending = result
        builder.setOnCancelListener { if (pending === result) complete(token) }
        val alert = showPrompt(builder, inputs)
        alert.getButton(AlertDialog.BUTTON_NEGATIVE).setOnClickListener {
            if (pending === result) complete(token)
            alert.dismiss()
        }
        alert.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener {
            if (!alert.isShowing || pending !== result) return@setOnClickListener
            val current = currentPassword.text.toString()
            if (!validUserPassword(current)) {
                showAccountError(call, call.field("invalidPassword"), currentPassword)
                return@setOnClickListener
            }
            val proposed = validatedPassword(call, password, repeated, call.field("invalidPassword"), call.field("passwordMismatch"))
                ?: return@setOnClickListener
            alert.dismiss()
            stopWatchingExit()
            val next = ++sequence
            io.execute {
                val outcome = runCatching {
                    val terminal = active.request(JSONObject().put("operation", "replacepassword")
                        .put("sequence", next).put("password", current).put("newPassword", proposed))
                    val state = terminal.getString("state")
                    require(state == "password-replaced" || state == "password-rejected")
                    identity(terminal, selection, who, next, state)
                    if (state == "password-rejected") null else active.replacementPassword(who)
                }
                val replacement = outcome.getOrNull()
                val ending = replacement != null || outcome.isFailure
                val closed = if (!ending) false else if (outcome.isFailure) release(active) else {
                    val joined = active.join()
                    if (session === active) session = null
                    joined
                }
                val cleared = !ending || runCatching {
                    savedAccount.read(digest)?.first != who || savedAccount.remove()
                }.getOrDefault(false)
                ui.post {
                    if (generation != token) return@post
                    if (!ending) {
                        watchExit(active, token)
                        complete(token, error = "account_password_rejected")
                        return@post
                    }
                    retainedAccounts.removeAll { it.user == who && it.digest == digest }
                    recovery = null
                    val ended = attempt
                    attempt = null
                    user = null
                    directory = null
                    signInDigest = null
                    sequence = 0
                    if (ended != null) channel.invokeMethod("ended", ended)
                    if (replacement == null) complete(token, error = "account_password_change_unknown")
                    else when {
                        !closed -> complete(token, error = "account_password_change_unknown")
                        !cleared -> complete(token, error = "account_storage_failed")
                        else -> complete(token, true)
                    }
                }
            }
        }
    }

    private fun managementRequest(token: Any, digest: String, directory: DirectoryIdentity,
                                  request: JSONObject, submitting: (() -> Unit)?): JSONObject {
        val active = open(token, digest, AccountOperation.MANAGEMENT)
        return try {
            val receipt = active.manage(request, directory.authority, directory.deployment, submitting)
            val closed = active.join()
            session = null
            check(closed)
            receipt
        } finally {
            listOf("password", "resume", "remember").forEach(request::remove)
            if (session === active) release(active)
        }
    }

    private fun manage(call: MethodCall, result: MethodChannel.Result, logout: Boolean) {
        val owner = requireNotNull(administrator)
        val selected = requireNotNull(directory)
        val digest = call.digest("connectionSha256")
        check(digest == owner.digest && attempt != null && pending == null && session == null)
        val profile = requireNotNull(call.argument<String>("publicProfile"))
        require(profile.toByteArray().size <= 131072)
        val fields = call.arguments as Map<*, *>
        val action = if (logout) {
            retainedAccounts.removeAll { it.user == owner.user && it.digest == digest }
            retireParticipant()
            require(fields.keys == setOf("connectionSha256", "publicProfile"))
            "status"
        } else {
            require(fields.keys == setOf("connectionSha256", "publicProfile", "action"))
            when (val value = fields["action"]) {
                is String -> value.also { require(it in setOf("status", "restart", "start", "stop", "check-native-update")) }
                is Map<*, *> -> {
                    require(value.size == 1 && value.keys.single() in setOf("logs","review-log-cleanup","clear-logs","users","user-details","network-policy","file-transfer-policy","runtime-policy","profile-moderation","registration","announcement",
                        "plugin","publish-packages","review-plugin","plugin-logo","configure-plugin","plugin-storage","maintenance","apply-native-update"))
                    JSONObject(value).also { require(it.toString().toByteArray().size <= 4096) }
                }
                else -> error("management_action_invalid")
            }
        }
        val token = generation
        pending = result
        io.execute {
            var submitted = false
            var cleared = true
            val outcome = runCatching {
                val request = JSONObject().put("user", owner.user).put("profile", profile)
                    .put("connectionSha256", digest).put("resume", owner.token).put("action", action)
                if (logout) {
                    cleared = savedAccount.remove()
                    request.put("revoke", true)
                }
                val receipt = managementRequest(token, digest, selected, request, if (logout) null else ({ submitted = true }))
                requireNotNull(JSONUtil.unwrap(receipt) as? Map<*, *>)
            }
            ui.post {
                if (generation != token) return@post
                if (logout) {
                    administrator = null
                    recovery = null
                    directory = null
                    val ended = attempt
                    attempt = null
                    if (ended != null && (!cleared || outcome.isFailure)) channel.invokeMethod("ended", ended)
                }
                val error = when {
                    !cleared -> "account_storage_failed"
                    outcome.isFailure -> if (submitted || logout) "account_management_unknown" else "account_connection_failed"
                    else -> null
                }
                complete(token, if (logout) null else outcome.getOrNull(), error)
            }
        }
    }

    private fun retireParticipant() {
        val retiring = participant?.session
        participant = null
        retiring?.cancel()
        if (retiring != null) io.execute { retiring.join() }
    }

    private fun participantWorkspace(owner: Administrator, request: JSONObject, result: MethodChannel.Result) {
        val library = owner.library
        val selection = requireNotNull(directory)
        check(pending == null)
        val token = generation
        pending = result
        io.execute {
            val outcome = runCatching {
                check(generation == token)
                val active = participant ?: run {
                    val created = library?.let { ApprovalCustody.channel(activity, it) }.use { keeper ->
                        AndroidAccountSession(requireNotNull(executable()), owner.digest, AccountOperation.ACCOUNT, keeper)
                    }
                    val opened = Participant(created)
                    participant = opened
                    try {
                        check(generation == token)
                        created.bootstrap()
                        val login = JSONObject().put("profile", owner.profile).put("connectionSha256", owner.digest)
                            .put("user", owner.user).put("resume", owner.token)
                        if (library != null) login.put("library", library)
                        val reply = try { created.request(login) } finally { login.remove("resume") }
                        identity(reply, selection, owner.user, 0, "logged-in")
                    } catch (error: Exception) {
                        if (participant === opened) participant = null
                        created.cancel()
                        created.join()
                        throw error
                    }
                    opened
                }
                val next = ++active.sequence
                val reply = active.session.request(JSONObject().put("operation", "workspace").put("sequence", next).put("request", request))
                identity(reply, selection, owner.user, next, "workspace")
                reply.getJSONObject("workspace").also { require(it.getInt("sequence") == next) }.toString()
            }
            ui.post {
                if (generation != token) return@post
                if (outcome.isFailure) retireParticipant()
                val code = if (outcome.isSuccess) null else if (request.optString("operation") == "action") {
                    "account_workspace_unknown"
                } else {
                    "account_workspace_unavailable"
                }
                complete(token, outcome.getOrNull(), code)
            }
        }
    }

    private fun watchExit(active: AndroidAccountSession, token: Any) {
        exitWatch = active.watchExit(ui.looper.queue) {
            if (generation == token && session === active) cancel()
        }
    }

    private fun stopWatchingExit() {
        exitWatch?.close()
        exitWatch = null
    }

    private enum class AccountCommand(val operation: String, val state: String) {
        CHECK("whoami", "logged-in"),
        LOGOUT("logout", "logged-out"),
        PROFILE("profile", "profile"),
        SET_NICKNAME("setnickname", "nickname"),
        ANNOUNCEMENT("announcement", "announcement"),
        WORKSPACE("workspace", "workspace"),
        WITHDRAW_AVATAR("withdrawavatar","avatar-withdrawal"),
        SET_AVATAR("setavatar", "avatar-submitted"),
    }

    private fun accountCommand(
        command: AccountCommand, result: MethodChannel.Result,
        pixels: ByteArray? = null, poll: JSONObject? = null, nickname: String? = null,
        workspace: JSONObject? = null, submission: String? = null,
    ) {
        check(pending == null)
        val active = requireNotNull(session)
        val selection = requireNotNull(directory)
        val who = requireNotNull(user)
        val token = generation
        val next = ++sequence
        pending = result
        stopWatchingExit()
        val logout = command == AccountCommand.LOGOUT
        if (logout) {
            retainedAccounts.removeAll { it.user == who && it.digest == signInDigest }
        }
        io.execute {
            var logoutAcknowledged = false
            val outcome = runCatching {
                try {
                    val storageCleared = !logout || savedAccount.remove()
                    val request = JSONObject()
                        .put("operation", command.operation)
                        .put("sequence", next)
                    if (poll != null) request.put("poll", poll)
                    if(submission != null) request.put("submission",submission)
                    if (nickname != null) request.put("nickname", nickname)
                    if (workspace != null) request.put("request", workspace)
                    val reply = active.request(request, pixels)
                    val sample = identity(reply, selection, who, next, command.state)
                    logoutAcknowledged = logout
                    check(storageCleared)
                    when (command) {
                        AccountCommand.PROFILE -> {
                            val present = reply.get("present") as? Boolean ?: error("avatar_presence_invalid")
                            val saved = reply.get("nickname") as? String ?: error("account_profile_invalid")
                            require(saved.toByteArray(Charsets.UTF_8).size <= 128)
                            val mailbox = reply.getString("mailbox")
                            require(validMailbox(mailbox))
                            mapOf("moderation" to JSONUtil.unwrap(reply.getJSONObject("moderation")), "traffic" to sample, "nickname" to saved, "mailbox" to mailbox,
                                "pixels" to if (present) active.avatarPixels() else null)
                        }
                        AccountCommand.SET_AVATAR -> {
                            val published = if(reply.isNull("published")) null else reply.getBoolean("published")
                            mapOf("traffic" to sample, "published" to published)
                        }
                        AccountCommand.SET_NICKNAME, AccountCommand.WITHDRAW_AVATAR -> {
                            val accepted = reply.get("accepted") as? Boolean ?: error("account_profile_invalid")
                            mapOf("traffic" to sample, "accepted" to accepted)
                        }
                        AccountCommand.ANNOUNCEMENT -> {
                            // Flutter validates the complete delivery or history object.
                            val announcement = reply.get("announcement")
                            if (announcement === JSONObject.NULL) null
                            else {
                                require(announcement is JSONObject)
                                requireNotNull(JSONUtil.unwrap(announcement) as? Map<*, *>)
                            }
                        }
                        AccountCommand.WORKSPACE -> {
                            val value = reply.getJSONObject("workspace")
                            require(value.getInt("sequence") == next)
                            value.toString()
                        }
                        else -> sample
                    }
                } catch (error: Exception) {
                    if (!logout) release(active)
                    throw error
                } finally {
                    // The CLI still checks that the owner stays connected after delivery.
                    if (logout) check(release(active, cancel = !logoutAcknowledged))
                }
            }
            ui.post {
                if (generation == token) {
                    val failed = outcome.isFailure
                    if (logout || failed) {
                        val ended = attempt
                        attempt = null
                        user = null
                        recovery = null
                        directory = null
                        sequence = 0
                        if (ended != null && !logout) channel.invokeMethod("ended", ended)
                    } else {
                        watchExit(active, token)
                    }
                    complete(token, outcome.getOrNull(), if (failed) "account_connection_failed" else null)
                }
            }
        }
    }

    private fun cancel(result: MethodChannel.Result? = null) {
        val token = Any()
        generation = token
        stopWatchingExit()
        retireParticipant()
        administrator = null
        recovery = null
        signInDigest = null
        val ended = attempt
        attempt = null
        user = null
        directory = null
        sequence = 0
        errorDialog?.dismiss()
        dialog?.dismiss()
        val retiring = session
        retiring?.cancel()
        io.execute {
            if (retiring != null && session === retiring) release(retiring)
            ui.post {
                // Completing a cancelled switch can synchronously restore the previous session.
                complete(token)
                if (ended != null) channel.invokeMethod("ended", ended)
                result?.success(null)
            }
        }
    }

    fun dispose() {
        channel.setMethodCallHandler(null)
        retirePrevious()
        retainedAccounts.clear()
        cancel()
        io.shutdown()
    }
}
