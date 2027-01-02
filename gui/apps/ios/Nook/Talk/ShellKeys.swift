import SwiftUI

/// What a shell needs and the keyboard on the screen does not have, or only behind other keys.
struct ShellKeys: View {
    private enum Does {
        case key(String)
        case control(String)
        case text(String)
    }

    private struct Key: Identifiable {
        let id: String
        let does: Does
        var label: String?
    }

    private static let gap: CGFloat = 4
    private static let narrow: CGFloat = 38

    @Environment(\.isEnabled) private var isEnabled
    @Environment(\.verticalSizeClass) private var height
    let talk: TalkModel

    private static let first = [Key(id: "esc", does: .key("escape")), Key(id: "tab", does: .key("tab"))]
    private static let letters = ["|", "/", "~", "-"].map { Key(id: $0, does: .text($0)) }
    private static let controls = ["c", "d", "z"].map { Key(id: "ctrl+\($0)", does: .control($0)) }

    /// All of them at once if there is room, in two rows if they need those, and else in one that
    /// moves. On a phone that lies on its side, a second row would take too much of the terminal.
    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: Self.gap) { keys }
            if height != .compact {
                VStack(spacing: Self.gap) {
                    HStack(spacing: Self.gap) {
                        start
                        letters
                    }
                    HStack(spacing: Self.gap) {
                        controls
                        arrows
                    }
                }
            }
            ScrollView(.horizontal) {
                HStack(spacing: Self.gap) { keys }
            }
            .scrollIndicators(.hidden)
        }
    }

    @ViewBuilder private var keys: some View {
        start
        controls
        letters
        arrows
    }

    @ViewBuilder private var start: some View {
        ForEach(Self.first) { button($0) }
        KeyButton(name: "ctrl", width: Self.narrow, most: .infinity, isOn: talk.isControl) {
            talk.isControl.toggle()
        }
        .accessibilityAddTraits(talk.isControl ? .isSelected : [])
        .accessibilityHint(say("The next letter goes with it"))
    }

    @ViewBuilder private var letters: some View {
        ForEach(Self.letters) { button($0) }
        // The system lets only its own button read the clipboard without asking each time.
        PasteButton(payloadType: String.self) { texts in
            if let text = texts.first { talk.paste(text) }
        }
        .labelStyle(.iconOnly)
        .buttonBorderShape(.roundedRectangle(radius: 8))
        // Its picture is always white.
        .tint(Color(white: 0.45))
        .opacity(isEnabled ? 1 : 0.4)
    }

    private var controls: some View {
        ForEach(Self.controls) { button($0) }
    }

    private var arrows: some View {
        ForEach(
            [
                Key(id: "←", does: .key("left"), label: say("Left")),
                Key(id: "↑", does: .key("up"), label: say("Up")),
                Key(id: "↓", does: .key("down"), label: say("Down")),
                Key(id: "→", does: .key("right"), label: say("Right")),
            ]
        ) { button($0) }
    }

    private func button(_ key: Key) -> some View {
        KeyButton(name: key.id, width: key.id.count > 4 ? 58 : Self.narrow, most: .infinity) {
            switch key.does {
            case .key(let name): talk.type(key: name)
            case .control(let letter): talk.type(key: letter, held: .control)
            case .text(let text): talk.type(text)
            }
        }
        .accessibilityLabel(key.label ?? key.id)
    }
}
