package xyz.zucchinifi.wallet

import android.app.Activity
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import org.json.JSONObject

internal object GatewayWalletData {
    const val pending = "pending-oauth"
    fun remove(context: Context) { GatewayVault(context).delete(pending) }
}

// Only record a validated callback here. The unlocked wallet consumes it and exchanges the code.
class GatewayCallbackActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val uri = intent?.data
        val accepted = runCatching {
            check(intent.action == Intent.ACTION_VIEW && uri != null)
            val gateway = GatewayClient(applicationContext)
            synchronized(GatewayVault.lock) {
                val raw = gateway.vault.read(GatewayWalletData.pending) ?: return@synchronized false
                val record = JSONObject(String(raw, Charsets.UTF_8))
                check(record.isNull("code") && !record.optBoolean("denied"))
                GatewaySocial.checkCallback(uri, gateway.callbackScheme, record)
                if (uri.getQueryParameter("error") != null) record.put("denied", true)
                else record.put("code", uri.getQueryParameter("code"))
                gateway.vault.write(GatewayWalletData.pending, record.toString().toByteArray())
                true
            }
        }.getOrDefault(false)
        if (accepted) startActivity(Intent(this, MainActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP))
        finish()
    }
}

internal class GatewaySocial(private val ops: GatewayOperations, private val address: String) {
    private val client = ops.gateway
    private fun bindings() = ops.data("x-binding-v1")?.let(::JSONObject) ?: JSONObject()

    fun saved(): JSONObject? = bindings().optJSONObject(ops.network)?.takeIf { it.optString("localAddress", it.optString("address")) == address }
    fun start(revoke: Boolean): Uri {
        check(GatewayOperations.isUnified(address, ops.network))
        val previous = saved()
        val request = gatewayJson("action" to if (revoke) "revoke" else "bind", "network" to ops.network, "address" to address)
        if (revoke || previous?.optBoolean("replacementRequired") == true) {
            check(previous != null && !previous.getBoolean("revoked"))
            request.put("expectedUserId", previous.text("userId")).put("expectedVersion", previous.getLong("version")).put("expectedAddress", previous.text("address"))
        }
        val result = client.request("registry/x/start", request)
        val state = result.text("state")
        val expiry = result.getLong("expiresAt")
        val callback = "${client.callbackScheme}://oauth/x"
        check(result.text("redirectUri") == callback && state.matches(GatewayOperations.hashId) && expiry in gatewayNow() + 1..gatewayNow() + 1200)
        val url = Uri.parse(result.text("authorizationUrl"))
        check(url.scheme == "https" && url.encodedAuthority == "x.com" && url.encodedPath == "/i/oauth2/authorize" && url.fragment == null)
        check(url.getQueryParameters("state") == listOf(state) && url.getQueryParameters("redirect_uri") == listOf(callback) &&
            url.getQueryParameters("response_type") == listOf("code") && url.getQueryParameters("code_challenge_method") == listOf("S256") &&
            url.getQueryParameters("code_challenge").single().matches(GatewayOperations.hashId))
        val record = gatewayJson("state" to state, "expiry" to expiry, "address" to address, "network" to ops.network, "revoke" to revoke)
        if (request.has("expectedUserId")) record.put("expectedUserId", request.getString("expectedUserId"))
        client.vault.write(GatewayWalletData.pending, record.toString().toByteArray())
        return url
    }

    fun finishPending(): JSONObject? {
        val raw = client.vault.read(GatewayWalletData.pending) ?: return saved()
        val pending = JSONObject(String(raw, Charsets.UTF_8))
        if (pending.text("address") != address || pending.text("network") != ops.network) return saved()
        if (pending.getLong("expiry") < gatewayNow() || pending.optBoolean("denied")) {
            client.vault.delete(GatewayWalletData.pending)
            return saved()
        }
        val code = pending.opt("code") as? String ?: return saved()
        val binding = client.request("registry/x/complete", gatewayJson("state" to pending.text("state"), "code" to code))
        check(binding.text("network") == ops.network && binding.text("userId").matches(Regex("[0-9]{1,20}")) &&
            binding.text("handle").matches(Regex("[a-z0-9_]{1,15}")) && binding.getLong("version") > 0)
        if (binding.optBoolean("replacementRequired")) {
            check(!pending.getBoolean("revoke") && !binding.getBoolean("revoked") && GatewayOperations.isUnified(binding.text("address"), ops.network))
        } else {
            check(binding.text("address") == address && binding.getBoolean("revoked") == pending.getBoolean("revoke"))
        }
        binding.put("localAddress", address)
        if (!pending.isNull("expectedUserId")) check(binding.text("userId") == pending.text("expectedUserId"))
        ops.save("x-binding-v1", bindings().put(ops.network, binding).toString())
        client.vault.delete(GatewayWalletData.pending)
        return binding
    }

    companion object {
        fun checkCallback(uri: Uri, scheme: String, pending: JSONObject) {
            check(uri.scheme == scheme && uri.encodedAuthority == "oauth" && uri.encodedPath == "/x" && uri.fragment == null)
            check(pending.getLong("expiry") > gatewayNow() && uri.getQueryParameters("state") == listOf(pending.text("state")))
            val errors = uri.getQueryParameters("error")
            val codes = uri.getQueryParameters("code")
            check(if (errors.isEmpty()) codes.singleOrNull()?.matches(Regex("[^\\s\\p{Cntrl}]{1,2048}")) == true
                else errors.size == 1 && codes.isEmpty())
        }
    }
}
