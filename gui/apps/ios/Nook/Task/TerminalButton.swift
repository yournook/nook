import SwiftUI

/// Opens the terminal in the worktree of the task, and says whether it is open.
struct TerminalButton: View {
    let computer: OpenComputer
    let card: CardView
    let terminal: TerminalOffer

    var body: some View {
        Button { computer.openTerminal(card.project, card.number) } label: {
            Label(terminal.isOpen ?? terminal.name, systemImage: "terminal")
                .face(.regular, 14)
                .foregroundStyle(terminal.isOpen == nil ? Palette.muted : Palette.ink)
                .frame(minHeight: 40)
                .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(terminal.name)
        .accessibilityValue(terminal.isOpen ?? "")
    }
}
