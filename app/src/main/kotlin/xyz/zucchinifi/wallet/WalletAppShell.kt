package xyz.zucchinifi.wallet

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.Image
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject

@Composable
internal fun WalletAppShell(c: ZcashWalletController, session: WalletRuntime.Session, network: String,
    error: String, language: String, offerBiometric: Boolean, authorize: ((() -> Unit) -> Unit),
    authBusy: Boolean, lock: () -> Unit, idleMinutes: Int, setIdle: (Int) -> Unit, changeNetwork: (String) -> Unit, changeLanguage: (String) -> Unit,
    biometric: () -> Unit, reveal: (String) -> Unit, secret: String, hideSecret: () -> Unit,
    chooseViewFile: () -> Unit, export: (String) -> Unit, remove: () -> Unit, onCopy: (String) -> Unit, pendingRequest: String?,
    consumeRequest: () -> Unit) {
    key(session.id) {
        var tab by remember { mutableStateOf("Wallet") }
        var section by remember { mutableStateOf(ZcashSection.Home) }
        var gatewayDraft by remember { mutableStateOf<String?>(null) }
        var settings by remember { mutableStateOf("Settings") }
        val buyScreenState = rememberSaveableStateHolder()
        val snap = c.snapshot
        val gatewayHolds = remember { mutableStateMapOf<Any, Boolean>() }
        val changingAllowed = !authBusy && !c.busy && c.review == null && c.bonsai.review == null && gatewayHolds.isEmpty()
        fun go(target: String) {
            if (!changingAllowed) return
            if (section == ZcashSection.Bonsai) c.bonsai.leave()
            if (section == ZcashSection.Send) c.leaveSend()
            hideSecret()
            settings = "Settings"
            if (tab == "Buy") buyScreenState.removeState("purchase")
            tab = target
            section = if (target == "Activity") ZcashSection.Activity else ZcashSection.Home
        }
        fun pay(request: String, external: Boolean = true) {
            if (!changingAllowed) return
            go("Wallet")
            c.setExternalReviewActive(false)
            c.prefillPayment(request, external)
            section = ZcashSection.Send
        }
        LaunchedEffect(gatewayDraft, changingAllowed) {
            if (changingAllowed) gatewayDraft?.let { pay(it); gatewayDraft = null }
        }
        val needsReview = tab != "Wallet" || section != ZcashSection.Home || c.recipient.isNotEmpty()
        LaunchedEffect(pendingRequest, changingAllowed, needsReview) {
            if (pendingRequest != null && changingAllowed && !needsReview) {
                pay(pendingRequest)
                consumeRequest()
            }
        }
        if (pendingRequest != null && changingAllowed && needsReview) {
            AlertDialog(onDismissRequest = consumeRequest, title = { Text(walletText("Open payment request")) },
                text = { Text(walletText("Leave this screen and review the requested payment?")) },
                confirmButton = { TextButton(onClick = { pay(pendingRequest); consumeRequest() }) { Text(walletText("Review payment")) } },
                dismissButton = { TextButton(onClick = consumeRequest) { Text(walletText("Cancel")) } })
        }
        val inspectingReceipt = tab == "Buy" && section != ZcashSection.Home
        val gateway = tab in setOf("NEAR", "Swap", "Buy", "Discover") && !inspectingReceipt
        DisposableEffect(c, gateway) {
            c.setExternalReviewActive(gateway)
            onDispose { c.setExternalReviewActive(false) }
        }
        BackHandler(enabled = tab != "Wallet" && section != ZcashSection.Review) {
            if (tab == "Settings" && settings != "Settings") { hideSecret(); settings = "Settings" }
            else go("Wallet")
        }
        MaterialTheme(colorScheme = scheme) {
            Surface(Modifier.fillMaxSize()) {
                Column(Modifier.fillMaxSize().safeDrawingPadding().imePadding()) {
                    WalletTopBar(
                        showAddress = tab == "Wallet" && section == ZcashSection.Home,
                        address = snap?.address ?: session.address, network = network,
                        enabled = changingAllowed, copy = onCopy,
                        openNetwork = { go("Settings"); settings = "Network" },
                    )
                    if (error.isNotBlank()) Text(error, color = MaterialTheme.colorScheme.error, modifier = Modifier.padding(horizontal = 20.dp))
                    Box(Modifier.weight(1f).fillMaxWidth()) {
                        when {
                            tab == "Wallet" || tab == "Activity" || inspectingReceipt -> ZcashWalletScreen(c, section, {
                                if (tab == "Activity" && it == ZcashSection.Home) go("Wallet") else section = it
                            }, onCopy, authorize,
                                accountSwitcher = { AccountChoice(false, changingAllowed) { go("NEAR") } },
                                homeActionsEnabled = changingAllowed,
                                onSwap = { go("Swap") }, onBuy = { go("Buy") })
                            tab == "Settings" -> WalletSettings(settings, { hideSecret(); settings = it }, c, session,
                                network, changeNetwork, language, changeLanguage, offerBiometric, biometric, lock, idleMinutes, setIdle, authorize,
                                reveal, secret, hideSecret, chooseViewFile, export, remove, { pay(it, external = false) }, onCopy)
                            else -> Column {
                                if (tab == "NEAR") Box(Modifier.padding(horizontal = 20.dp)) { AccountChoice(true, changingAllowed) { go("Wallet") } }
                                CompositionLocalProvider(LocalGatewayHolds provides gatewayHolds) {
                                    val content: @Composable () -> Unit = {
                                        GatewayFeatures(session.id, if (tab == "NEAR") "NEAR wallet" else tab, network,
                                            session.address, snap?.receivers?.get("transparent"), snap?.publicAccounts?.get("base"),
                                            authorize, onPublicFunds = { if (changingAllowed) section = ZcashSection.PublicFunds },
                                            onSend = { gatewayDraft = it })
                                    }
                                    if (tab == "Buy") buyScreenState.SaveableStateProvider("purchase", content) else content()
                                }
                            }
                        }
                    }
                    HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
                    WalletTabBar(tab, changingAllowed, ::go)
                }
            }
        }
    }
}

@Composable
private fun WalletTopBar(
    showAddress: Boolean, address: String, network: String, enabled: Boolean,
    copy: (String) -> Unit, openNetwork: () -> Unit,
) {
    var copied by remember(address) { mutableStateOf(false) }
    LaunchedEffect(copied) { if (copied) { delay(1800); copied = false } }
    Row(
        Modifier.fillMaxWidth().heightIn(min = 68.dp).padding(horizontal = 20.dp),
        horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically,
    ) {
        Image(painterResource(R.drawable.zucchini_logo), null, Modifier.size(32.dp))
        val copyLabel = walletText("Copy address")
        Column(
            Modifier.weight(1f).then(if (showAddress) Modifier
                .clip(RoundedCornerShape(8.dp))
                .clickable(role = Role.Button, onClickLabel = copyLabel) { copy(address); copied = true }
                .heightIn(min = 48.dp) else Modifier),
            verticalArrangement = Arrangement.Center,
        ) {
            if (!showAddress) Text("Zucchini",
                style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold, maxLines = 1)
            if (showAddress) Row(horizontalArrangement = Arrangement.spacedBy(5.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(if (copied) walletText("Copied") else "${address.take(8)}…${address.takeLast(6)}",
                    maxLines = 1, overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f, fill = false), fontFamily = androidx.compose.ui.text.font.FontFamily.Monospace,
                    style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.SemiBold)
                Icon(painterResource(if (copied) R.drawable.ph_check else R.drawable.ph_copy), null,
                    Modifier.size(14.dp), tint = MaterialTheme.colorScheme.primary)
            }
            if (showAddress) Text(walletText("Unified Address"), maxLines = 1, overflow = TextOverflow.Ellipsis,
                style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        Box(Modifier.heightIn(min = 48.dp).clip(RoundedCornerShape(12.dp)).clickable(enabled = enabled,
            role = Role.Button, onClick = openNetwork), contentAlignment = Alignment.Center) {
            Row(Modifier.background(MaterialTheme.colorScheme.surfaceContainerHigh, CircleShape)
                .padding(horizontal = 12.dp, vertical = 7.dp), horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalAlignment = Alignment.CenterVertically) {
                Box(Modifier.size(6.dp).background(
                    if (network == "mainnet") MaterialTheme.colorScheme.tertiary else MaterialTheme.colorScheme.primary, CircleShape))
                Text(walletText(if (network == "mainnet") "Mainnet" else "Testnet"),
                    style = MaterialTheme.typography.labelMedium, fontWeight = FontWeight.SemiBold)
                Icon(painterResource(R.drawable.ph_expand), null, Modifier.size(12.dp))
            }
        }
    }
}

private val walletTabs = listOf(
    "Wallet" to R.drawable.ph_wallet, "Activity" to R.drawable.ph_history,
    "Discover" to R.drawable.ph_discover, "Settings" to R.drawable.ph_settings,
)

@Composable
private fun WalletTabBar(current: String, enabled: Boolean, open: (String) -> Unit) {
    Row(Modifier.fillMaxWidth().selectableGroup().padding(vertical = 4.dp)) {
        walletTabs.forEach { (tab, glyph) ->
            val selected = tab == current || (tab == "Wallet" && current in setOf("NEAR", "Buy", "Swap"))
            val tint = when {
                !enabled -> MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .48f)
                selected -> MaterialTheme.colorScheme.primary
                else -> MaterialTheme.colorScheme.onSurfaceVariant
            }
            Column(Modifier.weight(1f).clip(RoundedCornerShape(12.dp))
                .selectable(selected = selected, enabled = enabled, role = Role.Tab, onClick = { open(tab) })
                .heightIn(min = 54.dp).padding(horizontal = 2.dp, vertical = 4.dp),
                horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(3.dp, Alignment.CenterVertically)) {
                Icon(painterResource(glyph), null, Modifier.size(21.dp), tint = tint)
                Text(walletText(tab), style = MaterialTheme.typography.labelSmall,
                    textAlign = androidx.compose.ui.text.style.TextAlign.Center, color = tint,
                    fontWeight = if (selected) FontWeight.Bold else FontWeight.Medium)
            }
        }
    }
}

@Composable
private fun AccountChoice(near: Boolean, enabled: Boolean, switch: () -> Unit) {
    Row(Modifier.fillMaxWidth().selectableGroup()
        .background(MaterialTheme.colorScheme.surfaceContainer, RoundedCornerShape(16.dp)).padding(4.dp)) {
        listOf(false to "Zcash", true to "NEAR wallet").forEach { (isNear, name) ->
            val selected = near == isNear
            Row(Modifier.weight(1f).clip(RoundedCornerShape(12.dp))
                .background(if (selected) MaterialTheme.colorScheme.surfaceContainerHighest else Color.Transparent)
                .selectable(selected = selected, enabled = enabled, role = Role.Tab, onClick = { if (!selected) switch() })
                .heightIn(min = 48.dp).padding(horizontal = 6.dp, vertical = 4.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally),
                verticalAlignment = Alignment.CenterVertically) {
                Image(painterResource(if (isNear) R.drawable.near_token else R.drawable.zcash_token), null, Modifier.size(24.dp))
                Text(walletText(name), style = MaterialTheme.typography.labelLarge,
                    fontWeight = if (selected) FontWeight.Bold else FontWeight.Medium,
                    color = if (selected) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
    }
}

@Composable private fun WalletSettings(page: String, pick: (String) -> Unit, c: ZcashWalletController,
    session: WalletRuntime.Session, network: String, changeNetwork: (String) -> Unit, language: String,
    changeLanguage: (String) -> Unit, offerBiometric: Boolean, biometric: () -> Unit, lock: () -> Unit, idleMinutes: Int, setIdle: (Int) -> Unit, authorize: ((() -> Unit) -> Unit),
    reveal: (String) -> Unit, secret: String, hide: () -> Unit, chooseViewFile: () -> Unit, export: (String) -> Unit,
    remove: () -> Unit, pay: (String) -> Unit, copy: (String) -> Unit) {
    if (page == "Open source licenses") {
        OpenSourceNotices { pick("Settings") }
        return
    }
    Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(20.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp)) {
        if (page != "Settings") TextButton(onClick = { pick("Settings") }) { Text(walletText("Back to settings")) }
        Text(walletText(page), style = MaterialTheme.typography.headlineMedium)
        key(page) {
            when (page) {
                "Settings" -> {
                    for (item in listOf("Accounts & addresses", "Contacts", "Network", "Sync & connection", "Language", "Security & recovery")) {
                        SettingItem(item) { pick(item) }
                    }
                    SettingItem("Open source licenses") { pick("Open source licenses") }
                    PrivacyPolicyLink()
                    HorizontalDivider()
                    SettingItem("Lock wallet", lock)
                }
                "Security & recovery" -> {
                    listOf("Auto-lock", "Recovery phrase", "Encrypted backup", "Export viewing key", "Remove wallet").forEach { SettingItem(it) { pick(it) } }
                    if (offerBiometric) SettingItem("Enable biometric unlock", biometric)
                }
                "Network" -> supportedNetworks.forEach { n ->
                    Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.fillMaxWidth().clickable(enabled = n != network) { changeNetwork(n) }) {
                        RadioButton(selected = n == network, onClick = null, modifier = Modifier.padding(12.dp))
                        Text(walletText(if (n == "mainnet") "Mainnet" else "Testnet"))
                    }
                }
                "Auto-lock" -> listOf(5, 15, 30, 60).forEach { minutes ->
                    Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.fillMaxWidth().clickable { setIdle(minutes) }) {
                        RadioButton(selected = minutes == idleMinutes, onClick = null, modifier = Modifier.padding(12.dp))
                        Text(walletText("{{count}} minutes").replace("{{count}}", minutes.toString()))
                    }
                }
                "Language" -> walletLanguages.forEach { (tag, name) ->
                    Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.fillMaxWidth().clickable { changeLanguage(tag) }) {
                        RadioButton(selected = tag == language, onClick = null, modifier = Modifier.padding(12.dp)); Text(walletText(name))
                    }
                }
                "Accounts & addresses" -> {
                    val values = listOf("Unified Address" to (c.snapshot?.address ?: session.address),
                        "Bonsai · PQ" to c.bonsai.checked?.address?.takeIf { c.balances.bonsai != null },
                        "Legacy transparent address" to c.snapshot?.receivers?.get("transparent"),
                        "Base" to c.snapshot?.publicAccounts?.get("base"), "Solana" to c.snapshot?.publicAccounts?.get("solana"))
                    for ((label, value) in values) if (!value.isNullOrBlank()) {
                        CopyValue(label, value, copy, shorten = true)
                    }
                    val sapling = c.snapshot?.receivers?.get("sapling")
                    if (!sapling.isNullOrBlank()) {
                        HorizontalDivider()
                        CopyValue("Legacy Sapling address", sapling, copy, shorten = true)
                    }
                }
                "Sync & connection" -> {
                    val s = c.snapshot
                    if (s != null) {
                        Text(walletText("Wallet birthday") + " · " + s.birthday)
                        if (s.height != null) Text(walletText("Scanned height") + " · " + s.height)
                        if (s.tip != null) Text(walletText("Chain tip") + " · " + s.tip)
                    }
                    c.syncError?.let { Text(it, color = MaterialTheme.colorScheme.error) }
                    Button(onClick = if (c.paused || c.syncError != null) c::resumeSync else c::pauseSync) {
                        Text(walletText(if (c.paused || c.syncError != null) "Resume sync" else "Pause sync"))
                    }
                    s?.let {
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            Text(walletText("Public receipt tracking"), Modifier.weight(1f))
                            Switch(checked = it.transparentEnabled, onCheckedChange = c::setTransparentDiscovery)
                        }
                        Text(walletText("Receipt tracking shares your transparent receiver with your lightwallet server to detect swap receipts and refunds."))
                    }
                    WalletConnection(c, session.id, authorize)
                }
                "Contacts" -> ContactList(session, network, pay)
                "Recovery phrase", "Export viewing key" -> {
                    val phrase = page == "Recovery phrase"
                    Text(walletText(if (phrase) "Anyone with these words can spend your funds. Keep them private and offline."
                        else "This key lets its holder see incoming payments to this account."))
                    if (secret.isEmpty()) Button(onClick = { reveal(if (phrase) "phrase" else "ivk") }) { Text(walletText("Authenticate to reveal")) }
                    else {
                        Text(secret, style = MaterialTheme.typography.bodyMedium)
                        TextButton(onClick = hide) { Text(walletText("Hide")) }
                    }
                    if (!phrase) TextButton(onClick = chooseViewFile) { Text(walletText("Download viewing key")) }
                }
                "Encrypted backup" -> {
                    var password by remember { mutableStateOf("") }; var repeated by remember { mutableStateOf("") }
                    for ((label, first) in listOf("Backup password" to true, "Confirm password" to false))
                        OutlinedTextField(if (first) password else repeated, { if (it.toByteArray().size <= 1024) {
                            if (first) password = it else repeated = it
                        } }, singleLine = true, label = { Text(walletText(label)) },
                            visualTransformation = PasswordVisualTransformation(), modifier = Modifier.fillMaxWidth())
                    Button(enabled = password.length >= 12 && password == repeated,
                        onClick = { export(password); password = ""; repeated = "" }) { Text(walletText("Authenticate and export")) }
                }
                "Remove wallet" -> {
                    var backed by remember { mutableStateOf(false) }; var text by remember { mutableStateOf("") }
                    Text(walletText("This deletes the recovery phrase and wallet data from this device. You need your backup to regain access to funds."))
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Checkbox(checked = backed, onCheckedChange = { backed = it }); Text(walletText("I have checked my backup"))
                    }
                    OutlinedTextField(text, { text = it }, label = { Text(walletText("Type REMOVE")) }, singleLine = true)
                    Button(onClick = remove, enabled = backed && text == "REMOVE" && c.snapshot != null && c.snapshot?.uncertainTx == null && !c.busy) {
                        Text(walletText("Authenticate and remove"))
                    }
                }
            }
        }
    }
}

@Composable private fun SettingItem(label: String, action: () -> Unit) {
    Row(Modifier.fillMaxWidth().clickable(onClick = action).padding(vertical = 13.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(walletText(label), Modifier.weight(1f)); Text("›", color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
    HorizontalDivider()
}

@Composable private fun ContactList(session: WalletRuntime.Session, network: String, pay: (String) -> Unit) {
    val context = LocalContext.current.applicationContext
    val book = remember(session) { WalletContactBook(context, network, session.fingerprint) }
    val scope = rememberCoroutineScope()
    var contacts by remember { mutableStateOf(emptyList<WalletContact>()) }
    var name by remember { mutableStateOf("") }; var address by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(true) }; var error by remember { mutableStateOf("") }
    var loaded by remember { mutableStateOf(false) }
    LaunchedEffect(book) {
        try { contacts = withContext(Dispatchers.IO) { book.load() }; loaded = true }
        catch (_: Exception) { error = "Could not read contacts." } finally { busy = false }
    }
    fun change(add: Boolean, contact: WalletContact) {
        if (busy || !loaded) return
        busy = true; error = ""
        scope.launch {
            try {
                contacts = withContext(Dispatchers.IO) {
                    val current = book.load()
                    val list = if (!add) current - contact else {
                        require(contact.address.length <= 512 && !contact.address.contains(':'))
                        val parsed = NativeBridge.call("parsePaymentRequest", JSONObject().put("sessionId", session.id).put("uri", contact.address))
                        require(parsed.getString("recipient") == contact.address)
                        (current.filter { it.address != contact.address } + contact).sortedBy { it.name.lowercase() }
                    }
                    book.save(list); list
                }
                name = ""; address = ""
            } catch (_: Exception) { error = "Could not update contacts. Check the address and network." }
            finally { busy = false }
        }
    }
    contacts.forEach { item ->
        Text(item.name, fontWeight = FontWeight.Bold); Text(item.address, style = MaterialTheme.typography.bodySmall)
        Row { TextButton(onClick = { pay(item.address) }) { Text(walletText("Send")) }
            TextButton(enabled = !busy, onClick = { change(false, item) }) { Text(walletText("Remove")) } }
    }
    OutlinedTextField(name, { if (it.length <= 80) name = it }, label = { Text(walletText("Name")) }, singleLine = true)
    OutlinedTextField(address, { if (it.length <= 512) address = it }, label = { Text(walletText("Address")) })
    if (error.isNotEmpty()) Text(error, color = MaterialTheme.colorScheme.error)
    Button(enabled = loaded && !busy && name.isNotBlank() && address.isNotBlank(),
        onClick = { change(true, WalletContact(name.trim(), address.trim())) }) { Text(walletText("Save contact")) }
}
