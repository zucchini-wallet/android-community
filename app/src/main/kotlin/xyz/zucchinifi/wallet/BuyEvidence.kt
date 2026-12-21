package xyz.zucchinifi.wallet

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalUriHandler
import org.json.JSONObject

/** Receipts from the three Peer operations are different contracts. Bind each to its requested operation. */
internal object BuyEvidence {
    private val hash = Regex("0x[0-9a-f]{64}")
    private val common = setOf("chainId", "state", "transactionHash")

    fun reservation(result: JSONObject): JSONObject {
        validate(result, common + "intentHash", setOf("PREPARED", "SUBMITTED", "CONFIRMED", "REVERTED", "EXPIRED"))
        val intentHash = result.opt("intentHash")
        if (result.text("state") == "CONFIRMED" || intentHash != JSONObject.NULL) {
            require(intentHash is String && hash.matches(intentHash))
        }
        return result
    }

    fun cancellation(result: JSONObject): JSONObject {
        validate(result, common, setOf("PENDING", "CANCELLED"))
        return result
    }

    fun fulfillment(result: JSONObject): JSONObject {
        validate(result, common + "receivedAmountMicrounits", setOf("PENDING", "CONFIRMED"))
        val amount = result.text("receivedAmountMicrounits")
        require(amount.matches(Regex("[1-9][0-9]{0,77}")) && amount.toBigInteger().bitLength() <= 256)
        return result
    }

    private fun validate(result: JSONObject, fields: Set<String>, allowedStates: Set<String>) {
        require(result.keys().asSequence().toSet() == fields)
        val chain = result.get("chainId")
        require(chain == 8453 || chain == 8453L)
        require(hash.matches(result.text("transactionHash")) && result.text("state") in allowedStates)
    }

    fun explorerUrl(result: JSONObject): String? {
        val verified = runCatching {
            when {
                result.has("intentHash") -> reservation(result)
                result.has("receivedAmountMicrounits") -> fulfillment(result)
                else -> cancellation(result)
            }
        }.getOrNull() ?: return null
        // A prepared transaction may still be retained locally by the sponsor.
        if (verified.text("state") in setOf("PREPARED", "EXPIRED")) return null
        return "https://basescan.org/tx/${verified.text("transactionHash")}"
    }
}

@Composable
internal fun BuyEvidenceLink(result: JSONObject) {
    val url = BuyEvidence.explorerUrl(result) ?: return
    val browser = LocalUriHandler.current
    var failed by remember(url) { mutableStateOf(false) }
    TextButton(onClick = { failed = runCatching { browser.openUri(url) }.isFailure }) {
        Text(walletText("View Base transaction"))
    }
    if (failed) Text(walletText("Could not open the block explorer."), color = MaterialTheme.colorScheme.error)
}
