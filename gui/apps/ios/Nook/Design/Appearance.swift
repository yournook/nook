import SwiftUI

/// What the person has chosen on this device.
enum Appearance: String, CaseIterable {
    case system, light, dark

    /// Where it is kept.
    static let key = "appearance"

    var name: String {
        switch self {
        case .system: say("Follow the system")
        case .light: say("Light")
        case .dark: say("Dark")
        }
    }

    private var style: UIUserInterfaceStyle {
        switch self {
        case .system: .unspecified
        case .light: .light
        case .dark: .dark
        }
    }

    /// To the windows, because `preferredColorScheme` does not reach every sheet.
    @MainActor
    func apply() {
        for case let scene as UIWindowScene in UIApplication.shared.connectedScenes {
            for window in scene.windows { window.overrideUserInterfaceStyle = style }
        }
    }
}

struct AppearancePicker: View {
    @AppStorage(Appearance.key) private var appearance = Appearance.system

    var body: some View {
        Picker(say("Appearance"), selection: $appearance) {
            ForEach(Appearance.allCases, id: \.self) { Text($0.name) }
        }
    }
}
