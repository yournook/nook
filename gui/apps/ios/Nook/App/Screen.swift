import UIKit

/// What only UIKit knows of the windows of the app.
@MainActor
enum Screen {
    private final class Cover: UIView {}

    private static var windows: [UIWindow] {
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        return scenes.flatMap(\.windows)
    }

    /// Whether anything is over the first screen, also while it goes away.
    static var hasSheet: Bool {
        windows.contains { $0.rootViewController?.presentedViewController != nil }
    }

    /// The system takes a picture for the app switcher, which would show code and logs.
    static func cover() {
        for window in windows where !window.subviews.contains(where: { $0 is Cover }) {
            let cover = Cover(frame: window.bounds)
            cover.autoresizingMask = [.flexibleWidth, .flexibleHeight]
            cover.backgroundColor = UIColor(Palette.background)
            window.addSubview(cover)
        }
    }

    static func uncover() {
        for window in windows {
            for cover in window.subviews where cover is Cover { cover.removeFromSuperview() }
        }
    }
}
