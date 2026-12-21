package xyz.zucchinifi.wallet

import android.Manifest
import android.content.pm.PackageManager
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import com.google.zxing.BarcodeFormat
import com.journeyapps.barcodescanner.BarcodeView
import com.journeyapps.barcodescanner.CameraPreview
import com.journeyapps.barcodescanner.DefaultDecoderFactory

@Composable
internal fun ZcashQrAction(enabled: Boolean, onScan: (String) -> Unit) {
    val context = LocalContext.current
    val owner = LocalLifecycleOwner.current
    var open by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val permission = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        open = granted
        if (!granted) error = "Allow camera access to scan a payment request, or paste the address."
    }
    val scan by rememberUpdatedState(onScan)
    TextButton(enabled = enabled, onClick = {
        error = null
        if (context.checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) open = true
        else permission.launch(Manifest.permission.CAMERA)
    }) { Text(walletText("Scan payment request")) }
    error?.let { Text(walletText(it)) }
    if (!open) return
    val preview = remember(context) {
        BarcodeView(context).apply {
            decoderFactory = DefaultDecoderFactory(listOf(BarcodeFormat.QR_CODE))
            addStateListener(object : CameraPreview.StateListener {
                override fun previewSized() {}
                override fun previewStarted() {}
                override fun previewStopped() {}
                override fun cameraClosed() {}
                override fun cameraError(cause: Exception) {
                    if (open) {
                        error = "The camera could not open. Try again or paste the address."
                        open = false
                    }
                }
            })
        }
    }
    AlertDialog(onDismissRequest = { open = false }, title = { Text(walletText("Scan payment request")) },
        text = { AndroidView(factory = { preview }, modifier = Modifier.fillMaxWidth().height(260.dp)) },
        confirmButton = { TextButton(onClick = { open = false }) { Text(walletText("Close")) } })
    DisposableEffect(preview, owner) {
        preview.decodeSingle { result ->
            if (!open) return@decodeSingle
            open = false
            if (result.text.length in 1..8192) scan(result.text)
            else error = "This code does not contain a supported Zcash payment request."
        }
        val observer = LifecycleEventObserver { _, event ->
            when (event) {
                Lifecycle.Event.ON_RESUME -> preview.resume()
                Lifecycle.Event.ON_PAUSE -> preview.pause()
                else -> Unit
            }
        }
        owner.lifecycle.addObserver(observer)
        onDispose {
            owner.lifecycle.removeObserver(observer)
            preview.stopDecoding()
            preview.pause()
        }
    }
}
