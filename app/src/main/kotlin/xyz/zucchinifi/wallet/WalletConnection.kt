package xyz.zucchinifi.wallet

import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject

@Composable internal fun WalletConnection(c: ZcashWalletController, id: String, authorize: ((() -> Unit) -> Unit)) {
    var endpoint by remember { mutableStateOf("") }
    var error by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    var rescan by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    LaunchedEffect(id) {
        try { endpoint = withContext(Dispatchers.IO) { NativeBridge.call("status", JSONObject().put("sessionId",id)).getString("endpoint") } }
        catch (e: CancellationException) { throw e } catch (_: Exception) { error = "Could not read the connected server." }
    }
    fun update(rebuild: Boolean) {
        if (busy) return
        busy = true
        val pausedBefore = c.paused
        c.pauseSync()
        val entered = endpoint.trim()
        scope.launch {
            try {
                withContext(Dispatchers.IO) {
                    val args = JSONObject().put("sessionId",id)
                    if (rebuild) NativeBridge.call("rescan",args.put("confirm",true))
                    else NativeBridge.call("configureEndpoint",args.put("endpoint",entered))
                }
                error = if (rebuild) "Rescan started" else "Connection verified"
            } catch (e: CancellationException) { throw e }
            catch (e: Exception) { error = e.message ?: "Could not complete this change." }
            finally { busy = false; if (!pausedBefore || rebuild) c.resumeSync() }
        }
    }
    OutlinedTextField(endpoint, { if (it.length <= 2048) endpoint = it }, singleLine = true, enabled = !busy,
        label = { Text(walletText("Lightwallet server")) }, modifier = Modifier.fillMaxWidth())
    OutlinedButton(onClick = { update(false) }, enabled = endpoint.isNotBlank() && !busy) { Text(walletText("Verify and save")) }
    TextButton(enabled = !busy && c.snapshot != null && c.snapshot?.uncertainTx == null, onClick = { rescan = true }) { Text(walletText("Rescan wallet")) }
    if (busy) LinearProgressIndicator(Modifier.fillMaxWidth())
    if (error.isNotEmpty()) Text(walletText(error))
    if (rescan) AlertDialog(onDismissRequest = { rescan = false }, title = { Text(walletText("Rescan wallet")) },
        text = { Text(walletText("Rebuild balances and transaction history starting at the wallet birthday.")) },
        confirmButton = { TextButton(onClick = { rescan = false; authorize { update(true) } }) { Text(walletText("Rescan")) } },
        dismissButton = { TextButton(onClick = { rescan = false }) { Text(walletText("Cancel")) } })
}
