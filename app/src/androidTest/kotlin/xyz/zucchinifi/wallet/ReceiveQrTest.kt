package xyz.zucchinifi.wallet

import androidx.test.ext.junit.runners.AndroidJUnit4
import com.google.zxing.BinaryBitmap
import com.google.zxing.RGBLuminanceSource
import com.google.zxing.common.HybridBinarizer
import com.google.zxing.qrcode.QRCodeReader
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class ReceiveQrTest {
    @Test fun scanReturnsEntireUnifiedAddress() {
        val example = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about"
        val address = WalletEngine.address(example)
        val qr = addressQr(address)
        val pixels = IntArray(qr.width * qr.height)
        qr.getPixels(pixels, 0, qr.width, 0, 0, qr.width, qr.height)
        val source = RGBLuminanceSource(qr.width, qr.height, pixels)
        assertEquals(address, QRCodeReader().decode(BinaryBitmap(HybridBinarizer(source))).text)
    }
}
