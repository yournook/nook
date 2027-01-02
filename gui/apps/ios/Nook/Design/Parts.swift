import SwiftUI

/// The mark of a task or a step. Something that runs moves, unless the person wants less motion.
struct MarkView: View {
    @Environment(\.accessibilityReduceMotion) private var hasLessMotion
    @AppStorage(Motion.key) private var moves = true
    let symbol: String
    let turns: Bool
    let tone: Tone
    var size: CGFloat = 13

    var body: some View {
        if turns && moves && !hasLessMotion {
            Turning(color: tone.color, size: size * 0.62)
                .accessibilityHidden(true)
        } else {
            Text(symbol)
                .face(.monoBold, size)
                .foregroundStyle(tone.color)
                .accessibilityHidden(true)
        }
    }
}

/// Three dots that walk around a square.
private struct Turning: View {
    let color: Color
    let size: CGFloat

    var body: some View {
        TimelineView(.periodic(from: .now, by: 0.18)) { context in
            let step = Int(context.date.timeIntervalSinceReferenceDate / 0.18) % 4
            Canvas { canvas, area in
                let dot = area.width * 0.42
                let far = area.width - dot
                let places = [CGPoint(x: 0, y: 0), CGPoint(x: far, y: 0),
                              CGPoint(x: far, y: far), CGPoint(x: 0, y: far)]
                for (at, place) in places.enumerated() where at != (step + 3) % 4 {
                    let circle = CGRect(origin: place, size: CGSize(width: dot, height: dot))
                    canvas.fill(Path(ellipseIn: circle), with: .color(color))
                }
            }
        }
        .frame(width: size, height: size)
    }
}

struct WideButton: ButtonStyle {
    @Environment(\.isEnabled) private var isEnabled
    enum Weight { case strong, normal, harsh }
    var weight = Weight.normal
    /// Takes all the room that there is.
    var fills = true
    /// As tall as the tallest one beside it, in a row with a fixed height.
    var isInRow = false

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .face(.medium, 16)
            .lineLimit(2)
            .minimumScaleFactor(0.75)
            .multilineTextAlignment(.center)
            .foregroundStyle(weight == .normal ? Palette.ink : Palette.onInk)
            .padding(.horizontal, 14)
            .padding(.vertical, 8)
            .frame(
                maxWidth: fills ? .infinity : nil,
                minHeight: 46, maxHeight: isInRow ? .infinity : nil
            )
            .background(ground, in: .rect(cornerRadius: 9))
            .opacity(isEnabled ? (configuration.isPressed ? 0.6 : 1) : 0.4)
            .contentShape(.rect)
    }

    private var ground: Color {
        switch weight {
        case .strong: Palette.ink
        case .normal: Palette.button
        case .harsh: Palette.red
        }
    }
}

/// A small switch with its words behind it, which take a tap too.
struct SwitchStyle: ToggleStyle {
    func makeBody(configuration: Configuration) -> some View {
        Button { configuration.isOn.toggle() } label: {
            HStack(spacing: 10) {
                Capsule()
                    .fill(configuration.isOn ? Palette.ink : Palette.chosen)
                    .frame(width: 36, height: 21)
                    .overlay(alignment: configuration.isOn ? .trailing : .leading) {
                        Circle()
                            .fill(configuration.isOn ? Palette.onInk : Palette.muted)
                            .frame(width: 15, height: 15)
                            .padding(3)
                    }
                configuration.label
                    .face(.regular, 15)
                    .foregroundStyle(Palette.body)
            }
            .frame(minHeight: 44)
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityRepresentation {
            Toggle(isOn: configuration.$isOn) { configuration.label }
        }
    }
}

struct SquareButton: View {
    let symbol: String
    let label: String
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Image(systemName: symbol)
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(Palette.muted)
                .frame(width: 36, height: 36)
                .background(Palette.card, in: .rect(cornerRadius: 7))
                .padding(4)
                .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
    }
}

/// A row of parts that goes on below if there is no room for all of them.
struct Flow: Layout {
    var gap: CGFloat = 8
    var rowGap: CGFloat = 4

    /// The system rounds the width that it gives to whole pixels, so it can be a little less than
    /// what was asked for.
    private static let rounding: CGFloat = 0.5

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let places = places(subviews, proposal.width ?? .infinity)
        return places.size
    }

    func placeSubviews(
        in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()
    ) {
        for (view, place) in zip(subviews, places(subviews, bounds.width).origins) {
            let at = CGPoint(x: bounds.minX + place.x, y: bounds.minY + place.y)
            view.place(at: at, proposal: room(view, bounds.width))
        }
    }

    /// What is wider than a whole row breaks into lines.
    private func room(_ view: LayoutSubview, _ width: CGFloat) -> ProposedViewSize {
        view.sizeThatFits(.unspecified).width > width + Self.rounding
            ? ProposedViewSize(width: width, height: nil) : .unspecified
    }

    private func places(_ views: Subviews, _ width: CGFloat) -> (origins: [CGPoint], size: CGSize) {
        var origins: [CGPoint] = []
        var at = CGPoint.zero
        var height: CGFloat = 0
        var widest: CGFloat = 0
        for view in views {
            let size = view.sizeThatFits(room(view, width))
            if at.x > 0 && at.x + size.width > width + Self.rounding {
                at = CGPoint(x: 0, y: at.y + height + rowGap)
                height = 0
            }
            origins.append(at)
            at.x += size.width + gap
            height = max(height, size.height)
            widest = max(widest, at.x - gap)
        }
        return (origins, CGSize(width: widest, height: at.y + height))
    }
}

struct Notice: View {
    let text: String
    var tone = Tone.waits

    var body: some View {
        Text(text)
            .face(.medium, 14)
            .foregroundStyle(tone.color)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 14)
            .padding(.vertical, 10)
            .background(Palette.surface, in: .rect(cornerRadius: 9))
            .onChange(of: text, initial: true) {
                if tone == .stopped { AccessibilityNotification.Announcement(text).post() }
            }
    }
}

/// A sheet that is as high as what it has, with the buttons always in sight.
struct FittedSheet<Content: View, Buttons: View>: View {
    /// What went wrong. It is above the buttons, so that no keyboard hides it.
    var problem: String?
    @ViewBuilder let content: Content
    @ViewBuilder let buttons: Buttons
    @State private var contentHeight: CGFloat = 240
    @State private var buttonsHeight: CGFloat = 70

    var body: some View {
        VStack(spacing: 0) {
            ScrollView {
                content
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(20)
                    .onGeometryChange(for: CGFloat.self, of: \.size.height) { contentHeight = $0 }
            }
            .scrollBounceBehavior(.basedOnSize)
            VStack(spacing: 12) {
                if let problem { Notice(text: problem, tone: .stopped) }
                HStack(spacing: 10) { buttons }
            }
            .padding(.horizontal, 20)
            .padding(.vertical, 12)
            .onGeometryChange(for: CGFloat.self, of: \.size.height) { buttonsHeight = $0 }
        }
        .background(Palette.background)
        .presentationDetents([.height(contentHeight + buttonsHeight)])
        .presentationSizing(.form.fitted(horizontal: false, vertical: true))
    }
}

/// It grows with its text, for a person who writes more than a line.
struct WritingField: View {
    let prompt: String
    /// What it is for, if the prompt is only an example.
    var name: String?
    @Binding var text: String
    var lines = 4
    var isMono = false
    var isOneLine = false

    var body: some View {
        field
            .accessibilityLabel(name ?? prompt)
            .face(isMono ? .mono : .regular, isMono ? 14 : 16)
            .foregroundStyle(Palette.ink)
            .padding(12)
            .background(Palette.card, in: .rect(cornerRadius: 9))
            .overlay {
                RoundedRectangle(cornerRadius: 9).strokeBorder(Palette.line)
            }
    }

    @ViewBuilder private var field: some View {
        if isOneLine {
            TextField(prompt, text: $text)
        } else {
            TextField(prompt, text: $text, axis: .vertical)
                .lineLimit(lines...12)
        }
    }
}
