package xyz.zucchinifi.wallet

import android.content.Intent
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextDirection
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject

internal val LocalGatewayHolds = staticCompositionLocalOf<MutableMap<Any,Boolean>?> { null }
@Composable internal fun HoldGatewayReview(active: Boolean) {
    val holds = LocalGatewayHolds.current
    val id = remember { Any() }
    DisposableEffect(holds,active) {
        if (active) holds?.put(id,true)
        onDispose { holds?.remove(id) }
    }
}

internal class GatewayActions(private val scope: CoroutineScope, private val holds: MutableMap<Any,Boolean>?) {
    var busy by mutableStateOf(false)
    var message by mutableStateOf<String?>(null)
    fun <T> run(work: () -> T, onDone: (T) -> Unit) = launchWork(true, work, onDone)

    // A slow portfolio or asset lookup may be abandoned by changing tabs. Never use
    // this for a review, reservation, status reconciliation or payment.
    fun <T> load(work: () -> T, onDone: (T) -> Unit) = launchWork(false, work, onDone)

    private fun <T> launchWork(holdNavigation: Boolean, work: () -> T, onDone: (T) -> Unit) {
        if (busy) return
        busy = true
        message = null
        if (holdNavigation) holds?.put(this,true)
        scope.launch {
            try { val result = withContext(Dispatchers.IO) { work() }; onDone(result) }
            catch (cancelled: CancellationException) { throw cancelled }
            catch (failure: Exception) {
                message = when (failure) {
                    is GatewayFailure, is NativeBridge.Failure -> failure.message
                    is IllegalArgumentException, is IllegalStateException -> failure.message?.takeUnless {
                        it == "Check failed." || it == "Failed requirement."
                    } ?: "The service response could not be verified."
                    else -> "Could not reach the service. Please try again."
                }
            } finally { busy = false; holds?.remove(this@GatewayActions) }
        }
    }
}

@Composable
internal fun GatewayFeatures(
    sessionId: String, section: String, network: String, unifiedAddress: String,
    transparentAddress: String?, baseAddress: String?, authorize: ((() -> Unit) -> Unit), onPublicFunds: () -> Unit, onSend: (String) -> Unit,
) {
    val context = LocalContext.current.applicationContext
    key(sessionId, section, network) {
        val scope = rememberCoroutineScope()
        val holds = LocalGatewayHolds.current
        val actions = remember { GatewayActions(scope, holds) }
        val ops = remember { GatewayOperations(GatewayClient(context), sessionId, network) }
        val scroll = rememberScrollState()
        Column(Modifier.fillMaxWidth().verticalScroll(scroll).padding(horizontal = 20.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp)) {
            if (section.equals("buy", ignoreCase = true) && network != "mainnet") {
                ZcashHeading("Buy Zcash")
                Text(walletText("Buying ZEC is available on mainnet."))
            } else if (section.lowercase() != "discover" && network != "mainnet") {
                Text(walletText("Available on Mainnet"), style = MaterialTheme.typography.titleLarge)
                Text(walletText("Switch to Mainnet in Settings to use this feature."))
            } else when (section.lowercase()) {
                "swap" -> GatewaySwap(ops, actions, transparentAddress, authorize, scroll)
                "buy" -> GatewayBuy(ops, actions, baseAddress, transparentAddress, authorize, onPublicFunds, scroll)
                "discover" -> key(unifiedAddress) { GatewayDiscover(ops, actions, unifiedAddress, onSend) }
                "near", "near wallet", "intents" -> GatewayNearWallet(ops, authorize, scroll)
            }
            if (section.lowercase() !in setOf("buy", "discover")) {
                if (actions.busy) LinearProgressIndicator(Modifier.fillMaxWidth())
                if (!section.equals("swap", ignoreCase = true)) {
                    actions.message?.let { Text(walletText(it), color = MaterialTheme.colorScheme.error) }
                }
            }
        }
    }
}

@Composable internal fun GatewayAction(label: String, enabled: Boolean, action: () -> Unit) {
    Button(onClick = action, enabled = enabled, modifier = Modifier.fillMaxWidth()) { Text(walletText(label)) }
}

@Composable internal fun GatewayChoice(label: String, items: List<String>, enabled: Boolean = true, select: (Int) -> Unit) {
    var expanded by remember { mutableStateOf(false) }
    Box {
        OutlinedButton(onClick = { expanded = true }, enabled = enabled && items.isNotEmpty()) { Text(label) }
        DropdownMenu(expanded, { expanded = false }, Modifier.heightIn(max = 360.dp)) {
            items.forEachIndexed { index, title -> DropdownMenuItem(text = { Text(title) }, onClick = { expanded = false; select(index) }) }
        }
    }
}

@Composable
internal fun GatewayFeedback(actions: GatewayActions, loading: String = "Loading…") {
    if (actions.busy) {
        Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            LinearProgressIndicator(Modifier.fillMaxWidth())
            Text(walletText(loading), style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    } else actions.message?.let { ErrorText(it) }
}

@Composable
private fun DiscoverAddress(label: String, address: String) {
    Column(verticalArrangement = Arrangement.spacedBy(5.dp)) {
        Text(walletText(label), style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.primary)
        SelectionContainer {
            Text(address, style = MaterialTheme.typography.bodySmall.copy(
                fontFamily = FontFamily.Monospace, textDirection = TextDirection.Ltr))
        }
    }
}

@Composable
private fun GatewayDiscover(ops: GatewayOperations, actions: GatewayActions, address: String, onSend: (String) -> Unit) {
    var isX by remember { mutableStateOf(false) }
    var name by remember { mutableStateOf("") }
    var userId by remember { mutableStateOf("") }
    var resolved by remember { mutableStateOf<String?>(null) }
    var binding by remember { mutableStateOf<JSONObject?>(null) }
    var connecting by remember { mutableStateOf(true) }
    var connectionLoaded by remember { mutableStateOf(false) }
    var awaitingX by remember { mutableStateOf(false) }
    val social = remember(ops, address) { GatewaySocial(ops, address) }
    val context = LocalContext.current
    val focus = LocalFocusManager.current
    fun clearResult() {
        resolved = null
        if (!connecting) actions.message = null
    }
    fun refresh() {
        focus.clearFocus()
        connecting = true
        resolved = null
        awaitingX = false
        connectionLoaded = false
        binding = null
        actions.run({ social.finishPending() }) { binding = it; connectionLoaded = true }
    }
    LaunchedEffect(social) { refresh() }
    BackHandler(enabled = resolved != null) { if (!actions.busy) clearResult() }
    ZcashHeading("Discover")
    Surface(shape = RoundedCornerShape(20.dp), color = MaterialTheme.colorScheme.surfaceContainer) {
        Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                listOf("Zcash name", "Tip on X").forEachIndexed { index, label ->
                    val x = index == 1
                    FilterChip(selected = isX == x, onClick = {
                        if (isX != x) {
                            focus.clearFocus()
                            isX = x
                            name = ""
                            userId = ""
                            clearResult()
                        }
                    }, enabled = !actions.busy, modifier = Modifier.weight(1f), label = { Text(walletText(label)) })
                }
            }
            OutlinedTextField(name, { name = it; clearResult() }, enabled = !actions.busy, singleLine = true,
                label = { Text(walletText(if (isX) "X handle" else "Zcash name")) }, modifier = Modifier.fillMaxWidth(),
                keyboardOptions = KeyboardOptions(autoCorrectEnabled = false, keyboardType = KeyboardType.Ascii,
                    imeAction = if (isX) ImeAction.Next else ImeAction.Done), shape = RoundedCornerShape(14.dp))
            if (isX) OutlinedTextField(userId, { value ->
                userId = value.map { if (it.isDigit()) it.digitToInt().digitToChar() else it }.joinToString("")
                clearResult()
            }, enabled = !actions.busy, singleLine = true, label = { Text(walletText("Numeric account ID")) },
                modifier = Modifier.fillMaxWidth(), shape = RoundedCornerShape(14.dp),
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number, imeAction = ImeAction.Done))
            val reviewed = resolved
            if (reviewed != null) DiscoverAddress(if (isX) "Verified Tip recipient" else "Verified ZNS recipient", reviewed)
            if (!connecting) GatewayFeedback(actions, if (isX) "Loading…" else "Verifying Zcash name…")
            val inputOK = if (isX) name.trim().removePrefix("@").matches(Regex("[a-zA-Z0-9_]{1,15}")) &&
                userId.matches(Regex("[0-9]{1,20}")) else name.isNotBlank()
            GatewayAction(if (reviewed == null) "Find recipient" else "Continue with this recipient", !actions.busy && inputOK) {
                focus.clearFocus()
                connecting = false
                // Snapshot the exact request on the main thread. Failed rechecks invalidate the old result.
                val handle = name
                val account = userId
                val x = isX
                resolved = null
                actions.run({
                    val found = if (x) ops.resolveX(handle, account) else ops.resolveName(handle)
                    check(reviewed == null || reviewed == found) { "The gateway did not return a verified recipient." }
                    found
                }) { result ->
                    if (name == handle && userId == account && x == isX) {
                        if (reviewed == null) resolved = result else onSend(result)
                    }
                }
            }
        }
    }
    Text(walletText("My X connection"), style = MaterialTheme.typography.titleLarge)
    val replacement = binding?.takeIf { it.optBoolean("replacementRequired") }
    val connected = binding?.takeUnless { it.optBoolean("revoked") || it.optBoolean("replacementRequired") }
    if (connecting) GatewayFeedback(actions)
    if (awaitingX) Text(walletText("Waiting for X verification in your browser…"),
        style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
    if (connectionLoaded) {
        when {
            replacement != null -> {
                Text("@${replacement.text("handle")}", style = MaterialTheme.typography.titleMedium)
                Text(walletText("This X account receives tips at another address. Updating it changes the destination for tips from every device."))
                DiscoverAddress("Current receiving address", replacement.text("address"))
                DiscoverAddress("New receiving address", address)
            }
            connected != null -> Text("@${connected.text("handle")}", style = MaterialTheme.typography.titleMedium)
            else -> Text(walletText("Connect X to receive tips at your wallet address."),
                color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        OutlinedButton(onClick = {
            focus.clearFocus()
            connecting = true
            resolved = null
            actions.run({ social.start(connected != null) }) {
                try {
                    context.startActivity(Intent(Intent.ACTION_VIEW, it))
                    awaitingX = true
                    connectionLoaded = false
                    binding = null
                } catch (_: android.content.ActivityNotFoundException) {
                    actions.message = "Could not open X. Please try again."
                }
            }
        }, enabled = !actions.busy, modifier = Modifier.fillMaxWidth()) {
            Text(walletText(if (replacement != null) "Verify X and replace address" else if (connected == null) "Connect X" else "Disconnect X"))
        }
    }
    TextButton(onClick = ::refresh, enabled = !actions.busy, modifier = Modifier.fillMaxWidth()) { Text(walletText("Refresh status")) }
}
