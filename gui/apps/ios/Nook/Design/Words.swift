import SwiftUI

/// The language of everything that nook says. The texts of the other languages are in Rust, where
/// those of the computer are too.
@Observable
final class Words: @unchecked Sendable {
    static let shared = Words()
    private static let key = "language"

    /// The tag of the one that is spoken. Whoever reads it is drawn again in the next one.
    private(set) var language = ""
    /// The tag of what the person has chosen, or `nil` as the system.
    @MainActor private(set) var choice = UserDefaults.standard.string(forKey: key)

    private init() {
        let choice = UserDefaults.standard.string(forKey: Self.key)
        language = chooseLanguage(chosen: choice, preferred: Locale.preferredLanguages)
    }

    @MainActor
    func choose(_ tag: String?) {
        choice = tag
        UserDefaults.standard.set(tag, forKey: Self.key)
        language = chooseLanguage(chosen: tag, preferred: Locale.preferredLanguages)
    }
}

/// Says a text in the language of the person. It is a literal with its values in braces, such as
/// `say("Forget {name}?", ["name": name])`, because a test reads the sources and compares them with
/// the other languages. A note behind ` | ` is never seen.
func say(_ text: String, _ values: [String: String] = [:]) -> String {
    _ = Words.shared.language
    return sayText(text: text, values: values)
}

/// The same for a number, which the texts call `count`.
func say(
    one: String, many: String, count: Int, _ values: [String: String] = [:]
) -> String {
    _ = Words.shared.language
    return sayTexts(one: one, many: many, count: UInt64(max(count, 0)), values: values)
}

/// Each language by its own name, so that a person finds theirs in any.
struct LanguagePicker: View {
    var body: some View {
        let words = Words.shared
        Picker(
            say("Language"),
            selection: Binding(get: { words.choice }, set: { words.choose($0) })
        ) {
            Text(say("Follow the system")).tag(String?.none)
            ForEach(languages(), id: \.tag) { Text(verbatim: $0.name).tag(String?.some($0.tag)) }
        }
    }
}
