package xyz.zucchinifi.wallet

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalResources
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDirection
import androidx.compose.ui.unit.dp
import java.text.DateFormat
import java.text.NumberFormat
import java.util.Date
import org.json.JSONObject

internal fun nearState(value: String) = when (value) {
    "COMPLETE" -> "Completed"
    "REFUNDED" -> "Your deposit was refunded."
    "QUOTED" -> "Ready to review"
    "QUOTE_PENDING" -> "Requesting quote…"
    "AWAITING_DEPOSIT" -> "Awaiting deposit"
    "PREPARED" -> "Awaiting approval"
    "SUBMITTED" -> "Payment submitted"
    "PROCESSING" -> "Pending confirmation"
    "CANCELLED" -> "Cancelled"
    "EXPIRED" -> "Expired"
    "FAILED" -> "Payment failed"
    else -> "Recovery required"
}

internal fun nearRoute(kind: String, destination: String, recipient: String, account: String) = when {
    kind == "fund" -> NearRoute.FUND
    destination == GatewayOperations.ZEC && recipient == account -> NearRoute.CONVERT
    else -> NearRoute.SEND
}

internal fun JSONObject.nearRoute() = nearRoute(text("kind"), text("destinationAssetId"), text("recipientAddress"), text("accountId"))

@Composable
private fun nearDate(time: Long): String {
    val locale = LocalResources.current.configuration.locales[0]
    return remember(time, locale) {
        DateFormat.getDateTimeInstance(DateFormat.MEDIUM, DateFormat.SHORT, locale).format(Date(time * 1000))
    }
}

@Composable
internal fun NearHistory(rows: List<JSONObject>, catalog: Map<String, GatewayAsset>, enabled: Boolean, open: (JSONObject) -> Unit) {
    if (rows.isEmpty()) {
        NearPanel { Text(walletText("Your payments will appear here.")) }
        return
    }
    NearPanel {
        rows.forEachIndexed { index, order ->
            if (index > 0) HorizontalDivider()
            val request = order.getJSONObject("request")
            val source = catalog[request.text("originAssetId")]
            val target = catalog[request.text("destinationAssetId")]
            val state = order.text("state")
            val quantity = request.text("amountAtomic")
            Row(Modifier.fillMaxWidth().clickable(enabled = enabled, role = Role.Button) { open(order) }
                .heightIn(min = 62.dp), verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                if (source != null) NearHoldingIcon(source.symbol)
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                    Text(walletText(request.nearRoute().title), style = MaterialTheme.typography.labelLarge)
                    Text(walletText(nearState(state)), style = MaterialTheme.typography.bodySmall,
                        color = when (state) {
                            "COMPLETE" -> MaterialTheme.colorScheme.tertiary
                            "FAILED", "RECOVERY_REQUIRED" -> MaterialTheme.colorScheme.error
                            else -> MaterialTheme.colorScheme.onSurfaceVariant
                        })
                    val created = order.optLong("createdAtEpochSeconds")
                    if (created > 0) Text(nearDate(created), style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
                Column(Modifier.weight(.9f), horizontalAlignment = Alignment.End) {
                    Text(source?.let { "${it.format(quantity)} ${it.symbol}" } ?: "$quantity ${walletText("Raw units")}",
                        textAlign = TextAlign.End, style = MaterialTheme.typography.labelLarge)
                    if (target != null) Text(target.label, textAlign = TextAlign.End, style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
                Icon(painterResource(R.drawable.ph_next), null, Modifier.size(14.dp), tint = MaterialTheme.colorScheme.primary)
            }
        }
    }
}

@Composable
private fun NearFact(label: String, value: String, highlight: Boolean = false) {
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        Text(walletText(label), Modifier.weight(.9f), style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant)
        Text(value, Modifier.weight(1.1f), textAlign = TextAlign.End,
            style = if (highlight) MaterialTheme.typography.titleMedium else MaterialTheme.typography.labelLarge,
            color = if (highlight) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurface)
    }
}

@Composable
private fun NearAddress(label: String, value: String) {
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(walletText(label), style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        SelectionContainer {
            Text(value, style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace,
                textDirection = TextDirection.Ltr))
        }
    }
}

@Composable
internal fun NearReceipt(
    order: JSONObject, catalog: Map<String, GatewayAsset>, review: NearApproval?, deadline: Long?, secondsLeft: Long?,
) {
    val request = order.getJSONObject("request")
    val route = request.nearRoute()
    val funding = route == NearRoute.FUND
    val quote = order.optJSONObject("quote")
    val evidence = order.getJSONObject("evidence")
    val state = order.text("state")
    val sourceId = request.text("originAssetId")
    val targetId = request.text("destinationAssetId")
    val source = catalog[sourceId]
    val target = catalog[targetId]
    val paid = request.text("amountAtomic")
    val raw = walletText("Raw units")
    fun units(asset: GatewayAsset?, atomic: String): String =
        asset?.let { "${it.format(atomic)} ${it.symbol}" } ?: "$atomic $raw"
    val locale = LocalResources.current.configuration.locales[0]
    val percent = remember(locale) { NumberFormat.getPercentInstance(locale).apply { maximumFractionDigits = 2 } }
    val confirmation = evidence.optJSONObject("confirmation")?.opt("amountAtomic") as? String
    val networkFee = if (funding) review?.proposal?.getLong("feeZatoshis") else null

    NearPanel {
        NearFact("Spend source", walletText(if (funding) "Shielded balance" else "NEAR wallet"))
        if (source == null) NearAddress("Source", sourceId)
        else if (!funding) NearFact("Asset and network", source.label)
        NearFact(if (secondsLeft != null) "You pay" else "Payment amount", units(source, paid), highlight = true)
        if (networkFee != null) {
            NearFact("Network fee", networkFee.zec())
            NearFact("Total", units(source, (paid.toBigInteger() + networkFee.toBigInteger()).toString()), highlight = true)
        }
        HorizontalDivider()
        if (state == "REFUNDED" && confirmation != null) {
            NearFact("Deposit refunded", units(source, confirmation), highlight = true)
            NearFact("Destination", walletText("NEAR wallet"))
        } else {
            if (target == null) NearAddress("Destination", targetId)
            else NearFact(if (route == NearRoute.SEND) "Recipient receives" else "Your NEAR wallet receives", target.label)
            if (quote != null) {
                if (state == "COMPLETE" && confirmation != null && route != NearRoute.SEND) {
                    NearFact("Total received", units(target, confirmation), highlight = true)
                } else {
                    NearFact("Estimated receive", units(target, quote.text("amountOutAtomic")), highlight = true)
                }
                NearFact("Minimum received", units(target, quote.text("minimumAmountOutAtomic")))
            }
        }
        if (route == NearRoute.SEND) NearAddress("Recipient address", request.text("recipientAddress"))
        if (funding && quote != null && request.text("mode") == "execution") {
            NearAddress("Deposit address", quote.text("depositAddress"))
            (quote.opt("depositMemo") as? String)?.takeIf { it.isNotEmpty() }?.let { NearAddress("Required deposit memo", it) }
        }
    }
    if (quote != null) {
        NearPanel {
            NearFact("Provider fee", percent.format(quote.getInt("providerFeeBps").toBigDecimal().movePointLeft(4)))
            val signed = remember(quote) { JSONObject(quote.getString("providerSignedQuoteJson")) }
            (signed.opt("withdrawFee") as? String)?.takeIf { NearChecks.amount(it, true) }?.let {
                NearFact("Provider withdrawal fee", units(target, it))
            }
            (signed.opt("refundFee") as? String)?.takeIf { NearChecks.amount(it, true) }?.let {
                NearFact("Fee if refunded", units(source, it))
            }
            NearFact("Slippage limit", percent.format(request.getInt("slippageBps").toBigDecimal().movePointLeft(4)))
            if (deadline != null) {
                val remaining = secondsLeft?.coerceAtLeast(0)
                val value = if (remaining != null) String.format(locale, "%d:%02d", remaining / 60, remaining % 60)
                    else nearDate(deadline)
                NearFact(if (review == null) "Quote deadline" else "Authorization expires", value)
            }
            if (secondsLeft != null) {
                Text(walletText(when (route) {
                    NearRoute.FUND -> "Provider fees are reflected in the quote. The sending wallet’s network fee is additional. Execution and refunds depend on the provider and destination network."
                    NearRoute.CONVERT -> "The quote includes conversion costs. The minimum received limits price changes."
                    NearRoute.SEND -> "The quote includes conversion and withdrawal costs. The minimum received limits price changes."
                }), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                if (funding) Text(walletText("This deposit is public. The recipient and amount are visible on the blockchain."),
                    style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.primary)
                Text(walletText("Any refund stays in your private Intents balance."), style = MaterialTheme.typography.bodySmall)
            }
        }
    }
}

@Composable
internal fun NearEvidence(order: JSONObject) {
    val evidence = order.getJSONObject("evidence")
    var expanded by remember(order.text("operationId")) { mutableStateOf(false) }
    TextButton(onClick = { expanded = !expanded }, modifier = Modifier.fillMaxWidth()) {
        Text(walletText(if (expanded) "Hide details" else "View details"))
    }
    if (expanded) NearPanel {
        val created = order.optLong("createdAtEpochSeconds")
        if (created > 0) NearFact("Created", nearDate(created))
        NearAddress("Request ID", order.text("operationId"))
        (evidence.opt("fundingTransactionHash") as? String)?.let { NearAddress("Deposit transaction ID", it) }
        (evidence.opt("nearTransactionHash") as? String)?.let { NearAddress("Transaction ID", it) }
        listOf("destinationTransactionHashes", "refundTransactionHashes").forEach { key ->
            val hashes = evidence.optJSONArray(key) ?: return@forEach
            for (i in 0 until minOf(hashes.length(), 32)) {
                NearAddress(if (key == "destinationTransactionHashes") "Transaction ID" else "Transaction hash", hashes.getString(i))
            }
        }
    }
}
