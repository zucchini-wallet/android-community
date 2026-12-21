package xyz.zucchinifi.wallet

import android.annotation.SuppressLint
import android.content.Context
import android.net.Uri
import android.webkit.JavascriptInterface
import android.webkit.WebResourceRequest
import android.webkit.WebView
import android.webkit.WebViewClient
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeout
import org.json.JSONObject
import org.json.JSONTokener
import java.net.URL
import java.security.MessageDigest
import java.util.Base64
import javax.net.ssl.HttpsURLConnection

internal data class ZcashMerchantDraft(
    val compact: String, val digest: String, val name: String, val origin: String, val replayKey: String,
    val address: String, val zatoshis: Long, val memo: String,
)

/** Staging-only testnet import. Uses the same public signed-registry verifier as Zucchini for Apple. */
internal class ZcashMerchantPayments(private val context: Context) {
    private val vault = GatewayVault(context)

    init { require(context.packageName == "xyz.zucchinifi.wallet.community.debug") }

    companion object {
        private const val journalName = "merchant-import.testing.v1"
        private const val limit = 4 * 1024 * 1024
        private val compactPattern = Regex("[A-Za-z0-9_-]+\\.[A-Za-z0-9_-]+\\.[A-Za-z0-9_-]+")

        internal fun recordInJournal(journal: JSONObject, result: JSONObject, replayKey: String, digest: String,
            consume: Boolean, now: Long) {
            val checkpoint = result.getJSONObject("checkpoint")
            journal.optJSONObject("checkpoint")?.let { previous ->
                val sequence = checkpoint.getLong("sequence")
                check(checkpoint.getString("registryId") == previous.getString("registryId") &&
                    sequence >= previous.getLong("sequence") &&
                    (sequence != previous.getLong("sequence") || checkpoint.getString("digest") == previous.getString("digest"))) {
                    "Merchant registry changed. Request a fresh invoice."
                }
            }
            check(result.getJSONObject("verified").getLong("validUntil") > now) { "Merchant invoice expired." }
            val entries = journal.getJSONObject("entries")
            val previous = entries.optString(replayKey)
            val reserved = "reserved:${digest}"
            check(previous == reserved || (!consume && !entries.has(replayKey) && entries.length() < 500)) {
                "This invoice already has a wallet request. Check Activity."
            }
            entries.put(replayKey, if (consume) "authorizing:${digest}" else reserved)
            journal.put("checkpoint", checkpoint)
        }

        fun incoming(uri: Uri, scheme: String): String? {
            if (scheme != "zucchini.community.testing" || !uri.isHierarchical || uri.scheme != scheme ||
                uri.encodedAuthority != "merchant" || !uri.encodedPath.isNullOrEmpty() || uri.fragment != null) return null
            val query = uri.encodedQuery ?: return null
            if (!query.startsWith("invoice=")) return null
            return query.removePrefix("invoice=").takeIf { it.length in 1..32768 && compactPattern.matches(it) }
        }

        fun paymentUri(compact: String): String {
            require(compact.length <= 32768 && compactPattern.matches(compact)) { "Invalid merchant invoice." }
            val bytes = Base64.getUrlDecoder().decode(compact.split('.')[1])
            // Only used to ask the wallet engine to decode an address. Signature verification follows.
            return JSONObject(bytes.toString(Charsets.UTF_8)).getString("paymentUri")
        }
    }

    private fun registry(): String {
        val connection = URL("https://zucchinifi.xyz/merchant-test/api/registry").openConnection() as HttpsURLConnection
        try {
            connection.setRequestProperty("User-Agent", "Zucchini-Wallet-Android")
            connection.setRequestProperty("Accept", "text/plain")
            connection.instanceFollowRedirects = false
            connection.connectTimeout = 15_000
            connection.readTimeout = 15_000
            connection.useCaches = false
            check(connection.responseCode == 200 && connection.contentLengthLong <= limit) { "Merchant registry is unavailable." }
            return connection.inputStream.use { stream ->
                val sink = java.io.ByteArrayOutputStream()
                val buffer = ByteArray(8192)
                while (true) {
                    val n = stream.read(buffer)
                    if (n < 0) break
                    require(n <= limit - sink.size()) { "Merchant registry is too large." }
                    sink.write(buffer, 0, n)
                }
                sink.toString("UTF-8")
            }
        } finally { connection.disconnect() }
    }

    private fun readJournal(): JSONObject =
        vault.read(journalName)?.let { JSONObject(it.toString(Charsets.UTF_8)) } ?: JSONObject().put("entries", JSONObject())

    private suspend fun verified(compact: String, address: String): JSONObject {
        val input = withContext(Dispatchers.IO) {
            val trust = context.assets.open("merchant/trust.json").bufferedReader().use { JSONObject(it.readText()) }
            JSONObject().put("invoice", compact).put("registry", registry()).put("address", address)
                .put("trust", trust).put("now", gatewayNow()).put("previous", readJournal().optJSONObject("checkpoint"))
        }
        return ZcashMerchantVerifier.verify(context, input)
    }

    private suspend fun record(result: JSONObject, draft: ZcashMerchantDraft, consume: Boolean) {
        withContext(Dispatchers.IO) {
            synchronized(GatewayVault.lock) {
                val journal = readJournal()
                recordInJournal(journal, result, draft.replayKey, draft.digest, consume, gatewayNow())
                vault.write(journalName, journal.toString().toByteArray())
            }
        }
    }

    suspend fun reserve(compact: String, payment: JSONObject): ZcashMerchantDraft {
        require(!payment.getBoolean("transparent") && !payment.isNull("amountZatoshis"))
        val address = payment.getString("recipient")
        val result = verified(compact, address)
        val v = result.getJSONObject("verified")
        val p = v.getJSONObject("payment")
        val memo = if (payment.isNull("memo")) "" else payment.getString("memo")
        val zats = payment.getLong("amountZatoshis")
        require(v.getString("verification") == "issuer-only" && p.getString("address") == address &&
            p.getString("amountZatoshis") == zats.toString() &&
            p.getString("memoBase64url") == gatewayBase64(memo.toByteArray())) { "Invoice does not match the wallet payment." }
        val draft = ZcashMerchantDraft(compact, v.getString("digest"), v.getString("merchantName"), v.getJSONObject("invoice").getString("origin"),
            v.getString("replayKey"), address, zats, memo)
        record(result, draft, consume = false)
        return draft
    }

    suspend fun consume(draft: ZcashMerchantDraft, proposal: ZcashProposal) {
        check(proposal.kind == "transfer" && proposal.recipient == draft.address && proposal.amount == draft.zatoshis &&
            proposal.memo == draft.memo && proposal.destinationPool != "transparent") { "Payment changed after merchant verification." }
        val result = verified(draft.compact, draft.address)
        val v = result.getJSONObject("verified")
        check(v.getString("digest") == draft.digest && v.getString("replayKey") == draft.replayKey)
        record(result, draft, consume = true)
    }
}

/** Pure, bounded operations on public protocol inputs. No context, storage or signing API. */
internal class MerchantPublicCrypto {
    private val maxBase64Length = 6 * 1024 * 1024

    @JavascriptInterface
    fun verify(key: String, message: String, signature: String): Boolean {
        if (key.length != 44 || signature.length != 88 || message.length > maxBase64Length) return false
        val decoder = Base64.getDecoder()
        return try { GatewayKeys.verify(decoder.decode(key), decoder.decode(message), decoder.decode(signature)) }
        catch (_: IllegalArgumentException) { false }
    }

    @JavascriptInterface
    fun digest(input: String): String {
        require(input.length <= maxBase64Length)
        val bytes = Base64.getDecoder().decode(input)
        return Base64.getEncoder().encodeToString(MessageDigest.getInstance("SHA-256").digest(bytes))
    }
}

/** Executes only bundled protocol code, with all networking and file access disabled. */
internal object ZcashMerchantVerifier {
    @SuppressLint("SetJavaScriptEnabled")
    suspend fun verify(context: Context, input: JSONObject): JSONObject {
        val script = withContext(Dispatchers.IO) {
            fun asset(name: String) = context.assets.open("merchant/$name").bufferedReader().use { it.readText() }
            // Bind the protocol's crypto dependency lexically, without replacing browser globals.
            asset("crypto.js") + "\nvar MerchantProtocol = (function(crypto){\n" +
                asset("merchant-protocol.js") + "\nreturn MerchantProtocol;\n})(merchantCrypto);\n" + asset("check.js")
        }
        val encoded = Base64.getEncoder().encodeToString(input.toString().toByteArray())
        val digest = Base64.getEncoder().encodeToString(MessageDigest.getInstance("SHA-256").digest(script.toByteArray()))
        val document = """<!doctype html><meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'sha256-$digest'; base-uri 'none'"><script>$script</script>"""
        return withContext(Dispatchers.Main.immediate) {
            val ready = CompletableDeferred<Unit>()
            val view = WebView(context).apply {
                addJavascriptInterface(MerchantPublicCrypto(), "MerchantPublicCrypto")
                settings.javaScriptEnabled = true
                settings.blockNetworkLoads = true
                settings.allowFileAccess = false
                settings.allowContentAccess = false
                webViewClient = object : WebViewClient() {
                    override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest) = true
                    override fun onPageFinished(view: WebView, url: String) { ready.complete(Unit) }
                }
            }
            try {
                withTimeout(15_000L) {
                    // HTTPS base enables WebCrypto. No navigation or network requests are permitted.
                    view.loadDataWithBaseURL("https://merchant-verifier.invalid/", document, "text/html", "UTF-8", null)
                    ready.await()
                    view.evaluateJavascript("checkImportedInvoice('$encoded');void 0", null)
                    var result: JSONObject? = null
                    while (result == null) {
                        val evaluated = CompletableDeferred<String>()
                        view.evaluateJavascript("window.verificationResult ? JSON.stringify(window.verificationResult) : null") {
                            evaluated.complete(it ?: "null")
                        }
                        val text = JSONTokener(evaluated.await()).nextValue()
                        if (text is String) result = JSONObject(text) else delay(25)
                    }
                    check(!result.has("error")) {
                        val code = result.optString("error").takeIf { it.matches(Regex("[a-z_]{1,60}")) } ?: "verification_failed"
                        "Merchant signature, registry, or payment request could not be verified ($code)."
                    }
                    result
                }
            } finally {
                view.removeJavascriptInterface("MerchantPublicCrypto")
                view.destroy()
            }
        }
    }
}
