import SwiftUI
import UIKit

enum Face: String {
    case regular = "MomoTrustSans-Regular"
    case medium = "MomoTrustSans-Medium"
    case semibold = "MomoTrustSans-SemiBold"
    case bold = "MomoTrustSans-Bold"
    case mono = "JetBrainsMono-Regular"
    case monoMedium = "JetBrainsMono-Medium"
    case monoBold = "JetBrainsMono-Bold"

    /// For the characters that the font does not have.
    private var japanese: String {
        switch self {
        case .regular, .medium, .mono, .monoMedium: "LINESeedJP-Regular"
        case .semibold, .bold, .monoBold: "LINESeedJP-Bold"
        }
    }

    private var isCode: Bool {
        switch self {
        case .mono, .monoMedium, .monoBold: true
        case .regular, .medium, .semibold, .bold: false
        }
    }

    func font(_ size: CGFloat, at typeSize: DynamicTypeSize) -> Font {
        Font(field(size, at: typeSize) as CTFont)
    }

    func field(_ size: CGFloat, at typeSize: DynamicTypeSize) -> UIFont {
        let traits = UITraitCollection(
            preferredContentSizeCategory: UIContentSizeCategory(typeSize)
        )
        let scaled = UIFontMetrics.default.scaledValue(for: size, compatibleWith: traits)
        return terminal(scaled)
    }

    /// Always as large as this.
    func terminal(_ size: CGFloat) -> UIFont {
        let next = UIFontDescriptor(fontAttributes: [.name: japanese])
        var attributes: [UIFontDescriptor.AttributeName: Any] = [
            .name: rawValue, .cascadeList: [next],
        ]
        if isCode {
            // `<=` has to look like the two characters that are in the file.
            attributes[.featureSettings] = [[
                UIFontDescriptor.FeatureKey.type: kContextualAlternatesType,
                UIFontDescriptor.FeatureKey.selector: kContextualAlternatesOffSelector,
            ]]
        }
        let descriptor = UIFontDescriptor(fontAttributes: attributes)
        return UIFont(descriptor: descriptor, size: size)
    }
}

private struct FaceModifier: ViewModifier {
    @Environment(\.dynamicTypeSize) private var typeSize
    let face: Face
    let size: CGFloat

    func body(content: Content) -> some View {
        content.font(face.font(size, at: typeSize))
    }
}

extension View {
    /// The size is that of a device whose text size was not changed.
    func face(_ face: Face, _ size: CGFloat) -> some View {
        modifier(FaceModifier(face: face, size: size))
    }
}
