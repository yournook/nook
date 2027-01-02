import SwiftUI
import UIKit

/// The field of the system, with its input methods, dictation, and paste. It grows up to five lines.
struct TalkField: UIViewRepresentable {
    @Environment(\.dynamicTypeSize) private var typeSize
    @Binding var text: String
    let name: String
    /// The next letter goes to the agent at once, together with ctrl.
    let isControl: Bool
    let canSend: Bool
    let onSend: () -> Void
    let onKey: (TalkKey, _ control: Bool) -> Void

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    func makeUIView(context: Context) -> TalkTextView {
        let view = TalkTextView()
        view.delegate = context.coordinator
        view.backgroundColor = .clear
        view.textColor = UIColor(Palette.ink)
        view.textContainerInset = UIEdgeInsets(top: 11, left: 8, bottom: 11, right: 8)
        view.textContainer.lineFragmentPadding = 4
        view.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        // Much of it is code, or for a program.
        view.smartQuotesType = .no
        view.smartDashesType = .no
        view.autocapitalizationType = .none
        return view
    }

    func updateUIView(_ view: TalkTextView, context: Context) {
        context.coordinator.field = self
        // An input method has the text as long as it composes.
        if view.text != text, view.markedTextRange == nil { view.text = text }
        view.font = Face.regular.field(16, at: typeSize)
        view.adjustsFontForContentSizeCategory = false
        view.accessibilityLabel = name
        view.canSend = canSend
        view.onSend = onSend
        view.onKey = onKey
        let keyboard: UIKeyboardType = isControl ? .asciiCapable : .default
        if view.keyboardType != keyboard {
            view.keyboardType = keyboard
            view.reloadInputViews()
        }
        if isControl, !view.isFirstResponder { view.becomeFirstResponder() }
    }

    func sizeThatFits(_ size: ProposedViewSize, uiView: TalkTextView, context: Context) -> CGSize? {
        guard let width = size.width, width.isFinite, width > 0 else { return nil }
        let inset = uiView.textContainerInset
        let most = (uiView.font?.lineHeight ?? 20) * 5 + inset.top + inset.bottom
        let fits = uiView.sizeThatFits(CGSize(width: width, height: .greatestFiniteMagnitude))
        uiView.isScrollEnabled = fits.height > most
        return CGSize(width: width, height: min(fits.height, most).rounded(.up))
    }

    @MainActor
    final class Coordinator: NSObject, UITextViewDelegate {
        var field: TalkField

        init(_ field: TalkField) { self.field = field }

        func textViewDidChange(_ view: UITextView) { field.text = view.text }

        func textView(
            _ view: UITextView, shouldChangeTextIn range: NSRange, replacementText text: String
        ) -> Bool {
            guard field.isControl, text.count == 1 else { return true }
            field.onKey(.character(text: text.lowercased()), true)
            return false
        }
    }
}

/// On a keyboard with keys, enter sends, and shift+enter begins a new line. Keys that write nothing
/// are for the agent, and those that move in the text only as long as there is none.
final class TalkTextView: UITextView {
    var canSend = false
    var onSend: () -> Void = {}
    var onKey: (TalkKey, _ control: Bool) -> Void = { _, _ in }

    private static let always: [(String, UIKeyModifierFlags, TalkKey)] = [
        (UIKeyCommand.inputEscape, [], .escape),
        ("\t", .shift, .backTab),
    ]
    private static let withoutText: [(String, UIKeyModifierFlags, TalkKey)] = [
        ("\r", [], .enter),
        ("\t", [], .tab),
        (UIKeyCommand.inputUpArrow, [], .up),
        (UIKeyCommand.inputDownArrow, [], .down),
        (UIKeyCommand.inputLeftArrow, [], .left),
        (UIKeyCommand.inputRightArrow, [], .right),
    ]

    override var keyCommands: [UIKeyCommand]? {
        // The keys belong to an input method that composes.
        guard canSend, markedTextRange == nil else { return super.keyCommands }
        let keys = Self.always + (text.isEmpty ? Self.withoutText : [])
        var commands = keys.map { command($0.0, $0.1, #selector(pressKey)) }
        if !text.isEmpty { commands.append(command("\r", [], #selector(pressSend))) }
        commands += "abcdefghijklmnopqrstuvwxyz".map {
            command(String($0), .control, #selector(pressControl))
        }
        return commands
    }

    private func command(
        _ input: String, _ modifiers: UIKeyModifierFlags, _ action: Selector
    ) -> UIKeyCommand {
        let command = UIKeyCommand(input: input, modifierFlags: modifiers, action: action)
        command.wantsPriorityOverSystemBehavior = true
        return command
    }

    @objc private func pressSend() { onSend() }

    @objc private func pressKey(_ command: UIKeyCommand) {
        let keys = Self.always + Self.withoutText
        let key = keys.first { $0.0 == command.input && $0.1 == command.modifierFlags }
        if let key { onKey(key.2, false) }
    }

    @objc private func pressControl(_ command: UIKeyCommand) {
        if let letter = command.input { onKey(.character(text: letter), true) }
    }
}
