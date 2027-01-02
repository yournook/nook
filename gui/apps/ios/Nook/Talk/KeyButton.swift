import SwiftUI

/// A key beside those of the keyboard, for a terminal.
struct KeyButton: View {
    @Environment(\.isEnabled) private var isEnabled
    let name: String
    var width: CGFloat = 44
    /// It takes more room than its name needs, up to this.
    var most: CGFloat?
    var isOn = false
    let press: () -> Void

    var body: some View {
        Button(action: press) {
            Text(verbatim: name)
                .face(.mono, 14)
                .dynamicTypeSize(...DynamicTypeSize.xxLarge)
                .lineLimit(1)
                .fixedSize()
                .foregroundStyle(isOn ? Palette.onInk : Palette.ink)
                .padding(.horizontal, 6)
                .frame(minWidth: width, maxWidth: most, minHeight: 44)
                .background(isOn ? Palette.ink : Palette.button, in: .rect(cornerRadius: 8))
                .opacity(isEnabled ? 1 : 0.4)
                .contentShape(.rect)
        }
        .buttonStyle(.plain)
    }
}
