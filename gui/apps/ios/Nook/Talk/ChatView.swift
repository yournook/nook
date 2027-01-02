import SwiftUI

/// What was said, one row below the other. What is asked and the field are below it.
struct ChatRows: View {
    let talk: TalkModel
    let chat: ChatView
    @Binding var isFollowing: Bool
    @State private var position = ScrollPosition(edge: .bottom)
    /// What was the first row stays at the top when they come.
    @State private var awaitsEarlier = false

    var body: some View {
        ScrollViewReader { reader in rows(reader) }
    }

    private func rows(_ reader: ScrollViewProxy) -> some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 16) {
                if chat.hasEarlier {
                    Button(say("Show earlier")) {
                        awaitsEarlier = true
                        talk.core.showEarlier()
                    }
                    .buttonStyle(WideButton())
                }
                ForEach(talk.rows) { ChatRowView(row: $0.row) }
                ForEach(Array(chat.waiting.enumerated()), id: \.offset) { _, text in
                    Said(text: text).opacity(0.6)
                }
                if let says = chat.says {
                    Text(says).face(.regular, 14).foregroundStyle(Palette.muted)
                }
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 8)
        }
        .scrollPosition($position)
        .defaultScrollAnchor(.top, for: .alignment)
        .defaultScrollAnchor(isFollowing ? .bottom : .top, for: .sizeChanges)
        .onScrollGeometryChange(for: Place.self, of: Place.init) { old, new in
            if new.isAtEnd || new.hasSizes(of: old) {
                isFollowing = new.isAtEnd
            } else if isFollowing {
                // What came below, or a keyboard, does not take a person from the end.
                position.scrollTo(edge: .bottom)
            }
        }
        .onChange(of: talk.rows.first?.id) { first, _ in
            if awaitsEarlier, let first { reader.scrollTo(first, anchor: .top) }
            awaitsEarlier = false
        }
        .onChange(of: chat.waiting) { goToEnd() }
        .overlay(alignment: .bottomTrailing) {
            if !isFollowing { LatestButton(action: goToEnd) }
        }
        .scrollDismissesKeyboard(.interactively)
        .accessibilityIdentifier("chat")
    }

    private func goToEnd() {
        isFollowing = true
        position.scrollTo(edge: .bottom)
    }

    private struct Place: Equatable {
        let end: CGFloat
        let content: CGFloat
        let container: CGFloat

        init(_ area: ScrollGeometry) {
            (end, content) = (area.visibleRect.maxY, area.contentSize.height)
            container = area.containerSize.height
        }

        var isAtEnd: Bool { end >= content - 40 }

        func hasSizes(of other: Place) -> Bool {
            content == other.content && container == other.container
        }
    }
}

/// Goes back to the newest.
struct LatestButton: View {
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Label(say("Latest"), systemImage: "arrow.down")
                .face(.medium, 14)
                .foregroundStyle(Palette.onInk)
                .padding(.horizontal, 14)
                .frame(minHeight: 44)
                .background(Palette.ink, in: .capsule)
        }
        .buttonStyle(.plain)
        .padding(12)
    }
}

/// What the person said.
private struct Said: View {
    let text: String

    var body: some View {
        Text(text)
            .face(.regular, 16)
            .foregroundStyle(Palette.ink)
            .textSelection(.enabled)
            .padding(.horizontal, 14)
            .padding(.vertical, 10)
            .background(Palette.chosen, in: .rect(cornerRadius: 12))
            .padding(.leading, 48)
            .frame(maxWidth: .infinity, alignment: .trailing)
    }
}

private struct ChatRowView: View {
    let row: ChatRow

    var body: some View {
        switch row {
        case let .person(text): Said(text: text)
        case let .agent(blocks): BlocksView(blocks: blocks)
        case let .did(says, steps): Did(says: says, steps: steps)
        case let .answered(question, answer):
            VStack(alignment: .leading, spacing: 3) {
                Text(question).face(.regular, 14).foregroundStyle(Palette.muted)
                Text(answer).face(.regular, 16).foregroundStyle(Palette.ink)
            }
        case let .planned(says, blocks):
            VStack(alignment: .leading, spacing: 10) {
                Text(says).face(.medium, 14).foregroundStyle(Palette.muted)
                BlocksView(blocks: blocks)
            }
            .padding(14)
            .overlay { RoundedRectangle(cornerRadius: 10).strokeBorder(Palette.line) }
        case let .notShown(says):
            Text(says).face(.regular, 14).foregroundStyle(Palette.dim)
        }
    }
}

/// What the agent did, in one line that opens.
private struct Did: View {
    let says: String
    let steps: [DoneStep]
    @State private var isOpen = false

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Button { isOpen.toggle() } label: {
                HStack(spacing: 8) {
                    Image(systemName: isOpen ? "chevron.down" : "chevron.right")
                        .font(.system(size: 10, weight: .semibold))
                        .frame(width: 12)
                    Text(says).face(.mono, 13).multilineTextAlignment(.leading)
                }
                .foregroundStyle(Palette.muted)
                .frame(maxWidth: .infinity, minHeight: 32, alignment: .leading)
                .contentShape(.rect)
            }
            .buttonStyle(.plain)
            .accessibilityValue(isOpen ? say("Expanded") : say("Collapsed"))
            if isOpen {
                ForEach(Array(steps.enumerated()), id: \.offset) { _, step in
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text(step.text)
                            .face(.mono, 13)
                            .foregroundStyle(Palette.body)
                            .lineLimit(3)
                            .truncationMode(.middle)
                        if let says = step.says {
                            Text(says).face(.medium, 13).foregroundStyle(Palette.red).fixedSize()
                        }
                    }
                    .padding(.leading, 20)
                }
            }
        }
    }
}

struct BlocksView: View {
    @Environment(\.dynamicTypeSize) private var typeSize
    let blocks: [BlockView]

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            ForEach(Array(blocks.enumerated()), id: \.offset) { _, block in
                switch block {
                case let .text(look, depth, marker, spans):
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        if let marker {
                            Text(marker)
                                .face(.regular, 16)
                                .foregroundStyle(Palette.muted)
                                .frame(minWidth: 18, alignment: .leading)
                        }
                        Text(styled(spans, look))
                            .foregroundStyle(color(of: look))
                            .textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .padding(.leading, inset(depth))
                    .accessibilityAddTraits(look == .heading ? .isHeader : [])
                case let .code(depth, text): CodeBlock(text: text).padding(.leading, inset(depth))
                case .rule: Palette.line.frame(height: 1)
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func inset(_ depth: UInt32) -> CGFloat { CGFloat(min(depth, 6)) * 16 }

    private func color(of look: BlockLook) -> Color {
        switch look {
        case .body: Palette.body
        case .heading: Palette.ink
        case .quote: Palette.muted
        }
    }

    private func styled(_ spans: [SpanView], _ look: BlockLook) -> AttributedString {
        spans.reduce(into: AttributedString()) { all, span in
            var part = AttributedString(span.text)
            let isStrong = span.isStrong || look == .heading
            // The font has no italic.
            let plain: Face = span.isEmphasized ? .medium : .regular
            let face: Face = span.isCode ? .mono : isStrong ? .semibold : plain
            part.font = face.font(span.isCode ? 14.5 : 16, at: typeSize)
            if span.isCode { part.backgroundColor = Palette.surface }
            all += part
        }
    }
}

/// Its lines are not broken: one scrolls to the side.
private struct CodeBlock: View {
    let text: String

    var body: some View {
        ScrollView(.horizontal) {
            Text(text)
                .face(.mono, 13)
                .foregroundStyle(Palette.body)
                .textSelection(.enabled)
                .padding(12)
        }
        .scrollBounceBehavior(.basedOnSize, axes: .horizontal)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Palette.surface, in: .rect(cornerRadius: 9))
    }
}

/// What the agent waits for. Only a tap on one of these answers it.
struct AsksCard: View {
    let talk: TalkModel
    let asks: AsksView
    let showTerminal: () -> Void
    @State private var height: CGFloat = 120

    var body: some View {
        ViewThatFits(in: .vertical) {
            card {
                ScrollView { asked.onGeometryChange(for: CGFloat.self, of: \.size.height) { height = $0 } }
                    .scrollBounceBehavior(.basedOnSize)
                    .frame(minHeight: least, idealHeight: least, maxHeight: height)
            }
            // Beside the keyboard. Nobody says yes before what they say it to was on the screen.
            ScrollView { card { asked } }
        }
        .background(Palette.panel, in: .rect(cornerRadius: 12))
        .overlay { RoundedRectangle(cornerRadius: 12).strokeBorder(Palette.yellowMark) }
        .onChange(of: asks.id, initial: true) {
            AccessibilityNotification.Announcement(asks.title).post()
        }
    }

    /// Of what the agent asks about, above the buttons.
    private var least: CGFloat { min(height, 140) }

    private func card(@ViewBuilder _ asked: () -> some View) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .firstTextBaseline) {
                Text(asks.title)
                    .face(.semibold, 17)
                    .foregroundStyle(Palette.ink)
                    .accessibilityAddTraits(.isHeader)
                Spacer(minLength: 8)
                if let step = asks.step {
                    Text(step).face(.mono, 13).foregroundStyle(Palette.muted)
                }
            }
            asked()
            if let says = asks.says {
                Text(says).face(.regular, 15).foregroundStyle(Palette.muted)
            }
            ForEach(Array(asks.buttons.enumerated()), id: \.offset) { _, button in
                VStack(alignment: .leading, spacing: 4) {
                    Button(button.label) { press(button.press) }
                        .buttonStyle(WideButton(weight: button.isMain ? .strong : .normal))
                    if let about = button.about {
                        Text(about).face(.regular, 13).foregroundStyle(Palette.dim)
                    }
                }
            }
        }
        .padding(14)
    }

    private var asked: some View {
        VStack(alignment: .leading, spacing: 10) {
            ForEach(Array(asks.parts.enumerated()), id: \.offset) { part($0.element) }
            ForEach(Array(asks.choices.enumerated()), id: \.offset) { at, choice in
                choiceButton(choice, at: UInt32(at))
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func press(_ press: ChatPress) {
        if press == .terminal {
            showTerminal()
        } else {
            talk.press(press, of: asks.id)
        }
    }

    @ViewBuilder private func part(_ part: AskedPart) -> some View {
        switch part {
        case let .text(text): Text(text).face(.regular, 16).foregroundStyle(Palette.body)
        case let .code(text): CodeBlock(text: text)
        case let .detail(name, text):
            VStack(alignment: .leading, spacing: 2) {
                Text(name).face(.medium, 13).foregroundStyle(Palette.muted)
                Text(text).face(.regular, 15).foregroundStyle(Palette.body)
            }
        case let .blocks(blocks): BlocksView(blocks: blocks)
        }
    }

    private func choiceButton(_ choice: AskedChoice, at place: UInt32) -> some View {
        Button { press(.choice(place: place)) } label: {
            HStack(alignment: .firstTextBaseline, spacing: 10) {
                Image(systemName: symbol(choice)).foregroundStyle(Palette.ink)
                VStack(alignment: .leading, spacing: 2) {
                    Text(choice.label).face(.medium, 16).foregroundStyle(Palette.ink)
                    if !choice.about.isEmpty {
                        Text(choice.about).face(.regular, 14).foregroundStyle(Palette.muted)
                    }
                }
                .multilineTextAlignment(.leading)
                Spacer(minLength: 0)
            }
            .padding(12)
            .frame(minHeight: 48)
            .background(Palette.button, in: .rect(cornerRadius: 9))
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(choice.isPicked ? .isSelected : [])
    }

    private func symbol(_ choice: AskedChoice) -> String {
        switch (asks.several, choice.isPicked) {
        case (true, true): "checkmark.square.fill"
        case (true, false): "square"
        case (false, true): "largecircle.fill.circle"
        case (false, false): "circle"
        }
    }
}

/// What became of the last tap or text.
struct ChatNoticeRow: View {
    let talk: TalkModel
    let notice: ChatNotice
    let showTerminal: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(notice.says)
                .face(.medium, 14)
                .foregroundStyle(Palette.body)
                .frame(maxWidth: .infinity, alignment: .leading)
            switch notice.help {
            case .none: EmptyView()
            case .terminal:
                Button(say("Show the terminal"), action: showTerminal).buttonStyle(WideButton())
            case .erase:
                Button(say("Erase it and send")) { talk.sayInChat(erase: true) }
                    .buttonStyle(WideButton())
            }
        }
        .onChange(of: notice, initial: true) {
            AccessibilityNotification.Announcement(notice.says).post()
        }
    }
}
