package xyz.zucchinifi.wallet

import android.security.keystore.KeyPermanentlyInvalidatedException
import android.security.keystore.UserNotAuthenticatedException
import androidx.test.ext.junit.runners.AndroidJUnit4
import java.io.IOException
import java.security.ProviderException
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class WalletAccessFailureTest {
    @Test fun identifiesAuthenticationFailureInsideProviderWrappers() {
        val denied = ProviderException(IllegalStateException(UserNotAuthenticatedException()))
        assertEquals(WalletAccessFailure.AUTHENTICATION_REQUIRED,
            WalletAccessFailure.classify(denied, saving = true, hasWallet = false))
        assertEquals(WalletAccessFailure.AUTHENTICATION_REQUIRED,
            WalletAccessFailure.classify(denied, saving = false, hasWallet = true))
    }

    @Test fun aRecordFoundAfterFailedCreateAlwaysRequiresIndependentUnlock() {
        assertEquals(WalletAccessFailure.EXISTING_WALLET,
            WalletAccessFailure.classify(IOException(), saving = true, hasWallet = true))
        assertEquals(WalletAccessFailure.EXISTING_WALLET,
            WalletAccessFailure.classify(UserNotAuthenticatedException(), saving = true, hasWallet = true))
    }

    @Test fun permanentKeyLossAndFailedWritesUseStorageFailureHandling() {
        assertEquals(WalletAccessFailure.UNAVAILABLE,
            WalletAccessFailure.classify(KeyPermanentlyInvalidatedException(), saving = false, hasWallet = true))
        assertEquals(WalletAccessFailure.UNAVAILABLE,
            WalletAccessFailure.classify(IOException(), saving = true, hasWallet = false))
    }
}
