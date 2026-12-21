package xyz.zucchinifi.wallet

import android.hardware.biometrics.BiometricManager
import android.hardware.biometrics.BiometricPrompt
import android.os.Build
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.filters.SdkSuppress
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
@SdkSuppress(minSdkVersion = Build.VERSION_CODES.R)
class DeviceCredentialPromptTest {
    @Test fun systemPromptOffersOnlyDeviceCredential() {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val prompt = DeviceCredentialPrompt.build(context, "Unlock", "Confirm screen lock.", allowStrongBiometric = false)
        assertEquals(BiometricManager.Authenticators.DEVICE_CREDENTIAL, prompt.allowedAuthenticators)
    }

    @Test fun biometricPromptOffersExactlyClassThreeAndDeviceCredential() {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val prompt = DeviceCredentialPrompt.build(context, "Unlock", "Confirm screen lock.", allowStrongBiometric = true)
        val expected = BiometricManager.Authenticators.BIOMETRIC_STRONG or BiometricManager.Authenticators.DEVICE_CREDENTIAL
        assertEquals(expected, prompt.allowedAuthenticators)
    }

    @Test fun successMustMatchAnAuthenticatorAllowedByThePrompt() {
        val credential = BiometricPrompt.AUTHENTICATION_RESULT_TYPE_DEVICE_CREDENTIAL
        val biometric = BiometricPrompt.AUTHENTICATION_RESULT_TYPE_BIOMETRIC
        for (allowStrongBiometric in listOf(false, true)) {
            assertEquals(CredentialResult.CONFIRMED, DeviceCredentialPrompt.resultForAuthentication(credential, allowStrongBiometric))
            assertEquals(CredentialResult.UNAVAILABLE, DeviceCredentialPrompt.resultForAuthentication(-1, allowStrongBiometric))
        }
        assertEquals(CredentialResult.UNAVAILABLE, DeviceCredentialPrompt.resultForAuthentication(biometric, allowStrongBiometric = false))
        assertEquals(CredentialResult.CONFIRMED, DeviceCredentialPrompt.resultForAuthentication(biometric, allowStrongBiometric = true))
    }

    @Test fun distinguishesUserCancellationFromAnUnavailableOrTimedOutPrompt() {
        assertEquals(CredentialResult.CANCELLED,
            DeviceCredentialPrompt.resultForError(BiometricPrompt.BIOMETRIC_ERROR_USER_CANCELED))
        assertEquals(CredentialResult.CANCELLED,
            DeviceCredentialPrompt.resultForError(BiometricPrompt.BIOMETRIC_ERROR_CANCELED))
        assertEquals(CredentialResult.UNAVAILABLE,
            DeviceCredentialPrompt.resultForError(BiometricPrompt.BIOMETRIC_ERROR_TIMEOUT))
        assertEquals(CredentialResult.UNAVAILABLE,
            DeviceCredentialPrompt.resultForError(BiometricPrompt.BIOMETRIC_ERROR_NO_DEVICE_CREDENTIAL))
    }
}
