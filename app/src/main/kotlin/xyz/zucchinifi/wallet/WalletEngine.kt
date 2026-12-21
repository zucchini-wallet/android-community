package xyz.zucchinifi.wallet

internal object WalletEngine {
    init {
        System.loadLibrary("zucchini_android")
    }

    private external fun generateBytes(): ByteArray
    private external fun addressBytes(phrase: ByteArray): ByteArray

    fun generate(): String {
        val bytes = generateBytes()
        return try {
            bytes.toString(Charsets.UTF_8)
        } finally {
            bytes.fill(0)
        }
    }

    /** Returns the account-zero Zcash testnet unified address. */
    fun address(phrase: String): String {
        val bytes = phrase.toByteArray(Charsets.UTF_8)
        return try {
            addressBytes(bytes).toString(Charsets.UTF_8)
        } finally {
            bytes.fill(0)
        }
    }
}
