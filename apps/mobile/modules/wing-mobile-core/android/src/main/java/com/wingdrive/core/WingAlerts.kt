package com.wingdrive.core

import android.annotation.SuppressLint
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.os.Build
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat

/**
 * Notifications about finished tasks and incoming files.
 *
 * Android ties a sound to a notification channel, and a channel keeps what the person set for it in
 * the system. WingDrive has a sound switch per kind of task, so it posts to one of two channels: one
 * that sounds and one that does not. The JavaScript side decides which; see `jobAlerts.ts`.
 */
internal object WingAlerts {
    private const val TAG = "WingMobileCore"
    const val CHANNEL_SOUND = "wingdrive_tasks"
    const val CHANNEL_SILENT = "wingdrive_tasks_silent"

    /** Apart from the background service's notification, which has no tag. */
    private const val NOTIFICATION_ID = 7070

    fun allowed(context: Context): Boolean =
        NotificationManagerCompat.from(context).areNotificationsEnabled()

    /** Shows a notification; a second one with the same [id] replaces the first. */
    @SuppressLint("MissingPermission") // `allowed` covers the runtime permission of Android 13+.
    fun show(context: Context, id: String, title: String, body: String, sound: Boolean): Boolean {
        if (!allowed(context)) return false
        createChannels(context)
        val launch = context.packageManager.getLaunchIntentForPackage(context.packageName)
        val open = launch?.let {
            PendingIntent.getActivity(
                context,
                0,
                it,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
            )
        }
        val notification = NotificationCompat.Builder(context, channelFor(sound))
            .setSmallIcon(R.drawable.wingdrive_notification)
            .setContentTitle(title)
            .setContentText(body)
            .setStyle(NotificationCompat.BigTextStyle().bigText(body))
            .setContentIntent(open)
            .setAutoCancel(true)
            // Android 7 has no channels; there the notification carries the choice.
            .setSilent(!sound)
            .setCategory(NotificationCompat.CATEGORY_STATUS)
            .build()
        return try {
            NotificationManagerCompat.from(context).notify(id, NOTIFICATION_ID, notification)
            true
        } catch (e: SecurityException) {
            Log.w(TAG, "Notification refused: ${e.message}")
            false
        }
    }

    fun channelFor(sound: Boolean): String = if (sound) CHANNEL_SOUND else CHANNEL_SILENT

    private fun createChannels(context: Context) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
        val manager = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        val audible = NotificationChannel(
            CHANNEL_SOUND,
            context.getString(R.string.wingdrive_tasks_channel),
            NotificationManager.IMPORTANCE_DEFAULT,
        ).apply { description = context.getString(R.string.wingdrive_tasks_channel_description) }
        val silent = NotificationChannel(
            CHANNEL_SILENT,
            context.getString(R.string.wingdrive_tasks_silent_channel),
            NotificationManager.IMPORTANCE_LOW,
        ).apply { description = context.getString(R.string.wingdrive_tasks_channel_description) }
        manager.createNotificationChannels(listOf(audible, silent))
    }
}
