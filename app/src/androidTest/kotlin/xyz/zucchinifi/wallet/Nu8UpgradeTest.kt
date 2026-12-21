package xyz.zucchinifi.wallet

import androidx.test.platform.app.InstrumentationRegistry
import java.io.File
import java.security.MessageDigest
import org.json.JSONObject
import org.junit.Test

/** Opt in with -e upgradePhase create on the prior staging APK, then reopen after adb install -r.
 * Only public test vectors, dedicated storage and isolated Android Keystore aliases are used.
 */
class Nu8UpgradeTest {
    @Test fun encryptedWalletAndContactsSurviveInPlaceUpdate() {
        when (InstrumentationRegistry.getArguments().getString("upgradePhase")) {
            "create" -> verify("nu8-upgrade-qa", create = true)
            "reopen" -> verify("nu8-upgrade-qa", create = false)
            null -> {
                val tag = "nu8-roundtrip-qa"
                if (!File(context.noBackupFilesDir, tag).exists()) verify(tag, create = true)
                verify(tag, create = false)
            }
            else -> error("Unexpected upgrade test phase")
        }
    }

    private val context get() = InstrumentationRegistry.getInstrumentation().targetContext

    private fun verify(tag: String, create: Boolean) {
        check(context.packageName == "xyz.zucchinifi.wallet.community.debug")
        val directory = File(context.noBackupFilesDir, tag)
        if (create) check(directory.mkdir()) else check(directory.isDirectory)
        val wallet = WalletStore(directory, "zucchini.test.$tag")
        val phrase = List(11) { "abandon" }.plus("about").joinToString(" ")
        if (create) wallet.create(phrase)
        check(wallet.unlock() == phrase)
        for ((network, birthday) in listOf("mainnet" to 3_684_999, "testnet" to 4_725_999)) {
            val db = File(directory, "$network.wallet")
            check(create != db.exists())
            val opened = NativeBridge.call("import", JSONObject()
                .put("mnemonic", phrase).put("databasePath", db.absolutePath).put("network", network)
                .put("birthdayHeight", if (create) birthday else birthday + 2))
            val session = JSONObject().put("sessionId", opened.getString("sessionId"))
            try {
                check(opened.getInt("birthdayHeight") == birthday)
                val status = NativeBridge.call("status", session)
                val evidence = File(directory, "$network.sha256")
                val identity = listOf("receivers", "publicAccounts", "transactions")
                    .joinToString("|") { status.get(it).toString() }
                val digest = MessageDigest.getInstance("SHA-256").digest(identity.toByteArray())
                if (create) evidence.writeBytes(digest) else check(evidence.readBytes().contentEquals(digest))
                val contacts = WalletContactBook(context, network, tag)
                val expected = listOf(WalletContact("Fixture $network", opened.getString("address")))
                if (create) contacts.save(expected)
                check(contacts.load() == expected)
                for (key in listOf("swap-orders-v1", "buy-orders-v1", "x-binding-v1")) {
                    val record = JSONObject().put("fixture", "$network/$key").toString()
                    val fields = JSONObject(session.toString()).put("key", key)
                    if (create) NativeBridge.call("writeAppData", fields.put("value", record))
                    check(NativeBridge.call("readAppData", fields).getString("value") == record)
                }
            } finally {
                NativeBridge.call("lock", session)
            }
        }
    }
}
