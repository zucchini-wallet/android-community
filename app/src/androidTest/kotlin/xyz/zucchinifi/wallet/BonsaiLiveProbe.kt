package xyz.zucchinifi.wallet

import androidx.test.platform.app.InstrumentationRegistry
import com.google.zxing.BinaryBitmap
import com.google.zxing.RGBLuminanceSource
import com.google.zxing.common.HybridBinarizer
import com.google.zxing.qrcode.QRCodeReader
import kotlinx.coroutines.runBlocking
import org.json.JSONObject
import org.junit.Assume.assumeTrue
import org.junit.Test
import java.io.File
import java.util.UUID

/** Opt-in read-only public testnet. No existing wallet data, signing, payment, or broadcast. */
@LiveGatewayTest
class BonsaiLiveProbe {
    @Test fun scanAndReopen() {
        val args = InstrumentationRegistry.getArguments()
        assumeTrue(args.getString("bonsai") == "READ_TESTNET_ONLY")
        val height = requireNotNull(args.getString("birthday")).toInt()
        require(height >= 4_726_000)
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        check(context.packageName == "xyz.zucchinifi.wallet.community.debug")
        val directory = File(context.cacheDir, "bonsai-disposable-${UUID.randomUUID()}")
        check(directory.mkdir())
        val request = JSONObject().put("mnemonic", WalletEngine.generate()).put("birthdayHeight", height)
            .put("network", "testnet").put("databasePath", File(directory, "test.wallet").absolutePath)
        try {
            var first: String? = null
            repeat(2) { attempt ->
                val session = NativeBridge.call("import", request).getString("sessionId")
                fun local(method: String, args: JSONObject = JSONObject()) =
                    NativeBridge.call(method, args.put("sessionId", session))
                try {
                    val wallet = BonsaiWallet("testnet", { op, fields ->
                        check(op == "bonsaiStatus" || op == "bonsaiScan")
                        local(op, fields)
                    }, { runBlocking { it() } }) { true }
                    wallet.load()
                    check(wallet.status?.active == (attempt == 1))
                    check(wallet.balance == null && wallet.status?.pending == null)
                    val before = local("status").getJSONObject("receivers").toString()
                    for (i in 0 until 5) {
                        val state = local("sync")
                        if (!state.getBoolean("synchronized")) continue
                        try {
                            wallet.scan(true)
                            break
                        } catch (error: NativeBridge.Failure) {
                            if (error.code != "bonsai_stale") throw error
                        }
                    }
                    val balance = checkNotNull(wallet.balance)
                    check(balance.total == 0L && balance.spendable == 0L && balance.height >= height)
                    check(balance.address.startsWith("tutest1"))
                    if (attempt == 0) first = balance.address else check(first == balance.address)
                    check(before == local("status").getJSONObject("receivers").toString())
                    val qr = addressQr(balance.address)
                    val pixels = IntArray(qr.width * qr.height)
                    qr.getPixels(pixels, 0, qr.width, 0, 0, qr.width, qr.height)
                    val image = RGBLuminanceSource(qr.width, qr.height, pixels)
                    check(QRCodeReader().decode(BinaryBitmap(HybridBinarizer(image))).text == balance.address)
                } finally {
                    local("lock")
                }
            }
        } finally {
            directory.deleteRecursively()
        }
    }
}
