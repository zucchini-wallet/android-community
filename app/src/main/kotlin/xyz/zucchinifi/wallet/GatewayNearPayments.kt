package xyz.zucchinifi.wallet

import org.json.JSONArray
import org.json.JSONObject
import java.util.UUID

/** Carries the provider's signed order and the local proposal that the user actually reviewed. */
internal data class NearApproval(val order: JSONObject, val proposal: JSONObject)

// Local placeholders have a zero timestamp. Only a verified server response
// is eligible for cancellation. Never infer cancellation from a missing order.
internal fun unusedNearDraft(order: JSONObject, localPlaceholder: Boolean = false): Boolean {
    val state = order.optString("state")
    val created = order.optLong("createdAtEpochSeconds", -1L)
    if (localPlaceholder) {
        if (state != "QUOTE_PENDING" || created != 0L) return false
    } else if (created <= 0L) return false
    if (order.opt("mode") != "execution" || !order.isNull("authorization")) return false
    val evidence = order.optJSONObject("evidence") ?: return false
    if (evidence.opt("safeToRetry") != false || !evidence.isNull("intentHash") ||
        !evidence.isNull("fundingTransactionHash") || !evidence.isNull("nearTransactionHash") ||
        !evidence.isNull("confirmation") || evidence.optJSONArray("destinationTransactionHashes")?.length() != 0 ||
        evidence.optJSONArray("refundTransactionHashes")?.length() != 0) return false
    if (state == "QUOTE_PENDING") return order.isNull("quote") && evidence.isNull("providerStatus")
    return state in setOf("QUOTED", "AWAITING_DEPOSIT") && !order.isNull("quote") &&
        (evidence.isNull("providerStatus") || evidence.opt("providerStatus") == "PENDING_DEPOSIT")
}

internal class NearPayments(private val ops: GatewayOperations) {
    private val client get() = ops.gateway
    private fun local(op: String, vararg fields: Pair<String, Any>) =
        ops.native(op, "ledger" to "confidential", "identityVersion" to 2, *fields)

    fun executionAvailable(): Boolean {
        if (ops.network != "mainnet") return false
        return NearChecks.executionEnabled(client.request("intents/capabilities"))
    }

    private fun execution() = check(executionAvailable()) { "This build currently supports balances, quote previews and history." }
    private fun journal() = local("readIntentsJournal")
    fun history(): List<JSONObject> = journal().objects("orders", 128)
        .onEach { check(it.text("gatewayOrigin") == client.origin) }
        .map { it.getJSONObject("operation") }.sortedByDescending { it.getLong("createdAtEpochSeconds") }

    // Native writes the payment authorization or the signed funding transaction before
    // contacting the network. Either record survives an interrupted HTTP request.
    fun hasSignedSubmission(id: String): Boolean {
        require(gatewayId(id))
        val saved = journal()
        val record = saved.objects("orders", 128).single { it.getJSONObject("operation").text("operationId") == id }
        check(record.text("gatewayOrigin") == client.origin)
        return NearChecks.hasSubmission(record, saved.objects("authorizations", 256)) ||
            (record.getJSONObject("operation").text("kind") == "fund" &&
                ops.native("status").getJSONObject("intentsFundingSubmissions").has(id))
    }

    private fun requireUnsigned(id: String) {
        check(!hasSignedSubmission(id)) { "Check the existing payment in history before continuing." }
    }

    private fun requireUnusedDraft(id: String, localPlaceholder: Boolean = false) {
        requireUnsigned(id)
        val wrapper = journal().objects("orders", 128).single { it.getJSONObject("operation").text("operationId") == id }
        check(!wrapper.optBoolean("authorizationRequested") && unusedNearDraft(wrapper.getJSONObject("operation"), localPlaceholder))
    }

    private fun guard(s: NearSession, id: String? = null) {
        check(s.authorized) { "This private wallet could not be verified." }
        check(s.pending == null || s.pending == id) { "Check the existing payment in history before continuing." }
        val journal = journal()
        check(journal.objects("authorizations", 256).none { it.text("requestId") != id && it.text("status") !in setOf("success","refunded","inert") })
        check(journal.objects("orders", 128).none {
            val order = it.getJSONObject("operation")
            order.text("operationId") != id && (it.optBoolean("authorizationRequested") || !it.isNull("originTransactionHash") || order.text("state") == "QUOTE_PENDING") &&
                !order.getJSONObject("evidence").optBoolean("safeToRetry")
        }) { "Recover the existing payment from history first." }
    }

    private fun validate(order: JSONObject, wanted: JSONObject, s: NearSession, live: Boolean = false) {
        check(wanted.text("accountId") == s.account && wanted.text("publicKey") == s.publicKey)
        NearChecks.verify(order, wanted, client.nearCatalog, live)
    }
    private fun save(order: JSONObject, hash: String? = null, requested: Boolean = false) {
        val wrapper = gatewayJson("gatewayOrigin" to client.origin, "operation" to order)
        hash?.let { wrapper.put("originTransactionHash", it) }
        if (requested) wrapper.put("authorizationRequested", true)
        local("saveIntentsOrder", "value" to wrapper.toString())
    }

    fun preview(kind: String, source: GatewayAsset, to: GatewayAsset, amount: String, destination: String, convert: Boolean): JSONObject =
        ops.withPrivateSession(readOnly = true) { s ->
            require(kind in setOf("fund","pay") && (kind != "fund" || source.id == GatewayOperations.ZEC && !convert))
            require(!convert || (to.id == GatewayOperations.ZEC && source.id != to.id))
            require(kind != "pay" || convert || destination.trim() != s.account && NearChecks.externalDestination(to.id))
            require(client.nearCatalog.matches(source) && client.nearCatalog.matches(to))
            val r = gatewayJson("version" to 1, "kind" to kind, "mode" to "preview", "ledger" to "confidential",
                "identityVersion" to 2, "operationId" to UUID.randomUUID().toString(), "accountId" to s.account,
                "publicKey" to s.publicKey, "originAssetId" to source.id, "destinationAssetId" to to.id,
                "amountAtomic" to GatewayOperations.toAtomic(amount, source.decimals), "refundAddress" to s.account,
                "recipientAddress" to (if (kind == "fund" || convert) s.account else destination.trim()), "slippageBps" to 100)
            check(s.authorized)
            quote(s, r)
        }

    private fun quote(s: NearSession, request: JSONObject) =
        client.request("intents/confidential/quotes", gatewayJson("sessionId" to s.id, "request" to request)).also { validate(it, request, s, true) }

    private fun balance(s: NearSession, request: JSONObject) {
        if (request.text("kind") == "pay") check(request.text("amountAtomic").toBigInteger() <= s.available(request.text("originAssetId")).toBigInteger()) { "Insufficient balance." }
    }

    fun reserve(preview: JSONObject): JSONObject = ops.withPrivateSession { s ->
        execution(); guard(s)
        val old = preview.getJSONObject("request")
        validate(preview, old, s, true)
        check(old.text("mode") == "preview")
        balance(s, old)
        val r = JSONObject(old.toString()).put("mode", "execution").put("operationId", UUID.randomUUID().toString())
        val pending = gatewayJson("version" to 1, "ledger" to "confidential", "identityVersion" to 2,
            "operationId" to r.text("operationId"), "accountId" to s.account, "kind" to r.text("kind"),
            "mode" to "execution", "state" to "QUOTE_PENDING", "request" to r, "createdAtEpochSeconds" to 0, "updatedAtEpochSeconds" to 0,
            "evidence" to gatewayJson("destinationTransactionHashes" to JSONArray(), "refundTransactionHashes" to JSONArray(), "safeToRetry" to false))
        save(pending)
        quote(s, r).also { save(it) }
    }

    private fun action(s: NearSession, op: String, id: String, vararg extra: Pair<String, Any>) =
        client.request("intents/confidential/operations/$op", gatewayJson("sessionId" to s.id, "operationId" to id, *extra))

    private fun ownership(s: NearSession, order: JSONObject): JSONObject {
        val id = order.text("operationId")
        val challenge = action(s, "ownership-challenge", id)
        val key = client.installationPublicKey()
        check(challenge.text("installationPublicKey") == key && challenge.text("accountId") == s.account && challenge.text("operationId") == id)
        val request = gatewayJson("challenge" to challenge, "installationPublicKey" to key, "operationId" to id)
        return local("signIntentsOwnershipProof", "value" to request.toString())
    }

    fun refresh(old: JSONObject): JSONObject = ops.withPrivateSession(readOnly = true) { s ->
        val req = old.getJSONObject("request")
        val id = old.text("operationId")
        val result = action(s, "status", id)
        validate(result, req, s)
        save(result)
        result
    }

    fun recoverRemote(id: String): JSONObject = ops.withPrivateSession(readOnly = true) { s ->
        check(s.pending == id && gatewayId(id))
        val order = action(s, "status", id)
        check(order.text("operationId") == id && order.text("mode") == "execution")
        validate(order, order.getJSONObject("request"), s)
        save(order); order
    }

    fun review(old: JSONObject): NearApproval = ops.withPrivateSession { s ->
        execution()
        val id = old.text("operationId")
        val r = old.getJSONObject("request")
        guard(s, id); balance(s, r)
        requireUnsigned(id)
        var order = action(s, "status", id)
        validate(order, r, s, true)
        save(order)
        val q = order.getJSONObject("quote")
        val localSaved = journal().objects("orders", 128).single { it.getJSONObject("operation").text("operationId") == id }
        if (r.text("kind") == "fund") {
            val status = ops.native("status")
            check(order.text("state") == "AWAITING_DEPOSIT" && localSaved.isNull("originTransactionHash") &&
                !status.getJSONObject("intentsFundingSubmissions").has(id) && status.optString("lastSubmissionStatus") != "submission_unknown") { "Check the existing deposit before continuing." }
            val proposal = local("propose", "recipient" to q.text("depositAddress"), "amountZatoshis" to q.text("amountInAtomic").toLong(),
                "memo" to (q.opt("depositMemo") as? String ?: ""), "allowTransparent" to true, "contextOrderId" to id,
                "contextExpiresAt" to NearChecks.cutoff(order), "contextKind" to "intents_funding")
            val pools = proposal.getJSONArray("sourcePools")
            check(pools.length() > 0 && (0 until pools.length()).all { pools.getString(it) in setOf("sapling","orchard","ironwood") } &&
                proposal.text("recipient") == q.text("depositAddress") && proposal.getLong("amountZatoshis").toString() == r.text("amountAtomic"))
            NearApproval(order, proposal)
        } else {
            if (order.text("state") == "QUOTED") {
                val proof = ownership(s, order)
                save(order, requested = true)
                order = action(s, "prepare", id, "ownershipProof" to proof)
                validate(order, r, s, true)
                save(order)
            }
            check(order.text("state") == "PREPARED")
            val proposal = local("prepareIntentsTransfer", "value" to order.getJSONObject("authorization").toString())
            check(proposal.text("recipientAddress") == r.text("recipientAddress") && proposal.text("accountId") == s.account &&
                proposal.text("minimumAmountOut") == order.getJSONObject("quote").text("minimumAmountOutAtomic") && proposal.text("requestId") == id)
            NearApproval(order, proposal)
        }
    }

    fun approve(review: NearApproval): JSONObject = ops.withPrivateSession { s ->
        execution()
        val order = review.order
        val r = order.getJSONObject("request")
        val id = order.text("operationId")
        guard(s, id); balance(s, r); validate(order, r, s, true)
        requireUnsigned(id)
        // Approval may have been left open while this operation advanced elsewhere.
        val current = action(s, "status", id)
        validate(current, r, s, true)
        save(current)
        NearChecks.requireReviewedOrder(order, current)
        if (r.text("kind") == "fund") {
            val signed = ops.native("signConfidentialZcashFunding", "proposalId" to review.proposal.text("proposalId"))
            check(signed.text("status") == "awaiting_registration")
            registerAndBroadcast(s, current, signed.text("txid"))
        } else {
            val salt = s.balance.text("currentSalt")
            check(salt == review.proposal.text("currentSalt"))
            val saved = local("authorizeIntentsTransfer", "proposalId" to id, "confirm" to true, "message" to salt)
            val durable = local("readIntentsAuthorization", "proposalId" to id).getJSONObject("authorization")
            check(durable.text("requestId") == id && durable.getJSONObject("signedData").toString() == saved.getJSONObject("signedData").toString())
            submit(s, current, durable)
        }
    }

    private fun submit(s: NearSession, order: JSONObject, saved: JSONObject): JSONObject {
        validate(order, order.getJSONObject("request"), s, true)
        check(saved.text("requestId") == order.text("operationId") && saved.getJSONObject("review").text("intentHash") == order.getJSONObject("evidence").text("intentHash"))
        val result = action(s, "submit", order.text("operationId"), "signedData" to saved.getJSONObject("signedData"))
        validate(result, order.getJSONObject("request"), s)
        save(result); return result
    }

    private fun registerAndBroadcast(s: NearSession, order: JSONObject, hash: String): JSONObject {
        check(hash.matches(Regex("[0-9a-f]{64}")))
        val id = order.text("operationId")
        val r = order.getJSONObject("request")
        val observed = order.getJSONObject("evidence").opt("fundingTransactionHash") as? String
        check(observed == null || observed == hash)
        save(order, hash = hash)
        var result = order
        if (observed == null) {
            val proof = ownership(s, order)
            result = action(s, "deposit", id, "transactionHash" to hash, "ownershipProof" to proof)
            validate(result, r, s); save(result, hash = hash)
        }
        check(result.getJSONObject("evidence").text("fundingTransactionHash") == hash)
        val status = ops.native("status")
        if (status.optString("lastSubmissionTxid") == hash && status.optString("lastSubmissionStatus") == "submission_unknown") {
            execution(); validate(result, r, s, true)
            ops.native("retry", "txid" to hash)
            result = action(s, "deposit", id, "transactionHash" to hash)
            validate(result, r, s); save(result, hash = hash)
        }
        return result
    }

    fun recover(old: JSONObject): JSONObject = ops.withPrivateSession { s ->
        execution()
        val r = old.getJSONObject("request")
        val id = old.text("operationId")
        guard(s, id)
        val order = try { action(s,"status",id) } catch (failure: GatewayFailure) {
            // Only an explicit recovery of a never-acknowledged request may ask
            // for the exact original quote again. A server-side pending draft can be cancelled.
            if (failure.status != 404 || failure.code != "intents_operation_missing" ||
                s.pending != null || !unusedNearDraft(old, localPlaceholder = true)) throw failure
            requireUnusedDraft(id, localPlaceholder = true)
            quote(s, r)
        }
        validate(order, r, s); save(order)
        val evidence = order.getJSONObject("evidence")
        if (evidence.optBoolean("safeToRetry")) return@withPrivateSession order
        if (order.text("kind") == "fund") {
            val submission = ops.native("status").getJSONObject("intentsFundingSubmissions").optJSONObject(id)
            if (submission != null) return@withPrivateSession registerAndBroadcast(s, order, submission.text("txid"))
        } else if (order.text("state") in setOf("PREPARED","RECOVERY_REQUIRED") && evidence.isNull("confirmation") &&
            evidence.isNull("nearTransactionHash") && evidence.isNull("fundingTransactionHash") &&
            evidence.getJSONArray("destinationTransactionHashes").length() == 0 && evidence.getJSONArray("refundTransactionHashes").length() == 0 &&
            (evidence.opt("providerStatus") as? String) in setOf(null,"PENDING_DEPOSIT")) {
            val saved = local("readIntentsAuthorization", "proposalId" to id).optJSONObject("authorization")
            if (saved != null && saved.text("status") !in setOf("success","refunded","inert")) return@withPrivateSession submit(s, order, saved)
        }
        order
    }

    fun cancelUnsigned(old: JSONObject): JSONObject = ops.withPrivateSession { s ->
        execution()
        val req = old.getJSONObject("request")
        val id = old.text("operationId")
        requireUnsigned(id)
        val now = action(s, "status", id)
        validate(now, req, s); save(now)
        // Never cancel a draft that advanced during the status request. Recheck the
        // local journal and Zcash submission map after the network round trip.
        check(now.text("state") == old.text("state") && unusedNearDraft(now)) {
            "Check the existing payment in history before continuing."
        }
        requireUnusedDraft(id)
        val result = action(s, "cancel", id)
        validate(result, req, s)
        check(result.text("state") == "CANCELLED" && result.isNull("authorization") &&
            result.getJSONObject("evidence").isNull("fundingTransactionHash") &&
            result.getJSONObject("evidence").opt("safeToRetry") == true)
        save(result)
        result
    }
}
