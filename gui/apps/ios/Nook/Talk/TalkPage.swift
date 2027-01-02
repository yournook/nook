import SwiftUI

/// A conversation with an agent, on the whole screen.
struct TalkPage: View {
    @Environment(\.horizontalSizeClass) private var width
    let computer: OpenComputer
    let talk: TalkModel
    @State private var isFollowing = true
    @State private var asksToClear = false

    var body: some View {
        VStack(spacing: 0) {
            if let view = talk.view {
                head(view)
                if let notice = talk.problem ?? view.notice {
                    Notice(text: notice, tone: talk.problem == nil ? .waits : .stopped)
                        .padding(.horizontal, 12)
                        .padding(.bottom, 8)
                }
                if let chat = view.chat {
                    ChatRows(talk: talk, chat: chat, isFollowing: $isFollowing)
                        .frame(minHeight: 60)
                        .overlay(alignment: .top) { Toast(computer: computer).padding(.top, 12) }
                } else {
                    terminal(view)
                }
                // What is asked comes before what was said.
                bottom(view).layoutPriority(view.chat?.asks == nil ? 0 : 1)
            } else {
                Gone { computer.talk = nil }
            }
        }
        .background(Palette.panel)
        .sheet(isPresented: $asksToClear) {
            ClearSheet(talk: talk) { said in
                asksToClear = false
                computer.talk = nil
                computer.toast = said
            }
        }
        .onChange(of: talk.view?.state) { _, state in
            if let state, !state.isEmpty { AccessibilityNotification.Announcement(state).post() }
        }
    }

    private func head(_ view: TalkView) -> some View {
        HStack(spacing: 6) {
            SquareButton(symbol: "xmark", label: say("Close")) { computer.talk = nil }
            VStack(alignment: .leading, spacing: 1) {
                Text(view.title)
                    .face(.regular, 16)
                    .foregroundStyle(Palette.ink)
                    .lineLimit(1)
                    .accessibilityAddTraits(.isHeader)
                if !view.state.isEmpty {
                    HStack(spacing: 6) {
                        if !view.symbol.isEmpty {
                            MarkView(symbol: view.symbol, turns: view.turns, tone: view.tone, size: 12)
                        }
                        Text(view.state)
                            .face(.medium, 13)
                            .foregroundStyle(view.tone == .quiet ? Palette.muted : view.tone.color)
                            .lineLimit(1)
                    }
                }
            }
            Spacer(minLength: 8)
            if view.hasChat { switchView(isChat: view.chat != nil) }
            if width == .regular {
                if let isDecided = view.isDecided {
                    decided(isDecided).toggleStyle(SwitchStyle())
                    end(isDecided: isDecided)
                }
                if view.canClear {
                    Button(say("Clear the conversation")) { asksToClear = true }
                        .buttonStyle(WideButton(fills: false))
                }
            } else if view.isDecided != nil || view.canClear {
                menu(view)
            }
        }
        .padding(.leading, 6)
        .padding(.trailing, 8)
        .frame(minHeight: 58)
    }

    private func switchView(isChat: Bool) -> some View {
        SquareButton(
            symbol: isChat ? "terminal" : "text.bubble",
            label: isChat ? say("Show the terminal") : say("Show the chat")
        ) { show(chat: !isChat) }
    }

    private func show(chat isChat: Bool) {
        isFollowing = true
        talk.show(chat: isChat)
    }

    private func decided(_ isDecided: Bool) -> some View {
        Toggle(say("It is decided"), isOn: Binding(get: { isDecided }, set: { talk.decide($0) }))
    }

    private func finish() {
        talk.ask { try $0.finish() } then: { said in
            // What was not sent is still to be read there.
            if talk.text.isEmpty { computer.talk = nil }
            computer.toast = said
        }
    }

    private func end(isDecided: Bool, fills: Bool = false) -> some View {
        Button(say("End talk, run gates"), action: finish)
            .buttonStyle(WideButton(weight: isDecided ? .strong : .normal, fills: fills))
            .disabled(talk.isBusy)
    }

    private func menu(_ view: TalkView) -> some View {
        Menu {
            if let isDecided = view.isDecided {
                decided(isDecided)
                Button(say("End talk, run gates"), action: finish).disabled(talk.isBusy)
            }
            if view.canClear {
                Button(say("Clear the conversation"), role: .destructive) { asksToClear = true }
            }
        } label: {
            Image(systemName: "ellipsis")
                .font(.system(size: 17, weight: .semibold))
                .foregroundStyle(Palette.muted)
                .frame(width: 44, height: 44)
                .contentShape(.rect)
        }
        .accessibilityLabel(say("More that you can do"))
    }

    private func terminal(_ view: TalkView) -> some View {
        TerminalView(
            talk: talk,
            name: view.isLead ? say("The terminal of the lead") : say("The terminal of the agent"),
            isFollowing: $isFollowing
        ) { computer.toast = say("Copied to the clipboard.") }
        .overlay(alignment: .bottomTrailing) {
            if !isFollowing { LatestButton { talk.terminal?.follow() } }
        }
        // What the agent asks is at the bottom.
        .overlay(alignment: .top) { Toast(computer: computer).padding(.top, 12) }
    }

    @ViewBuilder private func bottom(_ view: TalkView) -> some View {
        VStack(spacing: 8) {
            if let unsure = view.unsure { UnsureNote(talk: talk, unsure: unsure) }
            if let asks = view.chat?.asks {
                AsksCard(talk: talk, asks: asks) { show(chat: false) }.id(asks.id)
            }
            if let notice = view.chat?.notice {
                ChatNoticeRow(talk: talk, notice: notice) { show(chat: false) }
            }
            if width != .regular, view.isDecided == true { end(isDecided: true, fills: true) }
            if view.canStartAgain {
                Button(view.isLead ? say("Start it again") : say("Try again")) {
                    talk.core.startAgain()
                }
                .buttonStyle(WideButton(weight: .strong, fills: width != .regular))
            }
            if view.hasEnded {
                if !talk.text.isEmpty {
                    Notice(text: say("The conversation has ended. Your text was not sent."))
                }
                if !view.canStartAgain {
                    Button(say("Close")) { computer.talk = nil }
                        .buttonStyle(WideButton(fills: width != .regular))
                }
            } else if view.chat == nil {
                KeyRow(talk: talk).disabled(!view.canType)
            }
            if !view.hasEnded || !talk.text.isEmpty { field(view) }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
    }

    private func field(_ view: TalkView) -> some View {
        @Bindable var talk = talk
        let chat = view.chat?.field
        let canSend = chat?.canSend ?? view.canType
        let hint = chat?.hint ?? (view.isLead ? say("Write to the lead") : say("Write to the agent"))
        return HStack(alignment: .bottom, spacing: 8) {
            TalkField(
                text: $talk.text,
                name: hint,
                isControl: talk.isControl, canSend: canSend, passesKeys: chat == nil,
                onSend: talk.send
            ) { key, control in
                if control { talk.isControl = true }
                talk.press(key)
            } onMake: {
                talk.field = $0
            }
            .frame(maxWidth: .infinity)
            .overlay(alignment: .topLeading) {
                if talk.text.isEmpty {
                    Text(hint)
                        .face(.regular, 16)
                        .foregroundStyle(Palette.dim)
                        .padding(.horizontal, 12)
                        .padding(.vertical, 11)
                        .allowsHitTesting(false)
                        .accessibilityHidden(true)
                }
            }
            .background(Palette.card, in: .rect(cornerRadius: 9))
            .overlay { RoundedRectangle(cornerRadius: 9).strokeBorder(Palette.line) }
            if view.chat?.canBreakOff == true, talk.text.isEmpty {
                Button(say("Interrupt"), action: talk.breakOff).buttonStyle(WideButton(fills: false))
            } else if !view.hasEnded {
                let isSecond = view.chat?.asks != nil
                Button(chat?.button ?? say("Send"), action: talk.send)
                    .buttonStyle(WideButton(weight: isSecond ? .normal : .strong, fills: false))
                    .disabled(!canSend || talk.text.isEmpty)
            }
        }
    }
}

/// What was typed while the connection broke. It is not sent again by itself.
private struct UnsureNote: View {
    let talk: TalkModel
    let unsure: UnsureView

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(say("This may not have arrived"))
                .face(.medium, 14)
                .foregroundStyle(Palette.yellow)
            Text(unsure.says)
                .face(.regular, 15)
                .foregroundStyle(Palette.ink)
                .lineLimit(4)
                .frame(maxWidth: .infinity, alignment: .leading)
            HStack(spacing: 8) {
                if unsure.text != nil {
                    Button(say("Put it back in the field"), action: talk.putBack)
                        .buttonStyle(WideButton())
                }
                Button(say("Close"), action: talk.forgetUnsure).buttonStyle(WideButton())
            }
        }
        .padding(12)
        .background(Palette.surface, in: .rect(cornerRadius: 9))
    }
}

/// The keys that answer most questions are there without scrolling.
private struct KeyRow: View {
    @Environment(\.isEnabled) private var isEnabled
    @Environment(\.horizontalSizeClass) private var width
    let talk: TalkModel

    private struct Key: Identifiable {
        let id: String
        let key: TalkKey
        var label: String?
    }

    private static let first: [Key] = [
        Key(id: "esc", key: .escape), Key(id: "1", key: .character(text: "1")),
        Key(id: "2", key: .character(text: "2")), Key(id: "3", key: .character(text: "3")),
        Key(id: "4", key: .character(text: "4")), Key(id: "enter", key: .enter),
    ]

    private var others: [Key] {
        [
            Key(id: "↑", key: .up, label: say("Up")), Key(id: "↓", key: .down, label: say("Down")),
            Key(id: "←", key: .left, label: say("Left")),
            Key(id: "→", key: .right, label: say("Right")),
            Key(id: "tab", key: .tab), Key(id: "shift+tab", key: .backTab),
        ]
    }

    var body: some View {
        GeometryReader { area in
            // A part of the next one says that there are more.
            let wide = width == .regular ? 58 : max(44, (area.size.width - 6 * 6 - 18) / 6)
            ScrollView(.horizontal) {
                HStack(spacing: 6) {
                    ForEach(Self.first + others) { key in
                        keyButton(key.id, width: wide) { talk.press(key.key) }
                            .accessibilityLabel(key.label ?? key.id)
                    }
                    keyButton("ctrl", width: wide, isOn: talk.isControl) { talk.isControl.toggle() }
                        .accessibilityAddTraits(talk.isControl ? .isSelected : [])
                        .accessibilityHint(say("The next letter goes with it"))
                }
            }
            .scrollIndicators(.hidden)
        }
        .frame(height: 44)
    }

    private func keyButton(
        _ name: String, width: CGFloat, isOn: Bool = false, press: @escaping () -> Void
    ) -> some View {
        Button(action: press) {
            Text(verbatim: name)
                .face(.mono, 14)
                .dynamicTypeSize(...DynamicTypeSize.xxLarge)
                .lineLimit(1)
                .fixedSize()
                .foregroundStyle(isOn ? Palette.onInk : Palette.ink)
                .padding(.horizontal, 6)
                .frame(minWidth: width, minHeight: 44)
                .background(isOn ? Palette.ink : Palette.button, in: .rect(cornerRadius: 8))
                .opacity(isEnabled ? 1 : 0.4)
                .contentShape(.rect)
        }
        .buttonStyle(.plain)
    }
}

private struct ClearSheet: View {
    @Environment(\.dismiss) private var dismiss
    let talk: TalkModel
    let onDone: (String) -> Void

    var body: some View {
        let question = talk.core.asksToClear()
        FittedSheet(problem: talk.problem) {
            VStack(alignment: .leading, spacing: 14) {
                Text(question.title)
                    .face(.semibold, 20)
                    .foregroundStyle(Palette.ink)
                    .accessibilityAddTraits(.isHeader)
                ForEach(question.says, id: \.self) { said in
                    Text(said).face(.regular, 15).foregroundStyle(Palette.body)
                }
            }
        } buttons: {
            Button(say("Cancel")) { dismiss() }.buttonStyle(WideButton())
            Button(question.button) { talk.ask { try $0.clear() } then: { onDone($0) } }
                .buttonStyle(WideButton(weight: .harsh))
                .disabled(talk.isBusy)
        }
    }
}

extension View {
    /// The conversation over this, if it is what is in front.
    func talk(of computer: OpenComputer, if isInFront: Bool) -> some View {
        cover(isInFront ? computer.talk : nil) { computer.talk = nil } page: {
            TalkPage(computer: computer, talk: $0)
        }
    }

    /// Only what it is about opens and closes the page. The system must not: on a large phone that
    /// turns, it takes the page away with the view below, and the next one opens it again.
    func cover<Item: Identifiable>(
        _ item: Item?, close: @escaping () -> Void, page: @escaping (Item) -> some View
    ) -> some View {
        fullScreenCover(item: Binding(get: { item }, set: { _ in })) {
            page($0).accessibilityAction(.escape, close).id($0.id)
        }
    }
}
