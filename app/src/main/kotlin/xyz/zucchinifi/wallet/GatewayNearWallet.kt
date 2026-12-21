package xyz.zucchinifi.wallet

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.Image
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalResources
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.sp
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import org.json.JSONObject
import java.math.BigDecimal
import java.math.RoundingMode
import java.text.NumberFormat
import java.util.Currency

// A local signature check has three outcomes. Unknown permits only a status refresh.
internal data class NearOrderActions(
    val state: String, val safeToRetry: Boolean, val signed: Boolean?, val deposited: Boolean, val authorized: Boolean,
) {
    val terminal = safeToRetry && state in setOf("COMPLETE", "REFUNDED", "CANCELLED", "EXPIRED", "FAILED")
    val reviewable = signed == false && !deposited && state in setOf("QUOTED", "AWAITING_DEPOSIT", "PREPARED")
    val cancellable = signed == false && !deposited && !authorized && !safeToRetry &&
        state in setOf("QUOTE_PENDING", "QUOTED", "AWAITING_DEPOSIT")
    val recoverable = !terminal && signed != null && state !in setOf("SUBMITTED", "PROCESSING") &&
        (signed || deposited || state in setOf("RECOVERY_REQUIRED", "QUOTE_PENDING"))
}

@Composable
internal fun GatewayNearWallet(ops: GatewayOperations, authorize: ((() -> Unit) -> Unit), scroll: ScrollState) {
    val scope = rememberCoroutineScope()
    val holds = LocalGatewayHolds.current
    val actions = remember { GatewayActions(scope, holds) }
    val payments = remember(ops) { NearPayments(ops) }
    val resources = LocalResources.current
    var holdings by remember { mutableStateOf<PrivateHoldings?>(null) }
    var enabled by remember { mutableStateOf(false) }
    var catalog by remember { mutableStateOf<Map<String, GatewayAsset>>(emptyMap()) }
    var history by remember { mutableStateOf<List<JSONObject>?>(null) }
    var draft by remember { mutableStateOf<NearDraft?>(null) }
    var selected by remember { mutableStateOf<JSONObject?>(null) }
    var approval by remember { mutableStateOf<NearApproval?>(null) }
    var reserving by remember { mutableStateOf(false) }
    var inspect by remember { mutableStateOf(false) }
    var signed by remember { mutableStateOf<Boolean?>(null) }
    var hidden by remember { mutableStateOf(false) }
    HoldGatewayReview(approval != null)

    fun refresh() {
        enabled = false
        actions.load({
            val portfolio = ops.privateBalances()
            val capability = try {
                payments.executionAvailable()
            } catch (cancelled: kotlinx.coroutines.CancellationException) {
                throw cancelled
            } catch (_: Exception) { false }
            portfolio to capability
        }) { (portfolio, capability) ->
            holdings = portfolio
            catalog = portfolio.assets.associateBy { it.id }
            enabled = capability
        }
    }
    fun home() {
        selected = null
        history = null
        draft = null
        approval = null
        reserving = false
        refresh()
    }
    fun open(order: JSONObject) {
        selected = order
        approval = null
        reserving = false
        signed = null
        inspect = order.text("mode") == "execution"
        actions.message = null
    }
    fun loadHistory() = actions.run({
        // Use bundled asset identities so an offline receipt never depends on a live price lookup.
        val assets = resources.openRawResource(R.raw.intents_assets_v1).bufferedReader().use {
            JSONObject(it.readText()).objects("assets", 512).associate { row ->
                val id = row.text("assetId")
                id to GatewayAsset(id, row.text("symbol"), row.text("blockchain"), row.getInt("decimals"), null)
            }
        }
        // Interrupted quote reservations have a zero server timestamp. Keep them reachable.
        payments.history().sortedByDescending { it.text("state") == "QUOTE_PENDING" } to assets
    }) { (orders, assets) ->
        catalog = assets
        history = orders
        selected = null
        draft = null
        reserving = false
    }
    fun back() {
        if (actions.busy) return
        actions.message = null
        when {
            approval != null -> approval = null
            selected != null && history != null -> loadHistory()
            selected?.optString("mode") == "preview" && !reserving -> selected = null
            selected == null && draft != null -> draft = null
            else -> home()
        }
    }
    val order = selected
    val current = holdings
    val form = draft
    val saved = history
    val homeScreen = order == null && form == null && saved == null
    BackHandler(enabled = !homeScreen, onBack = ::back)
    LaunchedEffect(ops.session) { refresh() }
    LaunchedEffect(order, actions.busy, inspect) {
        if (order != null && inspect && !actions.busy) {
            // A failed network call may already have committed a signed transaction locally.
            inspect = false
            val previous = actions.message
            actions.run({ payments.hasSignedSubmission(order.text("operationId")) }) {
                if (selected === order) { signed = it; actions.message = previous }
            }
        }
    }
    LaunchedEffect(order?.optString("operationId"), approval, saved != null, form?.route) { scroll.scrollTo(0) }
    if (!homeScreen) {
        when {
            order != null -> ZcashHeading(when {
                approval != null -> "Final approval"
                order.text("mode") == "preview" -> "Preview quote"
                signed == true && order.text("state") in setOf("AWAITING_DEPOSIT", "PREPARED") -> "Approval saved"
                else -> nearState(order.text("state"))
            })
            saved != null -> ZcashHeading("Payment history")
            form != null -> ZcashHeading(form.route.title)
        }
    }
    if (actions.busy) LinearProgressIndicator(Modifier.fillMaxWidth())
    when {
        order != null -> {
            val request = order.getJSONObject("request")
            val route = request.nearRoute()
            val state = order.text("state")
            val evidence = order.getJSONObject("evidence")
            val flags = NearOrderActions(state, evidence.optBoolean("safeToRetry"), signed,
                !evidence.isNull("fundingTransactionHash"), !order.isNull("authorization"))
            val preview = request.text("mode") == "preview"
            val review = approval
            val terminal = flags.terminal
            val ready = flags.reviewable
            val deadline = remember(order, review) {
                if (order.isNull("quote")) null else minOf(NearChecks.cutoff(order),
                    review?.proposal?.optLong("expiresAt", Long.MAX_VALUE) ?: Long.MAX_VALUE)
            }
            val countDown = deadline != null && (preview || ready) && !reserving
            var now by remember(order, review, countDown) { mutableLongStateOf(gatewayNow()) }
            LaunchedEffect(countDown, deadline, order) {
                if (countDown && deadline != null) while (now < deadline) { delay(1000); now = gatewayNow() }
            }
            val expired = deadline == null || now >= deadline
            LaunchedEffect(expired, review) {
                if (expired && review != null && approval === review) {
                    approval = null
                    actions.message = "This review expired. Review the payment again."
                }
            }
            var confirmRecovery by remember(order) { mutableStateOf(false) }
            val canAct = enabled && !actions.busy && !terminal
            val known = catalog.containsKey(request.text("originAssetId")) && catalog.containsKey(request.text("destinationAssetId"))
            fun checkStatus() {
                if (selected === order && approval == null && !actions.busy)
                    actions.run({ payments.refresh(order) }, ::open)
            }
            NearReceipt(order, catalog, review, deadline, if (countDown) deadline?.minus(now) else null)
            actions.message?.let { ErrorText(it) }
            when {
                reserving -> if (!actions.busy) {
                    ErrorText("The Intents response could not be verified. Check the saved payment before trying again.")
                    GatewayAction("Payment history", true, ::loadHistory)
                }
                terminal -> Unit
                !enabled -> Text(walletText("Payments and new deposits are unavailable. Balances, previews and history remain available."))
                expired && (preview || ready) -> ErrorText(if (preview) "This estimate expired. Go back to refresh it."
                    else "Approval expired. Check the payment status before retrying.")
                review != null -> {
                    val label = when (route) {
                        NearRoute.FUND -> "Approve ZEC deposit"
                        NearRoute.CONVERT -> "Approve and convert"
                        NearRoute.SEND -> "Approve and send"
                    }
                    GatewayAction(label, canAct && ready && known) {
                        authorize {
                            if (selected === order && approval === review && enabled && !actions.busy && signed == false) {
                                approval = null
                                if (deadline == null || gatewayNow() >= deadline) {
                                    actions.message = "This review expired. Review the payment again."
                                } else {
                                    signed = null
                                    inspect = true
                                    actions.run({ payments.approve(review) }, ::open)
                                }
                            }
                        }
                    }
                }
                preview -> {
                    Text(walletText("Rates can change. The execution quote is created only after confirmation."),
                        style = MaterialTheme.typography.bodySmall)
                    GatewayAction("Continue to approval", canAct && known && current?.pendingId == null) {
                        if (!reserving && !actions.busy && selected === order) {
                            reserving = true
                            actions.run({ payments.reserve(order) }, ::open)
                        }
                    }
                }
                ready -> GatewayAction(when (route) {
                    NearRoute.FUND -> "Review ZEC deposit"
                    NearRoute.CONVERT -> "Review conversion"
                    NearRoute.SEND -> "Review payment"
                }, canAct && known) {
                    actions.run({ payments.review(order) }) { result ->
                        selected = result.order
                        approval = result
                    }
                }
            }
            if (!preview && !terminal && review == null) {
                if (signed == true || flags.deposited) Text(walletText("Do not pay again."), color = MaterialTheme.colorScheme.primary)
                if (flags.recoverable && enabled) {
                    GatewayAction("Recover payment", canAct && known) { confirmRecovery = true }
                    if (confirmRecovery) AlertDialog(onDismissRequest = { confirmRecovery = false },
                        title = { Text(walletText("Recover payment")) },
                        text = { Text(walletText(if (signed == true) "Resume the saved payment. No new transaction will be signed."
                            else "Check payment status")) },
                        confirmButton = { TextButton(onClick = {
                            authorize {
                                if (confirmRecovery && selected === order && approval == null && enabled && !actions.busy) {
                                    confirmRecovery = false
                                    signed = null
                                    inspect = true
                                    actions.run({ payments.recover(order) }, ::open)
                                }
                            }
                        }) { Text(walletText("Recover payment")) } },
                        dismissButton = { TextButton(onClick = { confirmRecovery = false }) { Text(walletText("Cancel")) } })
                }
                OutlinedButton(onClick = ::checkStatus, enabled = !actions.busy, modifier = Modifier.fillMaxWidth()) {
                    Text(walletText("Check status"))
                }
                if (enabled && flags.cancellable)
                    TextButton(enabled = !actions.busy && !confirmRecovery, onClick = {
                        if (selected === order && signed == false && !actions.busy && !confirmRecovery)
                            actions.run({ payments.cancelUnsigned(order) }, ::open)
                    }) { Text(walletText("Cancel request")) }
                // A second private login invalidates the active session on the gateway.
                // Pause scheduled refreshes for the entire cancellation or recovery action.
                LaunchedEffect(order, confirmRecovery, actions.busy) {
                    if (!confirmRecovery && !actions.busy) { delay(20_000); checkStatus() }
                }
            }
            if (!preview && review == null) NearEvidence(order)
        }
        saved != null -> {
            actions.message?.let { ErrorText(it) }
            NearHistory(saved, catalog, !actions.busy, ::open)
        }
        form != null && current != null -> {
            NearForm(ops.gateway.nearCatalog, current, form, actions.busy, { draft = it; actions.message = null }) { source, target, amount ->
                actions.run({ payments.preview(if (form.route == NearRoute.FUND) "fund" else "pay",
                    source, target, amount, form.recipient, form.route == NearRoute.CONVERT) }, ::open)
            }
            actions.message?.let { ErrorText(it) }
        }
        else -> {
            fun start(next: NearDraft) { draft = next; actions.message = null }
            NearPortfolio(current, actions.busy, actions.message != null, hidden, { hidden = !hidden },
                send = { start(NearDraft(NearRoute.SEND)) }, fund = { start(NearDraft(NearRoute.FUND)) },
                history = ::loadHistory, refresh = ::refresh,
                convert = { start(NearDraft(NearRoute.CONVERT, source = it)) },
                recover = { id -> actions.run({ payments.recoverRemote(id) }, ::open) })
            actions.message?.let { ErrorText(it) }
            if (!enabled && current != null && !actions.busy)
                Text(walletText("Payments and new deposits are unavailable. Balances, previews and history remain available."),
                    style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
    if (!homeScreen) TextButton(enabled = !actions.busy, onClick = ::back, modifier = Modifier.fillMaxWidth()) {
        Text(walletText(when {
            approval != null -> "Cancel review"
            order?.optString("mode") == "preview" && !reserving -> "Edit transfer"
            saved != null && order != null -> "Payment history"
            else -> "Back to wallet"
        }))
    }
}

@Composable
private fun NearPortfolio(
    holdings: PrivateHoldings?, busy: Boolean, failed: Boolean, hidden: Boolean, toggleHidden: () -> Unit,
    send: () -> Unit, fund: () -> Unit,
    history: () -> Unit, refresh: () -> Unit, convert: (String) -> Unit, recover: (String) -> Unit,
) {
    val locale = LocalResources.current.configuration.locales[0]
    val dollars = remember(locale) {
        NumberFormat.getCurrencyInstance(locale).apply {
            currency = Currency.getInstance("USD")
            minimumFractionDigits = 2
            maximumFractionDigits = 2
        }
    }
    val total = holdings?.total
    val balance = when {
        hidden -> "••••"
        total == null -> "—"
        total.signum() > 0 && total < BigDecimal("0.01") -> "<" + dollars.format(BigDecimal("0.01"))
        else -> dollars.format(total)
    }
    Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(22.dp))
        .background(Brush.linearGradient(listOf(Color(0xFF223827), Color(0xFF2C3521))))
        .padding(start = 18.dp, end = 18.dp, top = 5.dp, bottom = 16.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(walletText(if (failed && holdings != null) "Last known balance" else "Total balance") + " · USD",
                style = MaterialTheme.typography.labelLarge, color = Color(0xFFDAE6D7), modifier = Modifier.weight(1f, fill = false))
            IconButton(onClick = toggleHidden) {
                Icon(painterResource(if (hidden) R.drawable.ph_eye_off else R.drawable.ph_eye),
                    walletText(if (hidden) "Show balances" else "Hide balances"),
                    modifier = Modifier.size(19.dp), tint = Color(0xFFDAE6D7))
            }
        }
        val spoken = if (hidden) walletText("Balances hidden") else balance
        Text(balance, Modifier.clearAndSetSemantics { contentDescription = spoken },
            style = MaterialTheme.typography.displaySmall, fontSize = if (balance.length > 11) 28.sp else 40.sp,
            fontWeight = FontWeight.SemiBold, letterSpacing = (-1.5).sp)
        val note = when {
            holdings == null && busy -> "Loading…"
            holdings == null && failed -> "Balance unavailable"
            holdings != null && total == null -> "Price unavailable"
            else -> "Private Intents balance"
        }
        Row(Modifier.padding(top = 10.dp), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            Image(painterResource(R.drawable.near_token), null, Modifier.size(16.dp))
            Text(walletText(note), style = MaterialTheme.typography.labelMedium)
        }
    }
    val canStart = !busy && holdings != null && holdings.pendingId == null
    val zecAvailable = holdings?.assets?.any { it.id == GatewayOperations.ZEC } == true
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        NearAction("Send", R.drawable.ph_send, canStart && holdings != null && holdings.assets.any { it.id in holdings.balances }, send)
        NearAction("Add funds", R.drawable.ph_receive, canStart && zecAvailable, fund)
        NearAction("History", R.drawable.ph_history, !busy, history)
    }
    holdings?.pendingId?.let { id ->
        NearPanel {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Icon(painterResource(R.drawable.ph_clock), null, Modifier.size(18.dp), tint = MaterialTheme.colorScheme.primary)
                Text(walletText("Pending confirmation"), style = MaterialTheme.typography.titleMedium)
            }
            GatewayAction("Check payment status", !busy) { recover(id) }
        }
    }
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Text(walletText("Assets"), Modifier.weight(1f), style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
        TextButton(onClick = refresh, enabled = !busy) { Text(walletText(if (failed) "Retry" else "Refresh")) }
    }
    if (holdings == null) return
    if (holdings.balances.isEmpty()) {
        Surface(shape = RoundedCornerShape(16.dp), color = MaterialTheme.colorScheme.surfaceContainer) {
            Text(walletText("Add funds to get started."), Modifier.fillMaxWidth().padding(16.dp),
                style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        return
    }
    val byId = remember(holdings.assets) { holdings.assets.associateBy { it.id } }
    Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(MaterialTheme.colorScheme.surfaceContainer)) {
        holdings.balances.entries.forEachIndexed { index, (id, atomic) ->
            if (index > 0) HorizontalDivider(Modifier.padding(horizontal = 14.dp))
            val asset = byId[id]
            if (asset == null) {
                // Keep an unrecognized asset visible without attributing a symbol, chain, or price to it.
                SelectionContainer {
                    Column(Modifier.fillMaxWidth().padding(14.dp)) {
                        Text(id, style = MaterialTheme.typography.bodySmall)
                        Text(if (hidden) "••••" else "$atomic ${walletText("Raw units")}", style = MaterialTheme.typography.labelLarge)
                    }
                }
            } else {
                val canConvert = id != GatewayOperations.ZEC && zecAvailable && holdings.pendingId == null
                val amount = asset.format(atomic).toBigDecimal()
                val number = remember(locale) {
                    NumberFormat.getNumberInstance(locale).apply { maximumFractionDigits = 4; roundingMode = RoundingMode.DOWN }
                }
                val units = if (amount.signum() > 0 && amount < BigDecimal("0.0001")) "<" + number.format(BigDecimal("0.0001")) else number.format(amount)
                val price = asset.price?.multiply(amount)
                val actionLabel = walletText("Convert to ZEC")
                Row(Modifier.fillMaxWidth().then(if (canConvert) Modifier.clickable(enabled = !busy, role = Role.Button,
                    onClickLabel = actionLabel) { convert(id) } else Modifier).heightIn(min = 76.dp).padding(horizontal = 14.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    NearHoldingIcon(asset.symbol)
                    Column(Modifier.weight(1f)) {
                        Text(asset.symbol, style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.Bold)
                        Text(asset.label.substringAfter(" · "), style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant)
                        if (canConvert) Text(actionLabel, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.primary)
                    }
                    Column(Modifier.weight(1f), horizontalAlignment = Alignment.End) {
                        val spokenUnits = if (hidden) walletText("Balances hidden") else "${asset.format(atomic)} ${asset.symbol}"
                        Text(if (hidden) "••••" else units, modifier = Modifier.clearAndSetSemantics { contentDescription = spokenUnits },
                            textAlign = TextAlign.End, style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.SemiBold)
                        if (!hidden && price != null) Text(if (price.signum() > 0 && price < BigDecimal("0.01")) "<" + dollars.format(BigDecimal("0.01"))
                            else dollars.format(price), style = MaterialTheme.typography.bodySmall,
                            textAlign = TextAlign.End, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                }
            }
        }
    }
}

@Composable
private fun RowScope.NearAction(label: String, glyph: Int, enabled: Boolean, action: () -> Unit) {
    Column(Modifier.weight(1f).clip(RoundedCornerShape(16.dp)).clickable(enabled = enabled, role = Role.Button, onClick = action)
        .padding(vertical = 4.dp), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(7.dp)) {
        Box(Modifier.size(52.dp).background(MaterialTheme.colorScheme.surfaceContainerHigh, RoundedCornerShape(18.dp)),
            contentAlignment = Alignment.Center) {
            Icon(painterResource(glyph), null, Modifier.size(24.dp), tint = MaterialTheme.colorScheme.primary.copy(alpha = if (enabled) 1f else .4f))
        }
        Text(walletText(label), style = MaterialTheme.typography.labelLarge, textAlign = TextAlign.Center,
            color = MaterialTheme.colorScheme.onSurface.copy(alpha = if (enabled) 1f else .4f))
    }
}

@Composable
internal fun NearHoldingIcon(symbol: String) {
    // All named assets came from the pinned local catalog, including chain and decimals.
    val mark = when (symbol) {
        "ZEC" -> R.drawable.zcash_token
        "USDC" -> R.drawable.usdc_token
        "ETH" -> R.drawable.eth_token
        "BTC" -> R.drawable.btc_token
        "SOL" -> R.drawable.sol_token
        "NEAR" -> R.drawable.near_token
        else -> null
    }
    if (mark != null) Image(painterResource(mark), null, Modifier.size(36.dp))
    else Box(Modifier.size(36.dp).background(MaterialTheme.colorScheme.surfaceContainerHigh, RoundedCornerShape(12.dp)),
        contentAlignment = Alignment.Center) {
        Text(symbol.take(2), style = MaterialTheme.typography.labelSmall, fontWeight = FontWeight.Bold)
    }
}
