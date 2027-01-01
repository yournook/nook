import SwiftUI

/// The colors of nook, the same as in its other apps.
enum Palette {
    static let background = color(0xFFFFFF, 0x030303)
    static let panel = color(0xFFFFFF, 0x080808)
    static let rail = color(0xF2F2F2, 0x0F0F0F)
    static let surface = color(0xF3F3F3, 0x1A1A1A)
    static let card = color(0xF5F5F5, 0x121212)
    static let button = color(0xEBEBEB, 0x1D1D1D)
    static let line = color(0xDCDCDC, 0x333333)
    static let pick = color(0xFFFFFF, 0x292929)
    static let chosen = color(0xDEDEDE, 0x2C2C2C)
    static let ink = color(0x111111, 0xF5F5F5)
    static let onInk = color(0xFFFFFF, 0x080808)
    static let body = color(0x333333, 0xD2D2D2)
    static let muted = color(0x555555, 0xB8B8B8)
    static let dim = color(0x606060, 0x8F8F8F)
    static let yellow = color(0xA85200, 0xFFC940)
    static let yellowMark = color(0xFFB300, 0xFFC21A)
    static let red = color(0xC4281C, 0xFF7A6B)
    static let green = color(0x1C7337, 0x6FCE8A)
    static let blue = color(0x1F5FBF, 0x86B4FF)
    static let cyan = color(0x0B6E78, 0x63CBD6)
    static let mauve = color(0x7A3F9D, 0xCF9CF0)
    static let added = color(0x1EA046, 0x3CC86E, 0.10, 0.10)
    static let addedPart = color(0x1EA046, 0x3CC86E, 0.26, 0.26)
    static let removed = color(0xDC281E, 0xFF5A4B, 0.08, 0.11)
    static let removedPart = color(0xDC281E, 0xFF5A4B, 0.19, 0.26)
    static let about = color(0xFFE100, 0xFFC800, 0.34, 0.16)
    static let veil = color(0x000000, 0x000000, 0.22, 0.68)

    private static func color(
        _ light: UInt32, _ dark: UInt32, _ lightAlpha: CGFloat = 1, _ darkAlpha: CGFloat = 1
    ) -> Color {
        Color(uiColor: UIColor { traits in
            let isDark = traits.userInterfaceStyle == .dark
            let hex = isDark ? dark : light
            let part = { (shift: UInt32) in CGFloat((hex >> shift) & 0xFF) / 255 }
            return UIColor(
                red: part(16), green: part(8), blue: part(0),
                alpha: isDark ? darkAlpha : lightAlpha
            )
        })
    }
}

extension Tone {
    var color: Color {
        switch self {
        case .quiet: Palette.dim
        case .waits: Palette.yellow
        case .stopped: Palette.red
        case .done: Palette.green
        case .works: Palette.blue
        case .checks: Palette.cyan
        case .talks: Palette.mauve
        }
    }
}
