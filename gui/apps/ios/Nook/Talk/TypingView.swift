import SwiftUI
import UIKit

/// The keyboard of the system, straight into the terminal: what is typed goes there at once. Only
/// what an input method still composes is seen here.
struct TypingView: UIViewRepresentable {
    @Environment(\.dynamicTypeSize) private var typeSize
    let talk: TalkModel
    @Binding var isComposing: Bool

    func makeUIView(context: Context) -> TypingTextView {
        let view = TypingTextView()
        view.onText = { [weak talk] in talk?.type($0) }
        view.onKey = { [weak talk] in talk?.type(key: $0, held: $1) }
        view.onPaste = { [weak talk] in talk?.paste($0) }
        talk.field = view
        return view
    }

    func updateUIView(_ view: TypingTextView, context: Context) {
        view.onCompose = { if isComposing != $0 { isComposing = $0 } }
        view.font = Face.mono.field(15, at: typeSize)
        view.accessibilityLabel = say("Type into the terminal")
    }
}

extension UITextView {
    /// A command is no prose, and a password must not be learned or suggested.
    func fitForShell() {
        autocorrectionType = .no
        autocapitalizationType = .none
        spellCheckingType = .no
        smartQuotesType = .no
        smartDashesType = .no
        smartInsertDeleteType = .no
        inlinePredictionType = .no
    }
}

final class TypingTextView: UITextView, UITextViewDelegate {
    var onText: (String) -> Void = { _ in }
    var onKey: (String, Held) -> Void = { _, _ in }
    var onPaste: (String) -> Void = { _ in }
    var onCompose: (Bool) -> Void = { _ in }

    init() {
        super.init(frame: .zero, textContainer: nil)
        delegate = self
        backgroundColor = .clear
        textColor = UIColor(Palette.ink)
        tintColor = .clear
        textContainerInset = UIEdgeInsets(top: 9, left: 8, bottom: 9, right: 8)
        fitForShell()
        // On an iPad, it would offer to undo what the shell has already.
        inputAssistantItem.leadingBarButtonGroups = []
        inputAssistantItem.trailingBarButtonGroups = []
        accessibilityIdentifier = "typing"
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("made in code") }

    /// The system remembers the keyboard that the person has chosen for terminals.
    override var textInputContextIdentifier: String? { "terminal" }

    /// There is always something to delete in the terminal. Without it, a key that is held deletes
    /// only once.
    override var hasText: Bool { true }

    func textViewDidChange(_ view: UITextView) {
        let isComposing = markedTextRange != nil
        onCompose(isComposing)
        guard !isComposing, let typed = text, !typed.isEmpty else { return }
        text = ""
        onText(typed)
    }

    override func deleteBackward() {
        if markedTextRange == nil { onKey("backspace", .nothing) } else { super.deleteBackward() }
    }

    override func paste(_ sender: Any?) {
        if let pasted = UIPasteboard.general.string { onPaste(pasted) }
    }

    override func canPerformAction(_ action: Selector, withSender sender: Any?) -> Bool {
        switch action {
        case #selector(pressKey(_:)): true
        case #selector(paste(_:)): UIPasteboard.general.hasStrings
        // There is no text here to choose or to change.
        default: false
        }
    }

    /// Of a keyboard with keys, those that write nothing, by their names in the core.
    private static let keys: [String: String] = [
        UIKeyCommand.inputEscape: "escape", "\t": "tab",
        UIKeyCommand.inputUpArrow: "up", UIKeyCommand.inputDownArrow: "down",
        UIKeyCommand.inputLeftArrow: "left", UIKeyCommand.inputRightArrow: "right",
        UIKeyCommand.inputHome: "home", UIKeyCommand.inputEnd: "end",
        UIKeyCommand.inputPageUp: "pageup", UIKeyCommand.inputPageDown: "pagedown",
        UIKeyCommand.inputDelete: "backspace",
        UIKeyCommand.f1: "f1", UIKeyCommand.f2: "f2", UIKeyCommand.f3: "f3", UIKeyCommand.f4: "f4",
        UIKeyCommand.f5: "f5", UIKeyCommand.f6: "f6", UIKeyCommand.f7: "f7", UIKeyCommand.f8: "f8",
        UIKeyCommand.f9: "f9", UIKeyCommand.f10: "f10", UIKeyCommand.f11: "f11",
        UIKeyCommand.f12: "f12",
    ]

    private static let commands: [UIKeyCommand] = {
        let held: [UIKeyModifierFlags] = [[], .shift, .alternate, .control]
        var all = keys.keys.flatMap { input in held.map { command(input, $0) } }
        all += "abcdefghijklmnopqrstuvwxyz[]\\/ ".map { command(String($0), .control) }
        // To the ends of the line, and all before the cursor.
        all += [UIKeyCommand.inputLeftArrow, UIKeyCommand.inputRightArrow, UIKeyCommand.inputDelete].map {
            command($0, .command)
        }
        return all
    }()

    private static func command(_ input: String, _ held: UIKeyModifierFlags) -> UIKeyCommand {
        let command = UIKeyCommand(
            input: input, modifierFlags: held, action: #selector(pressKey(_:))
        )
        command.wantsPriorityOverSystemBehavior = true
        return command
    }

    override var keyCommands: [UIKeyCommand]? {
        // The keys belong to an input method that composes.
        markedTextRange == nil ? Self.commands : super.keyCommands
    }

    @objc private func pressKey(_ command: UIKeyCommand) {
        guard let input = command.input else { return }
        let flags = command.modifierFlags
        let held = Held(
            control: flags.contains(.control), alt: flags.contains(.alternate),
            shift: flags.contains(.shift), command: flags.contains(.command)
        )
        onKey(Self.keys[input] ?? (input == " " ? "space" : input), held)
    }
}
