import Foundation

/// Straight into the terminal. The person sees there whether it arrived.
extension TalkModel {
    func type(_ text: String) {
        if isControl, text.count == 1 { return type(key: text.lowercased()) }
        if core.typeText(text: text) { terminal?.follow() }
    }

    /// Together with ctrl if that waits for a key.
    func type(key: String, held: Held = .nothing) {
        var held = held
        held.control = held.control || isControl
        if isControl { isControl = false }
        if core.typeKey(name: key, held: held) { terminal?.follow() }
    }

    func paste(_ text: String) {
        if core.paste(text: text) { terminal?.follow() }
    }
}

extension Held {
    static let nothing = Held(control: false, alt: false, shift: false, command: false)
    static let control = Held(control: true, alt: false, shift: false, command: false)
}
