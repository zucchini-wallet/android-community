package xyz.zucchinifi.wallet

import android.os.Build
import android.security.KeyStoreException
import android.security.keystore.UserNotAuthenticatedException

internal enum class WalletAccessFailure {
    AUTHENTICATION_REQUIRED,
    EXISTING_WALLET,
    UNAVAILABLE;

    companion object {
        fun classify(cause: Throwable, saving: Boolean, hasWallet: Boolean): WalletAccessFailure {
            // Another caller may have saved a wallet, or the atomic rename may have
            // succeeded before an I/O error. Require an independent unlock in both cases.
            if (saving && hasWallet) return EXISTING_WALLET

            val authRequired = generateSequence(cause) { it.cause }.any {
                it is UserNotAuthenticatedException ||
                    (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
                        it is KeyStoreException && it.requiresUserAuthentication())
            }
            return if (authRequired) AUTHENTICATION_REQUIRED else UNAVAILABLE
        }
    }
}
