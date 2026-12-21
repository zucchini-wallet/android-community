package xyz.zucchinifi.wallet

import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.foundation.selection.toggleable
import androidx.compose.ui.unit.dp
import org.json.JSONObject

@Composable internal fun GatewayBuyConversion(
    purchases: GatewayPurchases, order: JSONObject, transparent: String?, actions: GatewayActions,
    authorize: ((() -> Unit) -> Unit), onOrder: (JSONObject) -> Unit, onPublicFunds: () -> Unit,
) {
    val state = order.text("state")
    if (state == "SHIELDING" || (state == "COMPLETE" && !order.isNull("swapOrderId"))) {
        Text(walletText("ZEC arrives at a transparent address. The purchase, conversion and receipt are public. Shield it after confirmation to move it into the private balance."),
            style = MaterialTheme.typography.bodyMedium)
        GatewayAction("View public balance", !actions.busy, onPublicFunds)
        TextButton(onClick = { actions.run({ purchases.refresh(order.text("buyOrderId")) }, onOrder) },
            enabled = !actions.busy) { Text(walletText("Check status")) }
        return
    }
    val local = order.optJSONObject("_local")
    val conversion = local?.optJSONObject("conversion")
    if (conversion == null && state != "BASE_USDC_RECEIVED") return
    val service = remember(purchases, transparent, order.text("buyOrderId")) {
        BuyConversion(purchases, transparent.orEmpty(), order.text("buyOrderId"))
    }
    val settlement = local?.optJSONObject("settlement")
    val result = settlement?.optJSONObject("result")
    val plan = result?.getJSONObject("plan")
    val signed = settlement != null && !settlement.isNull("signature")
    val enabled = !actions.busy
    val pending = state in setOf("BASE_USDC_RECEIVED", "BASE_RECOVERY", "CONVERTING_TO_ZEC")
    val money = runCatching { buyAmounts(order) }.getOrNull()
    if (money == null) {
        Text(walletText("Conversion unavailable for this amount."), style = MaterialTheme.typography.bodyMedium)
        return
    }
    var acknowledged by remember(conversion?.optString("id")) { mutableStateOf(false) }
    var confirming by remember { mutableStateOf(false) }
    HoldGatewayReview(confirming)
    val fmtUsdc = { amount: String -> amount.toBigDecimal().movePointLeft(6).stripTrailingZeros().toPlainString() }
    if (conversion == null) {
        Text(walletText("USDC received on Base"), style = MaterialTheme.typography.titleMedium)
        Text("${fmtUsdc(money.total)} USDC", style = MaterialTheme.typography.headlineMedium)
        GatewayAction("Get ZEC conversion terms", enabled && transparent != null && order.isNull("swapOrderId")) {
            actions.run(service::quote, onOrder)
        }
        return
    }
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(walletText("ZEC conversion"), style = MaterialTheme.typography.titleMedium)
        Text("${conversion.text("minimum").toBigDecimal().movePointLeft(8).stripTrailingZeros().toPlainString()} ZEC",
            style = MaterialTheme.typography.headlineMedium)
        Text(walletText("Minimum received"), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        HorizontalDivider()
        Text("${walletText("You pay")}   ${fmtUsdc(money.total)} USDC")
        Text("${walletText("Service fee")}   ${fmtUsdc(money.fee)} USDC")
        if (money.fee != "0") Text(walletText("The service fee is non-refundable."), style = MaterialTheme.typography.bodySmall)
    }
    if (plan == null && pending && state == "BASE_USDC_RECEIVED") {
        if (conversion.getLong("expiry") <= gatewayNow()) GatewayAction("Refresh conversion quote", enabled) {
            actions.run(service::quote, onOrder)
        } else {
            Row(Modifier.fillMaxWidth().toggleable(acknowledged, enabled = enabled, role = Role.Checkbox,
                onValueChange = { acknowledged = it }).padding(vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                Checkbox(acknowledged, null)
                Spacer(Modifier.width(10.dp))
                Text(walletText("Receive ZEC at my public address before shielding."), style = MaterialTheme.typography.bodyMedium)
            }
            GatewayAction("Review transfer authorization", enabled && acknowledged) { actions.run(service::review, onOrder) }
        }
    } else if (plan != null && pending) {
        val status = result.text("status")
        val alive = plan.getLong("validBefore") > gatewayNow()
        if (status == "review" && alive && state == "BASE_USDC_RECEIVED") {
            GatewayAction(if (signed) "Retry approved payment" else "Approve and convert", enabled) {
                if (!signed) confirming = true else actions.run({ service.submit(plan.text("planId")) }, onOrder)
            }
        } else if (!signed && !alive && state == "BASE_USDC_RECEIVED" && result.isNull("transactionHash")) {
            GatewayAction("Refresh conversion quote", enabled) { actions.run(service::quote, onOrder) }
        }
        GatewayAction("Check payment status", enabled) { actions.run(service::status, onOrder) }
        if (signed && (state == "BASE_RECOVERY" || status in setOf("expired", "reverted", "replaced"))) {
            GatewayAction("Recover conversion", enabled) { actions.run(service::recover, onOrder) }
        }
        if (confirming) AlertDialog(onDismissRequest = { confirming = false },
            title = { Text(walletText("Approve and convert")) },
            text = { Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text("${walletText("You pay")}   ${fmtUsdc(money.total)} USDC")
                Text("${walletText("Service fee")}   ${fmtUsdc(money.fee)} USDC")
                Text(walletText("Your public Zcash address"))
                Text(conversion.text("recipient"), style = MaterialTheme.typography.bodySmall)
            } }, confirmButton = { TextButton(onClick = {
                confirming = false
                authorize { actions.run({ service.submit(plan.text("planId")) }, onOrder) }
            }) { Text(walletText("Approve")) } }, dismissButton = {
                TextButton(onClick = { confirming = false }) { Text(walletText("Cancel")) }
            })
    }
}
