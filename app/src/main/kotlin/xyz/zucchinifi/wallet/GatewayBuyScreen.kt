package xyz.zucchinifi.wallet

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalResources
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextDirection
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import org.json.JSONObject
import java.text.DateFormat
import java.util.Date

@Composable
internal fun GatewayBuy(
    ops: GatewayOperations, actions: GatewayActions, base: String?, transparent: String?,
    authorize: ((() -> Unit) -> Unit), onPublicFunds: () -> Unit, scroll: ScrollState,
) {
    val focus = LocalFocusManager.current
    val browser = LocalUriHandler.current
    val purchases = remember(ops, base) { base?.let { GatewayPurchases(ops, it) } }
    var amount by rememberSaveable { mutableStateOf("") }
    var currency by rememberSaveable { mutableStateOf("USD") }
    var options by remember(purchases) { mutableStateOf<BuyOptions?>(null) }
    var orderId by rememberSaveable { mutableStateOf<String?>(null) }
    var inHistory by rememberSaveable { mutableStateOf(false) }
    var rows by remember(purchases) { mutableStateOf<List<JSONObject>>(emptyList()) }
    var loaded by remember(purchases) { mutableStateOf(false) }
    val order = rows.firstOrNull { it.text("buyOrderId") == orderId }
    fun show(current: JSONObject) {
        rows = listOf(current) + rows.filter { it.text("buyOrderId") != current.text("buyOrderId") }
        orderId = current.text("buyOrderId")
        loaded = true
        options = null
    }
    fun back() {
        focus.clearFocus()
        when {
            orderId != null -> orderId = null
            inHistory -> inHistory = false
            else -> options = null
        }
        actions.message = null
    }
    fun loadHistory() {
        val service = purchases ?: return
        focus.clearFocus()
        actions.run({ service.history() }) { rows = it; loaded = true }
    }
    BackHandler(enabled = orderId != null || inHistory || options != null) { if (!actions.busy) back() }
    LaunchedEffect(orderId, inHistory) { scroll.scrollTo(0) }
    LaunchedEffect(purchases, inHistory) {
        if (!loaded && (inHistory || orderId != null)) loadHistory()
    }
    LaunchedEffect(purchases, orderId, loaded) {
        val selected = orderId ?: return@LaunchedEffect
        if (order == null || purchases == null || !loaded) return@LaunchedEffect
        // A resume or a status request only reads the existing gateway record.
        // Submissions and cancellation each require a separate user action.
        while (true) {
            if (!actions.busy) actions.run({ purchases.refresh(selected) }) {
                if (orderId == selected) show(it)
            }
            delay(20_000)
            val state = rows.firstOrNull { it.text("buyOrderId") == selected }?.text("state")
            if (state !in setOf("INTENT_SIGNALING", "CANCEL_PENDING", "ATTESTING", "CONVERTING_TO_ZEC")) break
        }
    }

    if (orderId != null) {
        if (order == null || purchases == null) {
            BuyHeader("Purchase details", "Back", !actions.busy, ::back)
            GatewayFeedback(actions, "Loading purchases…")
            when {
                purchases == null -> Text(walletText("Loading public account addresses…"))
                loaded -> Text(walletText("Purchase not found."))
                !actions.busy -> GatewayAction("Retry", true, ::loadHistory)
            }
            return
        }
        BuyDetails(purchases, order, transparent, actions, authorize, onPublicFunds, ::show, ::back) {
            rows = rows.filter { it.text("buyOrderId") != orderId }
            back()
        }
        return
    }
    if (inHistory) {
        BuyHeader("Purchase history", "Back", !actions.busy, ::back)
        GatewayFeedback(actions, "Loading purchases…")
        if (purchases == null) Text(walletText("Loading public account addresses…"))
        else if (!loaded && !actions.busy) GatewayAction("Retry", true, ::loadHistory)
        if (loaded && rows.isEmpty()) Text(walletText("No purchases yet."), color = MaterialTheme.colorScheme.onSurfaceVariant)
        val locale = LocalResources.current.configuration.locales[0]
        val date = remember(locale) { DateFormat.getDateTimeInstance(DateFormat.MEDIUM, DateFormat.SHORT, locale) }
        rows.forEach { row ->
            Surface(onClick = { actions.message = null; orderId = row.text("buyOrderId") }, enabled = !actions.busy,
                modifier = Modifier.fillMaxWidth(), color = MaterialTheme.colorScheme.surface) {
                Row(Modifier.heightIn(min = 64.dp), verticalAlignment = Alignment.CenterVertically) {
                    Column(Modifier.weight(1f)) {
                        Text(GatewayPurchases.title(row.text("rail")), style = MaterialTheme.typography.titleMedium)
                        Text(walletText(buyStateLabel(row.text("state"))), style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant)
                        Text(date.format(Date(row.getLong("createdAt") * 1000)), style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                    Text(fiatDisplay(row), fontWeight = FontWeight.SemiBold)
                    Icon(painterResource(R.drawable.ph_next), null, Modifier.padding(start = 8.dp).size(14.dp),
                        tint = MaterialTheme.colorScheme.primary)
                }
            }
            HorizontalDivider()
        }
        return
    }

    BuyHeader("Buy Zcash", "History", !actions.busy && purchases != null) {
        focus.clearFocus()
        actions.message = null
        rows = emptyList()
        loaded = false
        options = null
        inHistory = true
    }
    val amountLabel = walletText("Amount in {{asset}}").replace("{{asset}}", currency)
    val valid = amount.matches(Regex("[1-9][0-9]{0,5}"))
    Surface(color = MaterialTheme.colorScheme.surfaceContainer, shape = RoundedCornerShape(20.dp)) {
        Column(Modifier.padding(20.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(walletText("You pay"), style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.onSurfaceVariant)
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                BasicTextField(value = amount, onValueChange = {
                    amount = if (it.length > 6) it else it.map { digit ->
                        if (digit.isDigit()) digit.digitToInt().digitToChar() else digit
                    }.joinToString("")
                    options = null
                    actions.message = null
                }, singleLine = true, enabled = !actions.busy, keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number, imeAction = ImeAction.Done),
                    modifier = Modifier.weight(1f).heightIn(min = 52.dp).semantics { contentDescription = amountLabel },
                    textStyle = MaterialTheme.typography.displaySmall.copy(color = MaterialTheme.colorScheme.onSurface,
                        textDirection = TextDirection.Ltr, fontWeight = FontWeight.SemiBold),
                    cursorBrush = SolidColor(MaterialTheme.colorScheme.primary), decorationBox = { inner ->
                        Box(contentAlignment = Alignment.CenterStart) {
                            if (amount.isEmpty()) Text("0", style = MaterialTheme.typography.displaySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            inner()
                        }
                    })
                Spacer(Modifier.width(8.dp))
                GatewayChoice(currency, GatewayPurchases.currencies.toList(), !actions.busy) {
                    focus.clearFocus()
                    currency = GatewayPurchases.currencies.elementAt(it)
                    options = null
                    actions.message = null
                }
            }
            if (amount.isNotEmpty() && !valid) ErrorText("Enter a whole amount from 1 to 999,999.")
        }
    }
    fun findOptions() {
        if (!valid || base == null || actions.busy) return
        focus.clearFocus()
        options = null
        val requested = amount
        val fiat = currency
        actions.run({ ops.buyOptions(base, requested, fiat) }) {
            if (amount == requested && currency == fiat) options = it
        }
    }
    val found = options
    if (base == null) Text(walletText("Loading public account addresses…"))
    GatewayFeedback(actions, if (found == null) "Finding offers…" else "Getting quote…")
    if (found == null) {
        GatewayAction("Find payment options", !actions.busy && base != null && valid, ::findOptions)
    }
    if (found is BuyOptions.Quotes) {
        var now by remember(found) { mutableLongStateOf(gatewayNow()) }
        LaunchedEffect(found) {
            while (found.rails.any { it.expires > now }) {
                delay(1000)
                now = gatewayNow()
            }
        }
        val live = found.rails.filter { it.expires > now }
        if (live.isEmpty()) Text(walletText("Expired"), color = MaterialTheme.colorScheme.onSurfaceVariant)
        else Text(walletText("Quoted proceeds"), style = MaterialTheme.typography.titleMedium)
        live.forEach { rail ->
            Surface(onClick = {
                val service = purchases ?: return@Surface
                if (rail.expires <= gatewayNow() || options !== found) return@Surface
                focus.clearFocus()
                val requested = amount
                val fiat = currency
                actions.run({ service.preview(requested, fiat, rail) }) { result ->
                    if (options === found && amount == requested && currency == fiat) show(result)
                }
            }, enabled = !actions.busy && purchases != null, color = MaterialTheme.colorScheme.surface) {
                Row(Modifier.fillMaxWidth().heightIn(min = 56.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text(rail.title, Modifier.weight(1f), fontWeight = FontWeight.SemiBold)
                    Text("${rail.estimate} USDC", color = MaterialTheme.colorScheme.primary)
                }
            }
            HorizontalDivider()
        }
    }
    val listings = when (found) {
        is BuyOptions.Marketplace -> found.methods
        is BuyOptions.Quotes -> found.listedMethods
        null -> emptyList()
    }
    if (listings.isNotEmpty()) {
        Surface(shape = RoundedCornerShape(20.dp), color = MaterialTheme.colorScheme.surfaceContainer) {
            Column(Modifier.fillMaxWidth().padding(horizontal = 18.dp, vertical = 14.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(walletText("Listed on Peer"), style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
                Text(listings.joinToString("  ·  "), style = MaterialTheme.typography.bodyLarge,
                    color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
    } else if (found is BuyOptions.Marketplace) {
        Text(walletText("No offers right now. Try another amount or currency."))
    }
    if (found is BuyOptions.Marketplace) {
        Text(walletText("Peer sells USDC in your browser. ZEC conversion is a separate step."),
            style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        GatewayAction(if (listings.isEmpty()) "Check Peer marketplace ↗" else "Continue on Peer ↗", !actions.busy) {
            runCatching { browser.openUri("https://peer.xyz/buy") }.onFailure {
                actions.message = "Could not open the payment app. Try again."
            }
        }
        Text(walletText("Peer login required · external order not tracked by Zucchini · the Zucchini referral fee does not apply."),
            style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
    if (found != null) TextButton(onClick = ::findOptions, enabled = !actions.busy, modifier = Modifier.fillMaxWidth()) {
        Text(walletText("Refresh payment options"))
    }
}

@Composable
private fun BuyHeader(title: String, action: String, enabled: Boolean, onAction: () -> Unit) {
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Text(walletText(title), Modifier.weight(1f).semantics { heading() }, style = MaterialTheme.typography.headlineMedium, fontWeight = FontWeight.Bold)
        if (action == "History") IconButton(onClick = onAction, enabled = enabled) {
            Icon(painterResource(R.drawable.ph_history), walletText(action), Modifier.size(24.dp))
        } else TextButton(onClick = onAction, enabled = enabled) { Text(walletText(action)) }
    }
}

private fun fiatDisplay(order: JSONObject) = "${order.text("fiatAmount").removeSuffix(".00")} ${order.text("fiatCurrency")}"

internal fun buyStateLabel(state: String): String = when (state) {
    "DRAFT" -> "Quote not ready"
    "QUOTED" -> "Review your purchase"
    "INTENT_SIGNALING" -> "Reserving your purchase"
    "AWAITING_FIAT" -> "Awaiting payment"
    "CANCEL_PENDING" -> "Cancelling purchase"
    "CANCELLED" -> "Cancelled"
    "ATTESTING" -> "Verifying payment"
    "BASE_USDC_RECEIVED" -> "Ready to convert to ZEC"
    "CONVERTING_TO_ZEC" -> "Converting to ZEC"
    "SHIELDING" -> "Conversion complete"
    "COMPLETE" -> "Purchase complete"
    "EXPIRED" -> "Expired"
    else -> "Purchase needs attention"
}

@Composable
private fun BuyDetails(
    purchases: GatewayPurchases, order: JSONObject, transparent: String?, actions: GatewayActions,
    authorize: ((() -> Unit) -> Unit), onPublicFunds: () -> Unit, onOrder: (JSONObject) -> Unit, back: () -> Unit, onDiscard: () -> Unit,
) {
    val id = order.text("buyOrderId")
    val state = order.text("state")
    val quote = order.optJSONObject("peerQuote")
    val local = order.optJSONObject("_local")
    var details by remember(id) { mutableStateOf(false) }
    var cancelling by remember(id, state) { mutableStateOf(false) }
    BuyHeader("Purchase details", "Back", !actions.busy, back)
    Surface(color = MaterialTheme.colorScheme.surfaceContainer, shape = RoundedCornerShape(20.dp)) {
        Column(Modifier.fillMaxWidth().padding(20.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(walletText(buyStateLabel(state)), color = MaterialTheme.colorScheme.primary, style = MaterialTheme.typography.labelLarge)
            Text(fiatDisplay(order), fontWeight = FontWeight.Bold, style = MaterialTheme.typography.headlineLarge)
            Text(GatewayPurchases.title(order.text("rail")), color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
    val caption = when (state) {
        "QUOTED" -> "Checkout is unavailable for this quote. No payment is due."
        "INTENT_SIGNALING" -> "Confirming your reservation. Do not pay yet."
        "AWAITING_FIAT" -> if (local?.optBoolean("cancelRequested") == true) "Cancellation is being confirmed. Do not pay the seller."
            else "Verified payment instructions are unavailable. Do not pay the seller."
        "ATTESTING" -> "Checking your payment. You can return from purchase history."
        "CANCEL_PENDING" -> "Waiting for cancellation to confirm. Do not send payment."
        "BASE_RECOVERY" -> "Open the purchase to check its status before making another payment."
        "EXPIRED" -> "Reservation expired. Do not send payment."
        "FAILED" -> "The purchase could not continue."
        else -> null
    }
    caption?.let { Text(walletText(it), color = MaterialTheme.colorScheme.onSurfaceVariant) }
    GatewayFeedback(actions)
    GatewayBuyConversion(purchases, order, transparent, actions, authorize, onOrder, onPublicFunds)
    if (state == "DRAFT") {
        GatewayAction("Retry quote", !actions.busy) { actions.run({ purchases.requestQuote(order) }, onOrder) }
    } else if (state == "INTENT_SIGNALING") {
        GatewayAction("Check reservation", !actions.busy) { actions.run({ purchases.reconcileReservation(id) }, onOrder) }
    } else if (state == "CANCEL_PENDING" || state == "AWAITING_FIAT" && local?.optBoolean("cancelRequested") == true) {
        GatewayAction("Check cancellation", !actions.busy) { actions.run({ purchases.cancelUnpaid(id) }, onOrder) }
    } else if (state in setOf("ATTESTING", "AWAITING_FIAT", "BASE_RECOVERY")) {
        GatewayAction("Check status", !actions.busy) { actions.run({ purchases.refresh(id) }, onOrder) }
    }

    TextButton(onClick = { details = !details }) { Text(walletText(if (details) "Hide details" else "Fees and quote details")) }
    if (details) {
        quote?.let {
            Text(walletText("Quoted proceeds") + " · " + it.text("estimatedUsdcAmountAtomic").toBigDecimal().movePointLeft(6).stripTrailingZeros().toPlainString() + " USDC")
            Text(walletText("Includes the Peer referral fee. A 1 USDC sponsorship fee applies when USDC converts to ZEC."))
            Text(walletText("Payee reference: {{reference}}").replace("{{reference}}", it.text("makerOffchainId")))
        }
        Text(walletText("Internal Zucchini reference · not a transaction ID"), style = MaterialTheme.typography.labelMedium)
        androidx.compose.foundation.text.selection.SelectionContainer { Text(id, style = MaterialTheme.typography.bodySmall) }
        listOf("reservation", "cancellation").forEach { local?.optJSONObject(it)?.let { evidence -> BuyEvidenceLink(evidence) } }
    }
    if (state == "AWAITING_FIAT" && local?.optBoolean("cancelRequested") != true) {
        TextButton(onClick = { cancelling = true }, enabled = !actions.busy) { Text(walletText("Cancel purchase")) }
    }
    if (cancelling && state == "AWAITING_FIAT") AlertDialog(
        onDismissRequest = { cancelling = false },
        title = { Text(walletText("Cancel purchase?")) },
        text = { Text(walletText("Only cancel if you have not sent the seller any money.")) },
        dismissButton = { TextButton(onClick = { cancelling = false }) { Text(walletText("Back")) } },
        confirmButton = { TextButton(enabled = !actions.busy, onClick = {
            cancelling = false
            actions.run({ purchases.cancelUnpaid(id) }, onOrder)
        }) { Text(walletText("I haven’t paid—cancel purchase")) } })
    if (GatewayPurchases.canDiscard(order)) {
        TextButton(onClick = { actions.run({ purchases.discard(id) }) { onDiscard() } }, enabled = !actions.busy) {
            Text(walletText("Discard quote"))
        }
    }
}
