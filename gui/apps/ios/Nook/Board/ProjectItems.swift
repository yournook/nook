import SwiftUI

/// What the menu has for a single project.
struct ProjectItems: View {
    let computer: OpenComputer

    var body: some View {
        if let terminal = computer.board.terminal {
            Button { computer.openTerminal() } label: {
                Label(terminal.name, systemImage: "terminal")
                Text(terminal.isOpen ?? say("Your shell, in the clone of the project"))
            }
        }
        if let base = computer.board.base {
            Button { computer.updateBase() } label: {
                Label(base.name, systemImage: "arrow.down.to.line")
                Text(base.does)
            }
        }
    }
}
