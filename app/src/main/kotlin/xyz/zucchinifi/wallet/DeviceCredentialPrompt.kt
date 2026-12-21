package xyz.zucchinifi.wallet

import android.app.Activity
import android.content.Context
import android.hardware.biometrics.BiometricManager
import android.hardware.biometrics.BiometricPrompt
import android.os.Build
import android.os.CancellationSignal
import androidx.annotation.RequiresApi

internal enum class CredentialResult { CONFIRMED, CANCELLED, UNAVAILABLE }

@RequiresApi(Build.VERSION_CODES.R)
internal object DeviceCredentialPrompt {
    fun hasStrongBiometric(context: Context): Boolean =
        context.getSystemService(BiometricManager::class.java)
            ?.canAuthenticate(BiometricManager.Authenticators.BIOMETRIC_STRONG) == BiometricManager.BIOMETRIC_SUCCESS

    fun authenticate(
        activity: Activity,
        title: String,
        description: String,
        allowStrongBiometric: Boolean,
        cancellation: CancellationSignal,
        onResult: (CredentialResult) -> Unit,
    ) {
        if (cancellation.isCanceled) {
            onResult(CredentialResult.CANCELLED)
            return
        }
        val callback = object : BiometricPrompt.AuthenticationCallback() {
            override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) {
                onResult(resultForAuthentication(result.authenticationType, allowStrongBiometric))
            }

            override fun onAuthenticationError(errorCode: Int, errString: CharSequence) {
                onResult(resultForError(errorCode))
            }
        }
        try {
            build(activity, title, description, allowStrongBiometric)
                .authenticate(cancellation, activity.mainExecutor, callback)
        } catch (_: RuntimeException) {
            onResult(CredentialResult.UNAVAILABLE)
        }
    }

    fun build(context: Context, title: String, description: String, allowStrongBiometric: Boolean): BiometricPrompt {
        val authenticators = if (allowStrongBiometric) {
            BiometricManager.Authenticators.BIOMETRIC_STRONG or BiometricManager.Authenticators.DEVICE_CREDENTIAL
        } else {
            BiometricManager.Authenticators.DEVICE_CREDENTIAL
        }
        return BiometricPrompt.Builder(context)
            .setTitle(title)
            .setDescription(description)
            .setAllowedAuthenticators(authenticators)
            .build()
    }

    fun resultForAuthentication(type: Int, allowStrongBiometric: Boolean): CredentialResult = when (type) {
        BiometricPrompt.AUTHENTICATION_RESULT_TYPE_DEVICE_CREDENTIAL -> CredentialResult.CONFIRMED
        BiometricPrompt.AUTHENTICATION_RESULT_TYPE_BIOMETRIC -> {
            // Android returns the modality here. The prompt's allowed mask enforces Class 3 strength.
            if (allowStrongBiometric) CredentialResult.CONFIRMED else CredentialResult.UNAVAILABLE
        }
        else -> CredentialResult.UNAVAILABLE
    }

    fun resultForError(code: Int): CredentialResult = when (code) {
        BiometricPrompt.BIOMETRIC_ERROR_USER_CANCELED,
        BiometricPrompt.BIOMETRIC_ERROR_CANCELED -> CredentialResult.CANCELLED
        else -> CredentialResult.UNAVAILABLE
    }
}
