package xyz.zucchinifi.wallet

import android.app.Activity
import android.app.KeyguardManager
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Intent
import android.os.Build
import android.os.Bundle
import android.os.CancellationSignal
import android.provider.Settings
import android.view.View
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.saveable.LocalSaveableStateRegistry
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.MainScope
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.unit.LayoutDirection
import kotlinx.coroutines.NonCancellable
import org.json.JSONObject
import java.security.SecureRandom
import java.util.Locale

internal enum class WalletPage { Welcome, Backup, Verify, Restore, Confirm, Locked, Ready }

class MainActivity : ComponentActivity() {
    private val store by lazy { WalletStore(applicationContext) }
    private val runtime by lazy { WalletRuntime(applicationContext) }
    private val preferences by lazy { getSharedPreferences("interface", MODE_PRIVATE) }
    private var network by mutableStateOf("testnet")
    private var birthdays = JSONObject()
    private var birthdayInput by mutableStateOf("")
    private var language by mutableStateOf("")
    private fun languageContext(): android.content.Context {
        if (language.isEmpty()) return this
        val configuration = android.content.res.Configuration(resources.configuration)
        configuration.setLocale(Locale.forLanguageTag(language))
        return createConfigurationContext(configuration)
    }
    private fun message(id: Int): String = languageContext().getString(id)
    private var session: WalletRuntime.Session? by mutableStateOf(null)
    private var controller: ZcashWalletController? by mutableStateOf(null)
    private var sensitiveResult by mutableStateOf("")
    private var secretTimer: Job? = null
    private fun newWalletNetwork() = if (packageName == "xyz.zucchinifi.wallet") "mainnet" else "testnet"
    private var pickerNetwork = "testnet"
    private var backupInput by mutableStateOf("")
    private var pendingExportId: String? = null
    private fun exportFile(id: String): java.io.File = java.io.File(noBackupFilesDir, "export-$id.tmp")
    private var incomingRequest: String? by mutableStateOf(null)
    private val work = MainScope()
    private val chooseBackup = registerForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri != null && !store.hasWallet) perform("Could not open this encrypted backup.") {
            backupInput = withContext(Dispatchers.IO) {
                contentResolver.openInputStream(uri)!!.use {
                    val buffer = ByteArray(65537)
                    var size = 0
                    while (size < buffer.size) {
                        val count = it.read(buffer, size, buffer.size - size)
                        if (count < 0) break
                        size += count
                    }
                    val bytes = buffer.copyOf(size)
                    require(bytes.size in 1..65536)
                    bytes.toString(Charsets.UTF_8)
                }
            }
            network = pickerNetwork
            page = WalletPage.Restore
        }
    }
    private var viewExportNetwork: String? = null
    private var viewExportFingerprint: String? = null
    private var viewExportUri by mutableStateOf<android.net.Uri?>(null)
    private val createViewFile = registerForActivityResult(ActivityResultContracts.CreateDocument("text/plain")) { uri ->
        viewExportUri = uri
    }
    private val writeBackup = registerForActivityResult(ActivityResultContracts.CreateDocument("application/json")) { uri ->
        val file = pendingExportId?.let(::exportFile)
        pendingExportId = null
        if (uri == null) file?.delete() else perform("Could not save the encrypted backup. Export it again from Settings.") {
            withContext(Dispatchers.IO) {
                check(file != null && file.length() in 1..65536)
                try { contentResolver.openOutputStream(uri, "wt")!!.use { out -> file.inputStream().use { it.copyTo(out) } } }
                finally { file.delete() }
            }
            android.widget.Toast.makeText(this@MainActivity, "Backup saved", android.widget.Toast.LENGTH_SHORT).show()
        }
    }
    private companion object { val engineIO = Dispatchers.IO.limitedParallelism(1) }
    private var page by mutableStateOf(WalletPage.Welcome)
    private var mnemonic by mutableStateOf("")
    private var error by mutableStateOf("")
    private var screenLockRequired by mutableStateOf(false)
    private var busy by mutableStateOf(false)
    private var idleLock: Job? = null
    private var idleMinutes by mutableStateOf(5)
    private var wordPositions = emptyList<Int>()
    private class Attempt(
        val source: WalletPage, val enableBiometric: Boolean, val allowBiometric: Boolean, val approved: (() -> Unit)?,
        val generation: Int, val sessionId: String?,
    ) {
        val signal = CancellationSignal()
        var result: CredentialResult? = null
    }

    private var attempt by mutableStateOf<Attempt?>(null)
    private var legacyAttempt: Attempt? = null
    private var credentialTimeout: Job? = null
    private var generation = 0
    private var resumed = false
    private var offerBiometric by mutableStateOf(false)

    private val legacyCredential = registerForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
        val origin = legacyAttempt ?: return@registerForActivityResult
        legacyAttempt = null
        receiveResult(origin, if (result.resultCode == Activity.RESULT_OK) CredentialResult.CONFIRMED else CredentialResult.CANCELLED)
    }

    private fun receiveResult(origin: Attempt, result: CredentialResult) {
        if (attempt !== origin || origin.result != null) return
        origin.result = result
        finishAuthentication()
    }

    private fun finishAuthentication() {
        val origin = attempt ?: return
        val result = origin.result ?: return
        if (!resumed) return
        attempt = null
        credentialTimeout?.cancel()
        page = origin.source
        if (result != CredentialResult.CONFIRMED) {
            error = message(if (result == CredentialResult.CANCELLED) R.string.unlock_cancelled else R.string.credential_unavailable)
            return
        }

        if (origin.generation != generation || origin.sessionId != session?.id) return
        if (origin.approved != null) {
            origin.approved.invoke()
            return
        }
        val saving = origin.source == WalletPage.Verify || origin.source == WalletPage.Restore
        val failure = when {
            origin.enableBiometric -> R.string.biometric_enable_failed
            saving -> R.string.save_failed
            else -> R.string.unlock_failed
        }
        val phrase = mnemonic
        val selected = network
        val evidence = birthdays
        perform(message(failure), walletSave = saving) {
            val words = withContext(engineIO) {
                if (saving) {
                    store.create(phrase, allowStrongBiometric = origin.allowBiometric) {
                        runtime.rememberCreation(phrase, selected, evidence)
                    }
                    phrase
                } else {
                    if (origin.enableBiometric) store.enableBiometricUnlock()
                    store.unlock()
                }
            }
            openSession(words, selected, evidence)
        }
    }

    private suspend fun openSession(words: String, selected: String, evidence: JSONObject) {
        val started = generation
        var opened: WalletRuntime.Session? = null
        try {
            withContext(engineIO) { opened = runtime.open(words, selected, evidence) }
            val ready = checkNotNull(opened)
            if (generation != started) return
            session = ready
            opened = null
            controller = ZcashWalletController(ready.id, selected,
                merchant = if (packageName.endsWith(".debug")) ZcashMerchantPayments(applicationContext) else null,
                accountAddress = ready.address,
                shieldHistory = BonsaiShieldHistory(applicationContext, selected, ready.fingerprint))
            network = selected
            mnemonic = ""
            birthdays = JSONObject()
            birthdayInput = ""
            backupInput = ""
            wordPositions = emptyList()
            page = WalletPage.Ready
            updateBiometricOption()
            scheduleIdleLock()
        } finally {
            opened?.let { withContext(NonCancellable + engineIO) { WalletRuntime.close(it.id) } }
        }
    }

    private fun localAuthorize(title: String, action: () -> Unit) {
        if (!busy && controller != null) confirm(approved = action, promptTitle = title)
    }

    private fun closeSession() {
        controller?.close()
        controller = null
        val previous = session
        session = null
        if (previous != null) {
            // Queue closure before the next open, even when this Activity is being destroyed.
            kotlinx.coroutines.CoroutineScope(engineIO).launch { WalletRuntime.close(previous.id) }
        }
    }

    private fun handleLink(intent: Intent?) {
        val data = intent?.dataString ?: return
        if (intent.action != Intent.ACTION_VIEW) return
        if (data.length <= 8192 && data.startsWith("zcash:", true)) incomingRequest = data
        else if (packageName.endsWith(".debug") && data.length <= 32768) {
            intent.data?.let { uri -> ZcashMerchantPayments.incoming(uri, "zucchini.community.testing")?.let { incomingRequest = "merchant:$it" } }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        handleLink(intent)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        window.decorView.importantForAutofill = View.IMPORTANT_FOR_AUTOFILL_NO_EXCLUDE_DESCENDANTS
        idleMinutes = preferences.getInt("idleMinutes",5).takeIf { it in listOf(5,15,30,60) } ?: 5
        language = preferences.getString("language", "") ?: ""
        reset()
        pendingExportId = savedInstanceState?.getString("exportId")?.takeIf { runCatching {
            java.util.UUID.fromString(it).toString() == it
        }.getOrDefault(false) }
        pickerNetwork = savedInstanceState?.getString("pickerNetwork") ?: newWalletNetwork()
        viewExportNetwork = savedInstanceState?.getString("viewNetwork")
        viewExportFingerprint = savedInstanceState?.getString("viewFingerprint")
        if (savedInstanceState == null) handleLink(intent)
        setContent {
            // Text fields must never serialize recovery words into the activity state.
            val catalog = remember(language, resources.configuration.locales) { translations(this, language) }
            val localizedResources = remember(language, resources.configuration.locales) { languageContext().resources }
            val direction = if (language.isEmpty()) LocalLayoutDirection.current else if (language == "ar") LayoutDirection.Rtl else LayoutDirection.Ltr
            CompositionLocalProvider(LocalSaveableStateRegistry provides null, LocalWalletCatalog provides catalog,
                LocalLayoutDirection provides direction,
                androidx.compose.ui.platform.LocalResources provides localizedResources) {
                val live = controller
                val active = session
                if (live != null && active != null) {
                    WalletAppShell(live, active, network, error, language, offerBiometric,
                        authorize = { action -> localAuthorize("Approve wallet action", action) }, authBusy = attempt != null || busy, lock = ::reset, idleMinutes = idleMinutes,
                        setIdle = { idleMinutes = it; preferences.edit().putInt("idleMinutes",it).apply(); scheduleIdleLock() },
                        changeNetwork = { next -> localAuthorize("Switch wallet network") {
                            if (next in supportedNetworks && next != network) perform("Could not open that network.") {
                                val words = withContext(engineIO) { store.unlock() }
                                closeSession()
                                page = WalletPage.Locked
                                openSession(words, next, JSONObject())
                                withContext(engineIO) { runtime.select(next) }
                            }
                        } },
                        changeLanguage = { language = it; preferences.edit().putString("language", it).apply() },
                        biometric = { confirm(enableBiometric = true, approved = {
                            perform(message(R.string.biometric_enable_failed)) {
                                withContext(engineIO) { store.enableBiometricUnlock() }; updateBiometricOption()
                            }
                        }) },
                        reveal = { kind -> localAuthorize(if (kind == "phrase") "Reveal recovery phrase" else "Reveal viewing key") { perform("Could not reveal this wallet information.") {
                            sensitiveResult = withContext(engineIO) { if (kind == "phrase") store.unlock()
                                else NativeBridge.call("exportIncomingViewingKey", JSONObject().put("sessionId", active.id)).getString("viewingKey") }
                            secretTimer?.cancel(); secretTimer = work.launch { delay(60_000); sensitiveResult = "" }
                        } } }, secret = sensitiveResult, hideSecret = { sensitiveResult = "" },
                        chooseViewFile = {
                            viewExportNetwork = network
                            viewExportFingerprint = active.fingerprint
                            createViewFile.launch("Zucchini-$network.viewing-key")
                        },
                        export = { password -> localAuthorize("Export encrypted backup") { perform("Could not export the encrypted backup.") {
                            val id = java.util.UUID.randomUUID().toString()
                            withContext(engineIO) {
                                val encoded = NativeBridge.call("exportBackup", JSONObject().put("mnemonic", store.unlock())
                                    .put("password",password)).getString("backup").toByteArray()
                                try { java.io.FileOutputStream(exportFile(id)).use { it.write(encoded); it.fd.sync() } }
                                finally { encoded.fill(0) }
                            }
                            pendingExportId = id
                            writeBackup.launch("Zucchini-encrypted-backup.json")
                        } } },
                        remove = { localAuthorize("Remove this wallet from your device") { perform("Could not remove the wallet. Check for pending payments and try again.") {
                            // Stop new operations while the native engine checks both networks.
                            live.close()
                            try {
                                withContext(engineIO) { store.remove { runtime.remove(active); GatewayWalletData.remove(applicationContext) } }
                                reset()
                            } catch (e: Exception) {
                                reset()
                                error = if (e is NativeBridge.Failure) e.message ?: "Resolve pending payments before removing the wallet."
                                    else "Wallet removal did not finish. Unlock to check its status."
                            }
                        } } },
                        onCopy = ::copyAddress, pendingRequest = incomingRequest, consumeRequest = { incomingRequest = null })
                    if (busy) androidx.compose.ui.window.Dialog(
                        onDismissRequest = {}, properties = androidx.compose.ui.window.DialogProperties(
                            dismissOnBackPress = false, dismissOnClickOutside = false)) {
                        androidx.compose.material3.CircularProgressIndicator()
                    }
                    val target = viewExportUri
                    if (target != null && viewExportNetwork == network && viewExportFingerprint == active.fingerprint) {
                        androidx.compose.material3.AlertDialog(onDismissRequest = { viewExportUri = null },
                            title = { androidx.compose.material3.Text(walletText("Export viewing key")) },
                            text = { androidx.compose.material3.Text(walletText("Authenticate to save your incoming viewing key.")) },
                            confirmButton = { androidx.compose.material3.TextButton(onClick = {
                                localAuthorize("Export incoming viewing key") { perform("Could not write the viewing key.") {
                                    withContext(engineIO) {
                                        val key = NativeBridge.call("exportIncomingViewingKey", JSONObject().put("sessionId", active.id)).getString("viewingKey").toByteArray()
                                        try { contentResolver.openOutputStream(target, "wt")!!.use { it.write(key) } }
                                        finally { key.fill(0) }
                                    }
                                    viewExportUri = null
                                    android.widget.Toast.makeText(this@MainActivity, "Viewing key saved", android.widget.Toast.LENGTH_SHORT).show()
                                } }
                            }) { androidx.compose.material3.Text(walletText("Authenticate and export")) } },
                            dismissButton = { androidx.compose.material3.TextButton(onClick = { viewExportUri = null }) { androidx.compose.material3.Text(walletText("Cancel")) } })
                    }
                } else
                WalletScreen(
                    network = network, chooseNetwork = { if (!busy) network = it },
                    birthday = birthdayInput, changeBirthday = { if (it.length <= 10 && it.all(Char::isDigit)) birthdayInput = it },
                    chooseBackup = { pickerNetwork = network; chooseBackup.launch(arrayOf("application/json", "application/octet-stream", "text/plain")) },
                    hasBackup = backupInput.isNotEmpty(), decryptBackup = { password ->
                        perform("Check your backup file and password.") {
                            mnemonic = withContext(engineIO) { NativeBridge.call("importBackup", JSONObject().put("backup", backupInput)
                                .put("password",password)).getString("mnemonic") }
                            backupInput = ""
                        }
                    },
                    page = page, phrase = mnemonic, positions = wordPositions,
                    error = error, screenLockRequired = screenLockRequired, onSecuritySettings = ::openSecuritySettings,
                    busy = busy, onCreate = ::create, onRestore = {
                        if (hasScreenLock()) {
                            error = ""
                            page = WalletPage.Restore
                        }
                    }, onPhrase = {
                        if (!busy && it.length <= 512) {
                            mnemonic = it
                            error = ""
                        }
                    }, onContinueBackup = {
                        error = ""
                        page = WalletPage.Verify
                    }, onVerify = ::verify, onConfirmRestore = ::restore, onUnlock = { confirm() },
                    offerBiometric = offerBiometric, onEnableBiometric = { confirm(enableBiometric = true) },
                    onBack = ::back,
                )
            }
        }
    }

    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        // Restore document ownership only. Recovery material and sessions stay out of the saved state.
        outState.putString("exportId", pendingExportId)
        outState.putString("pickerNetwork", pickerNetwork)
        outState.putString("viewNetwork", viewExportNetwork)
        outState.putString("viewFingerprint", viewExportFingerprint)
    }

    override fun onPostResume() {
        super.onPostResume()
        resumed = true
        updateBiometricOption()
        finishAuthentication()
    }

    override fun onPause() {
        resumed = false
        super.onPause()
    }

    override fun onStop() {
        super.onStop()
        if (attempt == null) reset()
    }

    override fun onDestroy() {
        closeSession()
        cancelAuthentication()
        work.cancel()
        super.onDestroy()
    }

    override fun onUserInteraction() {
        super.onUserInteraction()
        scheduleIdleLock()
    }

    private fun scheduleIdleLock() {
        idleLock?.cancel()
        if (controller != null) idleLock = work.launch { delay(idleMinutes * 60_000L); reset() }
    }

    private fun reset() {
        idleLock?.cancel()
        generation++
        closeSession()
        secretTimer?.cancel()
        sensitiveResult = ""
        birthdays = JSONObject()
        birthdayInput = ""
        backupInput = ""
        network = if (store.hasWallet) runtime.network() else newWalletNetwork()
        currentJob?.cancel()
        mnemonic = ""
        wordPositions = emptyList()
        cancelAuthentication()
        error = ""
        screenLockRequired = false
        busy = false
        page = if (store.hasWallet) WalletPage.Locked else WalletPage.Welcome
        updateBiometricOption()
    }

    private fun cancelAuthentication() {
        val origin = attempt
        attempt = null
        credentialTimeout?.cancel()
        origin?.signal?.cancel()
    }

    private fun strongBiometricAvailable() = Build.VERSION.SDK_INT >= Build.VERSION_CODES.R &&
        DeviceCredentialPrompt.hasStrongBiometric(this)

    private fun updateBiometricOption() {
        offerBiometric = (page == WalletPage.Locked || page == WalletPage.Ready) &&
            strongBiometricAvailable() && !store.supportsBiometricUnlock()
    }

    private fun back() {
        if (busy || page == WalletPage.Confirm) return
        if (page == WalletPage.Verify) {
            error = ""
            page = WalletPage.Backup
        } else {
            reset()
        }
    }

    private fun copyAddress(text: String) {
        window.decorView.performHapticFeedback(android.view.HapticFeedbackConstants.VIRTUAL_KEY)
        if (Build.VERSION.SDK_INT < 33) android.widget.Toast.makeText(this, R.string.address_copied, android.widget.Toast.LENGTH_SHORT).show()
        getSystemService(ClipboardManager::class.java)
            .setPrimaryClip(ClipData.newPlainText(message(R.string.clipboard_address_label), text))
    }

    private fun hasScreenLock(): Boolean {
        screenLockRequired = !getSystemService(KeyguardManager::class.java).isDeviceSecure
        if (!screenLockRequired) return true
        error = message(R.string.screen_lock_required)
        return false
    }

    private fun openSecuritySettings() {
        try {
            startActivity(Intent(Settings.ACTION_SECURITY_SETTINGS))
        } catch (_: android.content.ActivityNotFoundException) {
            screenLockRequired = false
            error = message(R.string.security_settings_unavailable)
        }
    }

    private fun create() {
        if (!hasScreenLock()) return
        perform(message(R.string.generate_failed)) {
            val generated = withContext(engineIO) { runtime.generate(network) }
            birthdays = generated.birthdays
            mnemonic = generated.words
            val random = SecureRandom()
            val count = mnemonic.split(' ').size
            val first = random.nextInt(count)
            val second = (first + 1 + random.nextInt(count - 1)) % count
            wordPositions = listOf(first, second).sorted()
            page = WalletPage.Backup
        }
    }

    private fun verify(answers: List<String>) {
        val words = mnemonic.split(' ')
        if (wordPositions.size != 2 || wordPositions.map { words[it] } != answers.map { it.trim().lowercase(Locale.ROOT) }) {
            error = message(R.string.backup_mismatch)
            return
        }
        confirm()
    }

    private fun restore() {
        if (!hasScreenLock()) return
        val phrase = mnemonic.trim().lowercase(Locale.ROOT).split(Regex("\\s+")).joinToString(" ")
        perform(message(R.string.invalid_phrase)) {
            withContext(Dispatchers.Default) { WalletEngine.address(phrase) }
            birthdays = JSONObject()
            if (birthdayInput.isNotBlank()) {
                val height = birthdayInput.toLongOrNull()
                if (height == null || height !in (if (network == "mainnet") 419200L else 280000L)..4294967295L) {
                    error = "Enter a valid wallet birthday for this network."
                    return@perform
                }
                birthdays.put(network, height)
            }
            mnemonic = phrase
            confirm()
        }
    }

    @Suppress("DEPRECATION")
    private fun confirm(enableBiometric: Boolean = false, approved: (() -> Unit)? = null, promptTitle: String? = null) {
        if (attempt != null || legacyAttempt != null || !hasScreenLock()) return
        val creating = page == WalletPage.Verify || page == WalletPage.Restore
        val allowBiometric = !enableBiometric && Build.VERSION.SDK_INT >= Build.VERSION_CODES.R &&
            (if (creating) strongBiometricAvailable() else store.supportsBiometricUnlock())
        val origin = Attempt(page, enableBiometric, allowBiometric, approved, generation, session?.id)
        val title = promptTitle ?: message(when {
            enableBiometric -> R.string.enable_biometric
            creating -> R.string.protect_wallet
            else -> R.string.credential_title
        })
        val description = message(if (allowBiometric) R.string.biometric_or_pin_description else R.string.pin_description)
        attempt = origin
        if (controller == null) page = WalletPage.Confirm
        error = ""
        credentialTimeout = work.launch { delay(120_000); reset() }

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            DeviceCredentialPrompt.authenticate(this, title, description, allowBiometric, origin.signal) {
                receiveResult(origin, it)
            }
        } else {
            val intent = getSystemService(KeyguardManager::class.java).createConfirmDeviceCredentialIntent(title, description)
            if (intent == null) {
                receiveResult(origin, CredentialResult.UNAVAILABLE)
                return
            }
            try {
                legacyAttempt = origin
                legacyCredential.launch(intent)
            } catch (_: android.content.ActivityNotFoundException) {
                legacyAttempt = null
                receiveResult(origin, CredentialResult.UNAVAILABLE)
            }
        }
    }

    private var currentJob: Job? = null
    private fun perform(failure: String, walletSave: Boolean? = null, action: suspend () -> Unit) {
        if (busy) return
        error = ""
        busy = true
        val started = generation
        currentJob = work.launch {
            try {
                action()
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (cause: Exception) {
                if (generation == started) {
                    val kind = walletSave?.let { WalletAccessFailure.classify(cause, it, store.hasWallet) }
                    error = when (kind) {
                        WalletAccessFailure.EXISTING_WALLET -> {
                            reset()
                            message(R.string.wallet_already_saved)
                        }
                        WalletAccessFailure.AUTHENTICATION_REQUIRED -> message(R.string.auth_retry)
                        else -> failure
                    }
                    updateBiometricOption()
                }
            } finally {
                if (generation == started) busy = false
                // A disk write may finish while the activity is going into the background.
                if (generation != started && page in setOf(WalletPage.Welcome, WalletPage.Restore, WalletPage.Backup, WalletPage.Verify) && store.hasWallet) reset()
            }
        }
    }
}
