package xyz.zucchinifi.wallet

import androidx.test.ext.junit.runners.AndroidJUnit4
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class WalletEngineTest {
    @Test
    fun restoresTheSameAccountZeroAsAppleAndTheExtension() {
        // Public BIP-39 fixture from apple/Native/tests/reference_derivation.rs.
        val words = List(11) { "abandon" }.plus("about").joinToString(" ")
        val expectedAddress = "utest159hstd8zs5leyp7y0s8rmxtqa4cnxuch8q9h7a43rqzuwmvf6v" +
            "wahh6txh893d32uwylf2wldftzhu9v5l0xrjx44ug5h5m40e4cjjjwjxsee3neqcxl05ke0t7xkad0qll" +
            "skv7nt75ynxrzh8n76ypfqeult2dd8qhyz7ypz53f0ahjc4rnpmmm0dlqv35hc65tqy8053ztz6ll9al"
        assertEquals(expectedAddress, WalletEngine.address(words))
    }

    @Test
    fun rejectsInvalidChecksums() {
        val invalid = List(12) { "abandon" }.joinToString(" ")
        assertThrows(IllegalArgumentException::class.java) { WalletEngine.address(invalid) }
    }

    @Test
    fun generatesDistinctRecoverableTwentyFourWordWallets() {
        val phrase = WalletEngine.generate()
        assertEquals(24, phrase.split(" ").size)
        val address = WalletEngine.address(phrase)
        assertTrue(address.startsWith("utest1"))
        assertEquals(address, WalletEngine.address(phrase))
        assertNotEquals(address, WalletEngine.address(WalletEngine.generate()))
    }
}
