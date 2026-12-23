import UIKit
import UserNotifications

/// Notifications about finished tasks and incoming files. The JavaScript side decides which
/// ones to show and which of them sound; see `jobAlerts.ts`.
final class WingAlerts: NSObject, UNUserNotificationCenterDelegate {
    static let shared = WingAlerts()

    private var backgroundTask: UIBackgroundTaskIdentifier = .invalid

    /// iOS hides notifications of the app in front unless a delegate asks for them. JavaScript
    /// already left out the ones the person does not want while the app is open.
    func install() {
        let center = UNUserNotificationCenter.current()
        if center.delegate == nil { center.delegate = self }
    }

    func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        willPresent notification: UNNotification,
        withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void
    ) {
        completionHandler([.banner, .list, .sound])
    }

    func allowed(_ completion: @escaping (Bool) -> Void) {
        UNUserNotificationCenter.current().getNotificationSettings { settings in
            switch settings.authorizationStatus {
            case .authorized, .provisional, .ephemeral: completion(true)
            default: completion(false)
            }
        }
    }

    /// Shows the system's question once; later calls answer with the choice made then.
    func request(_ completion: @escaping (Bool) -> Void) {
        UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound]) { granted, error in
            if let error = error {
                NSLog("[WingMobileCore] Notification permission failed: %@", error.localizedDescription)
            }
            completion(granted)
        }
    }

    /// A second notification with the same `id` replaces the first.
    func show(id: String, title: String, body: String, sound: Bool, _ completion: @escaping (Bool) -> Void) {
        allowed { allowed in
            guard allowed else { return completion(false) }
            let content = UNMutableNotificationContent()
            content.title = title
            content.body = body
            content.sound = sound ? .default : nil
            let request = UNNotificationRequest(identifier: id, content: content, trigger: nil)
            UNUserNotificationCenter.current().add(request) { error in
                if let error = error {
                    NSLog("[WingMobileCore] Notification not shown: %@", error.localizedDescription)
                }
                completion(error == nil)
            }
        }
    }

    /// Asks for the half minute iOS grants after the app leaves the screen, so a task about to
    /// end still ends and announces itself. After that iOS suspends the app and its tasks.
    func enterBackground() {
        guard backgroundTask == .invalid else { return }
        backgroundTask = UIApplication.shared.beginBackgroundTask(withName: "WingDriveTasks") { [weak self] in
            self?.leaveBackground()
        }
    }

    func leaveBackground() {
        guard backgroundTask != .invalid else { return }
        UIApplication.shared.endBackgroundTask(backgroundTask)
        backgroundTask = .invalid
    }
}
