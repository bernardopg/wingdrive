import QuickLook
import UIKit

/// Shows files of the phone in Quick Look and in the share sheet.
final class WingFiles: NSObject, QLPreviewControllerDataSource {
    static let shared = WingFiles()

    /// The file on screen; Quick Look asks for it whenever it needs it.
    private var previewed: NSURL?

    /// False when there is no such file. Quick Look also draws files it cannot preview, with
    /// their name, size and a share button.
    func open(_ path: String) -> Bool {
        guard FileManager.default.isReadableFile(atPath: path) else { return false }
        present { [self] in
            previewed = NSURL(fileURLWithPath: path)
            let preview = QLPreviewController()
            preview.dataSource = self
            return preview
        }
        return true
    }

    func share(_ path: String) -> Bool {
        guard FileManager.default.isReadableFile(atPath: path) else { return false }
        present {
            UIActivityViewController(activityItems: [URL(fileURLWithPath: path)], applicationActivities: nil)
        }
        return true
    }

    func numberOfPreviewItems(in controller: QLPreviewController) -> Int {
        previewed == nil ? 0 : 1
    }

    func previewController(_ controller: QLPreviewController, previewItemAt index: Int) -> QLPreviewItem {
        previewed ?? NSURL()
    }

    /// The menu that starts these actions is still closing when they run, and a screen shown on
    /// top of it would close with it. So wait up to two seconds until nothing covers the app.
    private func present(attempt: Int = 0, _ make: @escaping () -> UIViewController) {
        DispatchQueue.main.asyncAfter(deadline: .now() + (attempt == 0 ? 0.05 : 0.1)) { [self] in
            let windows = UIApplication.shared.connectedScenes
                .compactMap { $0 as? UIWindowScene }
                .flatMap(\.windows)
            guard var top = (windows.first(where: \.isKeyWindow) ?? windows.first)?.rootViewController else { return }
            if top.presentedViewController != nil, attempt < 20 {
                return present(attempt: attempt + 1, make)
            }
            while let next = top.presentedViewController, !next.isBeingDismissed { top = next }
            let screen = make()
            // An iPad shows the share sheet as a popover, which needs an origin.
            screen.popoverPresentationController?.sourceView = top.view
            screen.popoverPresentationController?.sourceRect = CGRect(
                x: top.view.bounds.midX, y: top.view.bounds.midY, width: 0, height: 0)
            screen.popoverPresentationController?.permittedArrowDirections = []
            top.present(screen, animated: true)
        }
    }
}
