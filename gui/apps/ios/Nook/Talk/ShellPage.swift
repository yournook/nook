import SwiftUI

/// The terminal of the person, on the whole screen. Their shell runs in it, and no agent.
///
/// It begins with the keyboard straight in the terminal: a shell completes, a pager turns, and a
/// password is asked for with each key at once. The field is there for what is written first and then
/// sent, such as with dictation.
struct ShellPage: View {
    @Environment(\.horizontalSizeClass) private var width
    let computer: OpenComputer
    let talk: TalkModel
    @State private var isFollowing = true
    @State private var asksToClose = false
    @State private var usesField: Bool
    @State private var isComposing = false

    init(computer: OpenComputer, talk: TalkModel) {
        self.computer = computer
        self.talk = talk
        // What was written and not sent is there.
        _usesField = State(initialValue: !talk.text.isEmpty)
    }

    var body: some View {
        VStack(spacing: 0) {
            if let view = talk.view {
                head(view)
                if let notice = talk.problem ?? view.notice {
                    Notice(text: notice, tone: talk.problem == nil ? .waits : .stopped)
                        .padding(.horizontal, 12)
                        .padding(.bottom, 8)
                }
                terminal
                bottom(view)
            }
        }
        .background(Palette.panel)
        .sheet(isPresented: $asksToClose) {
            ClearSheet(talk: talk) { said in
                asksToClose = false
                computer.talk = nil
                computer.toast = said
            }
        }
        .onChange(of: talk.view?.state) { _, state in
            if let state, !state.isEmpty { AccessibilityNotification.Announcement(state).post() }
        }
        .onChange(of: talk.view?.canType == true, initial: true) { _, canType in
            if canType, !usesField { showKeyboard() }
        }
        // What may not have arrived was put back.
        .onChange(of: talk.text.isEmpty) { _, isEmpty in if !isEmpty { usesField = true } }
    }

    /// SwiftUI must be done with its views by then, see `TalkModel`.
    private func showKeyboard() {
        Task { talk.field?.becomeFirstResponder() }
    }

    private func head(_ view: TalkView) -> some View {
        HStack(spacing: 6) {
            // The shell goes on, so this is no cross.
            SquareButton(symbol: "chevron.down", label: say("Back, the terminal stays open")) {
                computer.talk = nil
            }
            VStack(alignment: .leading, spacing: 1) {
                Text(view.title)
                    .face(.regular, 16)
                    .foregroundStyle(Palette.ink)
                    .lineLimit(1)
                    .accessibilityAddTraits(.isHeader)
                if !view.state.isEmpty {
                    Text(view.state).face(.medium, 13).foregroundStyle(Palette.muted).lineLimit(1)
                }
            }
            Spacer(minLength: 8)
            if !view.hasEnded { way }
            if view.canClear {
                if width == .regular {
                    Button(say("Close the terminal")) { asksToClose = true }
                        .buttonStyle(WideButton(fills: false))
                } else {
                    SquareButton(symbol: "xmark", label: say("Close the terminal")) {
                        asksToClose = true
                    }
                }
            }
        }
        .padding(.leading, 6)
        .padding(.trailing, 8)
        .frame(minHeight: 58)
    }

    private var terminal: some View {
        TerminalView(talk: talk, name: say("Terminal"), isFollowing: $isFollowing) {
            computer.toast = say("Copied to the clipboard.")
        } onTap: {
            if !usesField { showKeyboard() }
        }
        .overlay(alignment: .bottomTrailing) {
            if !isFollowing { LatestButton { talk.terminal?.follow() } }
        }
        .overlay(alignment: .bottomLeading) { typing }
        // What the shell says is at the bottom.
        .overlay(alignment: .top) { Toast(computer: computer).padding(.top, 12) }
    }

    /// It lies over the terminal, which keeps its size.
    @ViewBuilder private var typing: some View {
        if !usesField, talk.view?.hasEnded == false {
            TypingView(talk: talk, isComposing: $isComposing)
                .frame(maxWidth: .infinity)
                .frame(height: isComposing ? 42 : 1)
                .background(isComposing ? Palette.surface : .clear)
        }
    }

    @ViewBuilder private func bottom(_ view: TalkView) -> some View {
        VStack(spacing: 8) {
            if let unsure = view.unsure { UnsureNote(talk: talk, unsure: unsure) }
            if view.canStartAgain {
                Button(say("Try again")) { talk.core.startAgain() }
                    .buttonStyle(WideButton(weight: .strong, fills: width != .regular))
            }
            if view.hasEnded {
                if !talk.text.isEmpty {
                    Notice(text: say("The terminal is closed. Your text was not sent."))
                }
                if !view.canStartAgain {
                    Button(say("Close")) { computer.talk = nil }
                        .buttonStyle(WideButton(fills: width != .regular))
                }
            } else {
                ShellKeys(talk: talk).disabled(!view.canType)
            }
            if usesField, !view.hasEnded || !talk.text.isEmpty { ShellField(talk: talk, view: view) }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
    }

    /// From one way to type to the other.
    private var way: some View {
        SquareButton(
            symbol: usesField ? "keyboard" : "square.and.pencil",
            label: usesField
                ? say("Type straight into the terminal") : say("Write a line first, then send it")
        ) {
            usesField.toggle()
            showKeyboard()
        }
    }
}

/// A line is written here first, and goes to the shell as a whole.
private struct ShellField: View {
    let talk: TalkModel
    let view: TalkView

    var body: some View {
        @Bindable var talk = talk
        HStack(alignment: .bottom, spacing: 8) {
            TalkField(
                text: $talk.text, name: say("Write a command"),
                isControl: talk.isControl, canSend: view.canType, onSend: talk.send
            ) { key, control in
                if control { talk.isControl = true }
                talk.press(key)
            } onMake: {
                $0.fitForShell()
                talk.field = $0
            }
            .frame(maxWidth: .infinity)
            .overlay(alignment: .topLeading) {
                if talk.text.isEmpty {
                    Text(say("Write a command"))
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
            if !view.hasEnded {
                Button(say("Send"), action: talk.send)
                    .buttonStyle(WideButton(weight: .strong, fills: false))
                    .disabled(!view.canType || talk.text.isEmpty)
            }
        }
    }
}
