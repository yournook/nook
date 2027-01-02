import Observation
import SwiftUI

/// The settings of this device beside those of the computer, which is asked for them each time.
@MainActor @Observable
final class Taking {
    struct Found: Identifiable {
        let id = UUID()
        let view: TakeOver
    }

    var found: Found?
    private(set) var problem: String?
    private(set) var isLooking = false

    func look(at computer: OpenComputer) {
        guard !isLooking else { return }
        (isLooking, problem) = (true, nil)
        let (core, own) = (computer.core, OwnSettings.now)
        Task {
            do {
                found = Found(view: try await offMain { try core.settingsToTake(own: own) })
            } catch {
                problem = error.says
            }
            isLooking = false
        }
    }
}

/// What would change, before it does.
struct TakeOverSheet: View {
    @Environment(\.dismiss) private var dismiss
    let computer: OpenComputer
    let found: Taking.Found

    var body: some View {
        FittedSheet {
            VStack(alignment: .leading, spacing: 14) {
                Text(computer.board.takeOver ?? say("Take over"))
                    .face(.semibold, 20)
                    .foregroundStyle(Palette.ink)
                    .accessibilityAddTraits(.isHeader)
                Text(found.view.says).face(.regular, 15).foregroundStyle(Palette.body)
                ForEach(found.view.changes, id: \.name) { change in
                    VStack(alignment: .leading, spacing: 2) {
                        Text(change.name).face(.regular, 14).foregroundStyle(Palette.dim)
                        Flow(gap: 8) {
                            Text(change.old).foregroundStyle(Palette.muted)
                            Text(verbatim: "→").foregroundStyle(Palette.dim)
                            Text(change.new).foregroundStyle(Palette.ink)
                        }
                        .face(.medium, 16)
                    }
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel(change.name)
                    .accessibilityValue("\(change.old) → \(change.new)")
                }
            }
        } buttons: {
            if found.view.changes.isEmpty {
                Button(say("Close")) { dismiss() }.buttonStyle(WideButton())
            } else {
                Button(say("Cancel")) { dismiss() }.buttonStyle(WideButton())
                Button(say("Take over")) {
                    found.view.then.keep()
                    dismiss()
                }
                .buttonStyle(WideButton(weight: .strong))
            }
        }
    }
}

@MainActor
private extension OwnSettings {
    static var now: OwnSettings {
        let kept = UserDefaults.standard
        let appearance = kept.string(forKey: Appearance.key).flatMap(Appearance.init)
        return OwnSettings(
            language: Words.shared.choice, shade: (appearance ?? .system).shade,
            moves: kept.object(forKey: Motion.key) as? Bool ?? true
        )
    }

    func keep() {
        UserDefaults.standard.set(Appearance(shade).rawValue, forKey: Appearance.key)
        UserDefaults.standard.set(moves, forKey: Motion.key)
        if language != Words.shared.choice { Words.shared.choose(language) }
    }
}

private extension Appearance {
    init(_ shade: Shade) {
        self = switch shade {
        case .system: .system
        case .light: .light
        case .dark: .dark
        }
    }

    var shade: Shade {
        switch self {
        case .system: .system
        case .light: .light
        case .dark: .dark
        }
    }
}
