package xyz.zucchinifi.wallet

import android.content.ClipData
import android.content.ClipboardManager
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.Image
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import org.json.JSONObject
import java.text.DateFormat
import java.util.Date

private data class SwapPreview(val draft: SwapDraft, val result: JSONObject, val obtained: Long)

@Composable
internal fun GatewaySwap(
    ops: GatewayOperations, actions: GatewayActions, transparent: String?,
    authorize: ((() -> Unit) -> Unit), scroll: ScrollState,
) {
    var assets by remember { mutableStateOf<List<GatewayAsset>>(emptyList()) }
    var started by remember { mutableStateOf(false) }
    var orders by remember { mutableStateOf<List<JSONObject>>(emptyList()) }
    var inputs by remember { mutableStateOf(SwapInputs()) }
    var preview by remember(transparent) { mutableStateOf<SwapPreview?>(null) }
    var order by remember { mutableStateOf<JSONObject?>(null) }
    var history by remember { mutableStateOf(false) }
    var includeArchived by remember { mutableStateOf(false) }
    var needsCheck by remember { mutableStateOf(false) }
    val focus = LocalFocusManager.current
    val locale = LocalConfiguration.current.locales[0]

    fun resetInputs(next: SwapInputs) {
        focus.clearFocus()
        inputs = next
        preview = null
        actions.message = null
    }
    fun loadAssets() = actions.load({ ops.assets() }) { assets = it }
    fun loadHistory() {
        focus.clearFocus()
        actions.run({ ops.history() }) { orders = it; history = true }
    }
    fun back() {
        if (actions.busy) return
        when {
            order != null -> {
                order = null
                if (history) loadHistory()
            }
            history -> history = false
            else -> preview = null
        }
        actions.message = null
    }
    fun requestQuote(draft: SwapDraft) {
        focus.clearFocus()
        actions.run({ SwapPreview(draft, ops.preview(draft), gatewayNow()) }) { preview = it }
    }

    BackHandler(enabled = order != null || history || preview != null, onBack = ::back)
    LaunchedEffect(Unit) { started = true; loadAssets() }
    LaunchedEffect(order?.optString("id"), preview, history) { scroll.scrollTo(0) }
    val current = order
    val quoted = preview
    val enabled = !actions.busy
    when {
        current != null -> key(current.text("id")) {
            SwapDetails(current, actions, ops, authorize, ::back, needsCheck,
                requireCheck = { needsCheck = true },
                updated = { order = it; needsCheck = false },
                archive = {
                    actions.run({ ops.archive(current.text("id")); ops.history() }) {
                        orders = it
                        order = null
                        history = true
                    }
                })
        }
        history -> {
            SwapHeader("Swap history", "Back", enabled, ::back)
            SwapHistory(orders, includeArchived, enabled, { includeArchived = it },
                open = { order = it; needsCheck = true },
                restore = { id -> actions.run({ ops.restoreSwap(id); ops.history() }) { orders = it } })
            actions.message?.let { ErrorText(it) }
        }
        quoted != null -> {
            SwapHeader("Review swap", "Edit", enabled, ::back)
            SwapQuote(quoted, actions, refresh = { requestQuote(quoted.draft) }) {
                actions.run({ ops.createSwap(quoted.draft, quoted.result, quoted.obtained) }) {
                    resetInputs(inputs.copy(amount = "", address = ""))
                    order = it
                    needsCheck = false
                }
            }
        }
        else -> {
            SwapHeader("Swap", "History", enabled, ::loadHistory)
            val zec = assets.firstOrNull { it.id == GatewayOperations.ZEC && it.decimals == 8 }
            val external = assets.filter { it.id != GatewayOperations.ZEC }
            val asset = external.firstOrNull { it.id == inputs.selected } ?: external.firstOrNull()
            if (zec == null || asset == null) {
                if (!started || !enabled) Text(walletText("Loading Swap routes…"), color = MaterialTheme.colorScheme.onSurfaceVariant)
                else {
                    ErrorText(actions.message ?: "Swap assets are unavailable.")
                    GatewayAction("Retry", true, ::loadAssets)
                }
                return
            }
            val (_, sendZec, amount, address) = inputs
            val source = if (sendZec) zec else asset
            val destination = if (sendZec) asset else zec
            SwapComposer(ops.gateway.nearCatalog, external, source, destination, enabled, amount, address,
                changeAmount = { inputs = inputs.copy(amount = it); actions.message = null },
                changeAddress = { inputs = inputs.copy(address = it); actions.message = null },
                reverse = { resetInputs(inputs.reverse()) },
                select = { if (it.id != asset.id) resetInputs(inputs.select(it.id)) })
            val walletAddress = transparent.orEmpty()
            if (address.isNotEmpty() && !inputs.validAddress()) ErrorText(if (sendZec) "Paste recipient address" else "Paste your refund address")
            if (walletAddress.isBlank()) ErrorText("Synchronize before swapping.")
            actions.message?.let { ErrorText(it) }
            SwapButton(if (enabled) "Preview quote" else "Requesting quote…",
                enabled && amount.isNotBlank() && inputs.validAddress() && walletAddress.isNotBlank()) {
                val draft = try {
                    inputs.draft(zec, asset, walletAddress, locale)
                } catch (_: IllegalArgumentException) {
                    actions.message = when {
                        amount.length <= 160 && nearAmount(amount, locale).toBigDecimalOrNull()?.signum() == 0 -> "The amount must be greater than zero."
                        sendZec -> "Enter a ZEC amount with no more than 8 decimal places."
                        else -> "Check the amounts before continuing."
                    }
                    return@SwapButton
                }
                requestQuote(draft)
            }
            SwapDisclosure("This swap uses public Zcash addresses and is fulfilled by NEAR Intents (1Click).")
        }
    }
}

@Composable
private fun SwapQuote(preview: SwapPreview, actions: GatewayActions, refresh: () -> Unit, create: () -> Unit) {
    val (draft, result, obtained) = preview
    val quote = result.getJSONObject("quote")
    val destination = draft.destination
    val now = swapTime(obtained + 60)
    val live = now in obtained until obtained + 60
    SwapPanel {
        SwapLine("You pay", draft.source.format(draft.amount) + " " + draft.source.label)
        SwapLine("Estimated receive", destination.format(quote.text("amountOutAtomic")) + " " + destination.label, true)
        HorizontalDivider()
        SwapLine("Minimum received", destination.format(quote.text("minimumAmountOutAtomic")) + " " + destination.symbol)
        SwapLine("Swap fee", result.swapFee() ?: walletText("None quoted"))
        SwapLine("Slippage limit", "1%")
        fun fee(key: String, asset: GatewayAsset) = (quote.opt(key) as? String)
            ?.takeIf { GatewayOperations.amountPattern.matches(it) }?.let { asset.format(it) + " " + asset.symbol }
        fee("withdrawFeeAtomic", destination)?.let { SwapLine("Withdrawal fee", it) }
        fee("refundFeeAtomic", draft.source)?.let { SwapLine("Fee if refunded", it) }
        quote.optLong("timeEstimateSeconds").takeIf { it in 1..86400 }?.let {
            SwapLine("Estimated time", walletText("About {{minutes}} min").replace("{{minutes}}", ((it + 59) / 60).toString()))
        }
        if (live) SwapLine("Quote deadline", swapDate(obtained + 60, timeOnly = true))
    }
    SwapAddresses(draft.recipient, draft.refund)
    if (live) SwapDisclosure("Rates can change. You’ll see the final deposit instructions before sending funds.")
    else ErrorText("This payment quote expired. Review a new quote.")
    actions.message?.let { ErrorText(it) }
    SwapButton(when {
        actions.busy -> "Preparing swap…"
        live -> "Get deposit instructions"
        else -> "Refresh quote"
    }, !actions.busy) {
        if (gatewayNow() in obtained until obtained + 60 && live) create() else refresh()
    }
}

private fun JSONObject.swapFee(): String? = if (isNull("appFeeBps")) null
    else getInt("appFeeBps").toBigDecimal().movePointLeft(2).stripTrailingZeros().toPlainString() + "%"

private fun swapDate(epoch: Long, timeOnly: Boolean = false): String {
    val format = if (timeOnly) DateFormat.getTimeInstance(DateFormat.MEDIUM)
        else DateFormat.getDateTimeInstance(DateFormat.MEDIUM, DateFormat.MEDIUM)
    return format.format(Date(epoch * 1000))
}

@Composable
private fun swapTime(until: Long): Long {
    var time by remember(until) { mutableLongStateOf(gatewayNow()) }
    LaunchedEffect(until) {
        while (time < until) { delay(1000); time = gatewayNow() }
    }
    return time
}

private fun JSONObject.swapStatus() = SwapStatus(
    text("state"), getLong("expiry"), opt("walletSubmission") as? String, !isNull("txid"),
    optBoolean("depositDetected"), optBoolean("archived"),
)

@Composable
private fun SwapHistory(
    orders: List<JSONObject>, includeArchived: Boolean, enabled: Boolean,
    toggle: (Boolean) -> Unit, open: (JSONObject) -> Unit, restore: (String) -> Unit,
) {
    val now = swapTime(orders.maxOfOrNull { it.optLong("expiry") } ?: 0)
    if (orders.any { it.optBoolean("archived") }) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Text(walletText("Show discarded requests"), Modifier.weight(1f))
            Switch(includeArchived, toggle, enabled = enabled)
        }
    }
    val visible = orders.filter { includeArchived || !it.optBoolean("archived") }
    if (visible.isEmpty()) {
        SwapPanel {
            Icon(painterResource(R.drawable.ph_history), null, tint = MaterialTheme.colorScheme.primary)
            Text(walletText("No swaps yet"), style = MaterialTheme.typography.titleMedium)
            Text(walletText("Your swaps will appear here."), color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
    visible.forEach { row ->
        val archived = row.optBoolean("archived")
        Surface(color = MaterialTheme.colorScheme.surfaceContainer, shape = RoundedCornerShape(18.dp)) {
            Row(Modifier.fillMaxWidth().clickable(enabled && !archived, role = Role.Button) { open(row) }
                .padding(16.dp), verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(5.dp)) {
                    Text(row.text("input") + " " + row.text("source"), style = MaterialTheme.typography.titleMedium)
                    Text("≈ " + row.text("output") + " " + row.text("destination"), style = MaterialTheme.typography.bodyMedium)
                    Text(walletText(row.swapStatus().label(now)), color = swapTint(row), style = MaterialTheme.typography.labelLarge)
                    if (row.has("createdAt")) Text(swapDate(row.getLong("createdAt")),
                        color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodySmall)
                    if (archived) OutlinedButton(enabled = enabled, onClick = { restore(row.text("id")) }) {
                        Text(walletText("Restore request"))
                    }
                }
                if (!archived) Icon(painterResource(R.drawable.ph_next), null, Modifier.size(20.dp))
            }
        }
    }
}

@Composable
private fun swapTint(order: JSONObject) = when (order.text("state")) {
    "SUCCESS" -> MaterialTheme.colorScheme.tertiary
    "FAILED", "INCOMPLETE_DEPOSIT" -> MaterialTheme.colorScheme.error
    else -> MaterialTheme.colorScheme.primary
}

@Composable
private fun SwapDetails(
    order: JSONObject, actions: GatewayActions, ops: GatewayOperations, authorize: ((() -> Unit) -> Unit),
    back: () -> Unit, needsCheck: Boolean, requireCheck: () -> Unit, updated: (JSONObject) -> Unit,
    archive: () -> Unit,
) {
    val id = order.text("id")
    val terminal = order.text("state") in GatewayOperations.terminalStates
    val sendZec = order.text("sourceId") == GatewayOperations.ZEC
    val status = order.swapStatus()
    val expiry = status.expiry
    var review by remember { mutableStateOf<JSONObject?>(null) }
    var discarding by remember { mutableStateOf(false) }
    var tracking by remember { mutableStateOf(false) }
    val proposal = review
    val now = swapTime(if (terminal) 0 else expiry)
    val live = status.canDeposit(now, needsCheck)
    val enabled = !actions.busy
    HoldGatewayReview(proposal != null)
    fun refresh() = actions.run({ ops.refreshSwap(id) }, updated)
    fun closeReview() { review = null; actions.message = null }
    BackHandler(enabled = proposal != null || tracking) {
        if (enabled) { closeReview(); tracking = false }
    }
    LaunchedEffect(terminal, proposal) {
        if (!terminal && proposal == null) {
            if (needsCheck && !actions.busy) refresh()
            while (true) {
                delay(20_000)
                if (!actions.busy && !discarding && !tracking) refresh()
            }
        }
    }
    SwapHeader(if (proposal == null) "Swap details" else "Review ZEC deposit",
        if (proposal == null) "Back" else "Cancel", enabled) { if (proposal == null) back() else closeReview() }
    SwapPanel {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            val tint = swapTint(order)
            Icon(painterResource(if (order.text("state") == "SUCCESS") R.drawable.ph_check else R.drawable.ph_swap),
                null, Modifier.size(20.dp), tint)
            Text(walletText(if (needsCheck && !terminal) {
                if (actions.busy) "Checking status…" else "Review the provider status before starting another deposit."
            } else status.label(now)), style = MaterialTheme.typography.titleMedium, color = tint)
        }
        HorizontalDivider()
        SwapLine("Deposit amount", order.text("input") + " " + order.text("source"), true)
        SwapLine("Estimated receive", order.text("output") + " " + order.text("destination"))
        (order.opt("minimum") as? String)?.let { SwapLine("Minimum received", it + " " + order.text("destination").substringBefore(" · ")) }
        order.swapFee()?.let { SwapLine("Swap fee", it) }
        if (status.unpaid) SwapLine("Deposit deadline", swapDate(expiry))
        if (proposal != null) {
            val fee = proposal.getLong("feeZatoshis").toBigDecimal().movePointLeft(8)
            val total = proposal.getLong("amountZatoshis").toBigDecimal().movePointLeft(8) + fee
            SwapLine("Network fee", fee.stripTrailingZeros().toPlainString() + " ZEC")
            SwapLine("Total", total.stripTrailingZeros().toPlainString() + " ZEC", true)
        }
    }
    actions.message?.let { ErrorText(it) }
    if (proposal != null) {
        val valid = live && now < proposal.getLong("expiresAt")
        if (valid) {
            SwapDeposit(order, external = false)
            SwapDisclosure("This deposit is public. The recipient and amount are visible on the blockchain.")
            SwapButton("Confirm swap deposit", enabled) {
                authorize {
                    if (review === proposal) {
                        review = null
                        // A broadcast may have succeeded even if the following gateway call failed.
                        // Reconcile with the native journal before offering another deposit.
                        requireCheck()
                        if (gatewayNow() < expiry) actions.run({ ops.submitDeposit(proposal, id) }, updated)
                        else actions.message = "Reservation expired. Do not send payment."
                    }
                }
            }
        } else ErrorText("This review expired. Review the payment again.")
        TextButton(onClick = ::closeReview, enabled = enabled) { Text(walletText("Cancel review")) }
        return
    }
    if (live) {
        if (sendZec) {
            SwapDisclosure("This deposit is public. The recipient and amount are visible on the blockchain.")
            SwapButton("Review ZEC deposit", enabled) {
                requireCheck()
                actions.run({ ops.reviewDeposit(id) }) { updated(order); review = it }
            }
        } else if (!tracking) SwapDeposit(order, external = true)
    } else if (!terminal && !needsCheck && status.unpaid) {
        ErrorText("Reservation expired. Do not send payment.")
    } else if (!terminal && !status.unpaid) {
        SwapDisclosure("Do not pay again.")
    }
    if (!terminal) {
        OutlinedButton(onClick = ::refresh, enabled = enabled, modifier = Modifier.fillMaxWidth()) {
            Icon(painterResource(R.drawable.ph_refresh), null, Modifier.size(18.dp))
            Spacer(Modifier.width(8.dp))
            Text(walletText("Refresh status"))
        }
        if (!sendZec && order.isNull("txid") && !order.isNull("sourceChain")) {
            if (tracking) SwapTrack(order.text("sourceChain"), enabled, cancel = { tracking = false }) { hash ->
                requireCheck()
                actions.run({ ops.track(id, hash) }) { tracking = false; updated(it) }
            } else TextButton(onClick = { tracking = true }, enabled = enabled) { Text(walletText("Already sent? Track deposit")) }
        }
    }
    SwapAddresses(order.text("recipient"), order.text("refund"))
    val copy = swapClipboard()
    (order.opt("txid") as? String)?.let { CopyValue("Deposit transaction ID", it, copy, shorten = true) }
    CopyValue("Support reference", id, copy, shorten = true)
    if (status.unpaid && !needsCheck && !tracking && !order.optBoolean("archived")) {
        TextButton(onClick = { discarding = true }, enabled = enabled) { Text(walletText("Discard unused request")) }
        if (discarding) AlertDialog(
            onDismissRequest = { discarding = false },
            title = { Text(walletText("Discard unused request?")) },
            text = { Text(walletText("This does not cancel the provider order. Do not discard it if you have already sent funds.")) },
            confirmButton = {
                TextButton(enabled = enabled, onClick = { discarding = false; requireCheck(); archive() }) { Text(walletText("Discard request")) }
            },
            dismissButton = { TextButton(onClick = { discarding = false }) { Text(walletText("Cancel")) } },
        )
    }
}

@Composable
private fun swapClipboard(): (String) -> Unit {
    val context = LocalContext.current
    val label = walletText("Swap details")
    return { text ->
        context.getSystemService(ClipboardManager::class.java).setPrimaryClip(ClipData.newPlainText(label, text))
    }
}

@Composable
private fun SwapDeposit(order: JSONObject, external: Boolean) {
    val address = order.text("deposit")
    val copy = swapClipboard()
    SwapPanel {
        if (external) {
            val network = order.text("source").substringAfter(" · ")
            Text(walletText("Use the {{network}} network only").replace("{{network}}", network),
                style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.primary)
            Text(walletText("Send only the asset and amount shown before the deposit deadline."),
                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        (order.opt("memo") as? String)?.takeIf { it.isNotEmpty() }?.let {
            CopyValue("Required deposit memo", it, copy)
            if (external) Text(walletText("The QR contains only the address. Include this memo when sending."),
                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.primary)
        }
        CopyValue("Deposit address", address, copy)
        if (external) {
            val qr = remember(address) { runCatching { addressQr(address).asImageBitmap() }.getOrNull() }
            if (qr != null) Image(qr, walletText("Swap deposit address QR code"),
                Modifier.align(Alignment.CenterHorizontally).size(164.dp).clip(RoundedCornerShape(10.dp)))
        }
    }
}

@Composable
private fun SwapTrack(chain: String, enabled: Boolean, cancel: () -> Unit, track: (String) -> Unit) {
    var hash by remember { mutableStateOf("") }
    val valid = GatewayOperations.validTransactionId(chain, hash)
    SwapPanel {
        OutlinedTextField(hash, { hash = it.trim() }, singleLine = true, enabled = enabled,
            label = { Text(walletText("Origin transaction ID")) },
            keyboardOptions = KeyboardOptions(autoCorrectEnabled = false, keyboardType = KeyboardType.Ascii),
            modifier = Modifier.fillMaxWidth(), isError = hash.isNotEmpty() && !valid)
        if (hash.isNotEmpty() && !valid) ErrorText("Enter a valid transaction ID for the sending network, not an address or URL.")
        SwapButton("Track deposit", enabled && valid) { track(hash) }
        TextButton(onClick = cancel, enabled = enabled) { Text(walletText("Cancel")) }
    }
}
