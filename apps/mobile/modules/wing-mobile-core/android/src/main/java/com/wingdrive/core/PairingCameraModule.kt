package com.wingdrive.core

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import androidx.camera.core.CameraSelector
import androidx.camera.core.ImageAnalysis
import androidx.camera.core.Preview
import androidx.camera.lifecycle.ProcessCameraProvider
import androidx.camera.view.PreviewView
import androidx.core.content.ContextCompat
import androidx.lifecycle.LifecycleOwner
import expo.modules.kotlin.AppContext
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import expo.modules.kotlin.viewevent.EventDispatcher
import expo.modules.kotlin.views.ExpoView
import java.util.concurrent.Executors

class PairingCameraModule : Module() {
    override fun definition() = ModuleDefinition {
        Name("PairingCamera")
        View(PairingCameraView::class) {
            Events("onCode", "onUnavailable")
        }
    }
}

class PairingCameraView(context: Context, appContext: AppContext) : ExpoView(context, appContext) {
    override val shouldUseAndroidLayout = true
    private val onCode by EventDispatcher()
    private val onUnavailable by EventDispatcher<Unit>()
    private val previewView = PreviewView(context).apply {
        implementationMode = PreviewView.ImplementationMode.COMPATIBLE
    }
    private var releaseCamera: (() -> Unit)? = null

    init {
        addView(previewView, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT))
    }

    override fun onAttachedToWindow() {
        super.onAttachedToWindow()
        val owner = appContext.currentActivity as? LifecycleOwner
        if (owner == null || ContextCompat.checkSelfPermission(context, Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED) {
            onUnavailable(Unit)
            return
        }
        val worker = Executors.newSingleThreadExecutor()
        val main = ContextCompat.getMainExecutor(context)
        val future = ProcessCameraProvider.getInstance(context)
        releaseCamera = { worker.shutdown() }
        future.addListener({
            if (worker.isShutdown) return@addListener
            try {
                val provider = future.get()
                val preview = Preview.Builder().build().apply { setSurfaceProvider(previewView.surfaceProvider) }
                val analysis = ImageAnalysis.Builder()
                    .setBackpressureStrategy(ImageAnalysis.STRATEGY_KEEP_ONLY_LATEST)
                    .build()
                releaseCamera = {
                    analysis.clearAnalyzer()
                    provider.unbind(preview, analysis)
                    worker.shutdown()
                }
                val decoder = PairingQrDecoder()
                analysis.setAnalyzer(worker) { frame ->
                    try {
                        val y = frame.planes[0]
                        val code = decoder.decode(y.buffer, frame.width, frame.height, y.rowStride)
                        if (code != null) main.execute {
                            if (!worker.isShutdown) onCode(mapOf("data" to code))
                        }
                    } finally {
                        frame.close()
                    }
                }
                provider.bindToLifecycle(owner, CameraSelector.DEFAULT_BACK_CAMERA, preview, analysis)
            } catch (_: Exception) {
                stop()
                onUnavailable(Unit)
            }
        }, main)
    }

    private fun stop() {
        releaseCamera?.invoke()
        releaseCamera = null
    }

    override fun onDetachedFromWindow() {
        stop()
        super.onDetachedFromWindow()
    }
}
