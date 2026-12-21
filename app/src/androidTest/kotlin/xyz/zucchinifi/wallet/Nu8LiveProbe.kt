package xyz.zucchinifi.wallet

import android.os.Bundle
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import androidx.test.platform.app.InstrumentationRegistry
import java.io.File
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import org.json.JSONObject
import org.junit.Assume.assumeTrue
import org.junit.Test

/**
 * Opt-in, isolated public-testnet account. No production wallet or user input is read.
 * Only the test APK has this entry point. Never print wallet or proposal secrets.
 */
@LiveGatewayTest
class Nu8LiveProbe {
    private val args get() = InstrumentationRegistry.getArguments()
    private val runner get() = InstrumentationRegistry.getInstrumentation()

    private fun report(name: String, value: String) {
        // Never send identifying test account details to routine instrumentation logs.
        if (name !in setOf("syncedHeight", "minedHeight", "memoMatched", "submission") &&
            args.getString("privateProbeOutput") != "true") return
        runner.sendStatus(2, Bundle().apply { putString(name, value) })
    }

    private fun ephemeralPhrase(dir: File): String {
        val alias = "nu8-live-probe-testnet-only"
        val file = File(dir, "probe.gcm")
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        if (!file.exists()) {
            val key = KeyGenerator.getInstance("AES", "AndroidKeyStore").apply {
                init(KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                    .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                    .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE).build())
            }.generateKey()
            cipher.init(Cipher.ENCRYPT_MODE, key)
            check(cipher.iv.size == 12)
            val words = WalletEngine.generate().toByteArray()
            try { file.writeBytes(cipher.iv + cipher.doFinal(words)) } finally { words.fill(0) }
        }
        val key = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }.getKey(alias, null) as SecretKey
        val record = file.readBytes()
        cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(128, record, 0, 12))
        val words = cipher.doFinal(record, 12, record.size - 12)
        return try { String(words, Charsets.UTF_8) } finally { words.fill(0) }
    }

    @Test fun testnet() {
        val action = args.getString("nu8")
        assumeTrue(action in listOf("address", "sync", "send", "verify"))
        check(runner.targetContext.packageName == "xyz.zucchinifi.wallet.community.debug")
        val dir = File(runner.targetContext.noBackupFilesDir, "nu8-testnet-qa")
        check(dir.isDirectory || dir.mkdir())
        check(action == "address" || File(dir, "probe.gcm").exists())
        val birthday = args.getString("birthday")?.toInt() ?: 4_744_000
        check(birthday >= 4_727_362)
        val opened = NativeBridge.call("import", JSONObject()
            .put("network", "testnet").put("birthdayHeight", birthday)
            .put("mnemonic", ephemeralPhrase(dir))
            .put("databasePath", File(dir, "nu8.wallet").absolutePath))
        val session = JSONObject().put("sessionId", opened.getString("sessionId"))
        try {
            val address = opened.getString("address")
            check(address.startsWith("utest1"))
            report("address", address)
            if (action == "address") return
            var state = NativeBridge.call("sync", session)
            var loops = 0
            while (!state.getBoolean("synchronized") && ++loops <= 80) {
                state = NativeBridge.call("sync", session)
            }
            check(state.getBoolean("synchronized") && state.getString("network") == "testnet")
            report("endpoint", state.getString("endpoint"))
            report("syncedHeight", state.getString("syncedHeight"))
            report("balanceZatoshis", state.getString("balanceZatoshis"))
            report("spendableZatoshis", state.getString("spendableZatoshis"))
            report("lastSubmission", state.optString("lastSubmissionTxid"))
            if (action == "sync") return

            if (action == "verify") {
                val txid = requireNotNull(args.getString("txid"))
                check(txid.matches(Regex("[0-9a-f]{64}")))
                NativeBridge.call("refreshMemos", session)
                val tx = NativeBridge.call("transactionDetail", session.put("txid", txid))
                check(tx.getString("status") == "confirmed")
                check(tx.getLong("minedHeight") > 4_727_361)
                check(tx.getLong("amountZatoshis") == requireNotNull(args.getString("delta")).toLong())
                args.getString("memo")?.let { expected ->
                    val memos = tx.getJSONArray("memos")
                    check((0 until memos.length()).any { memos.getString(it) == expected })
                    report("memoMatched", "true")
                }
                report("txid", txid)
                report("minedHeight", tx.getString("minedHeight"))
                report("deltaZatoshis", tx.getString("amountZatoshis"))
                return
            }

            check(action == "send" && args.getString("confirm") == "SEND_TESTNET_ONCE")
            check(state.isNull("lastSubmissionTxid")) // No resubmission, even after interruption.
            val recipient = requireNotNull(args.getString("recipient"))
            val amount = requireNotNull(args.getString("amount")).toLong()
            val memo = requireNotNull(args.getString("memo"))
            check(recipient.startsWith("utest1") && recipient != address)
            check(amount in 1..10_000_000L && memo.length in 1..64)
            val proposal = NativeBridge.call("propose", session.put("recipient", recipient)
                .put("amountZatoshis", amount).put("memo", memo))
            check(proposal.getString("recipient") == recipient)
            check(proposal.getLong("amountZatoshis") == amount)
            check(proposal.getString("destinationPool").lowercase() in listOf("orchard", "ironwood"))
            check(proposal.getLong("feeZatoshis") in 1..100_000L)
            report("feeZatoshis", proposal.getString("feeZatoshis"))
            val submission = NativeBridge.call("submit", JSONObject().put("sessionId", opened.getString("sessionId"))
                .put("proposalId", proposal.getString("proposalId")))
            report("txid", submission.getString("txid"))
            report("submission", submission.getString("status"))
        } finally {
            NativeBridge.call("lock", JSONObject().put("sessionId", opened.getString("sessionId")))
        }
    }
}
