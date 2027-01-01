import SwiftUI

struct ComputersView: View {
    @Environment(Home.self) private var home
    @Environment(\.dismiss) private var dismiss
    @State private var toForget: KnownComputer?

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                SheetHead(title: say("Computers")) { dismiss() }
                VStack(spacing: 8) {
                    ForEach(home.computers) { computer in
                        row(computer)
                    }
                }
                Text(say("Add a computer"))
                    .face(.semibold, 16)
                    .foregroundStyle(Palette.ink)
                AddComputer()
            }
            .padding(20)
        }
        .background(Palette.background)
        .confirmationDialog(
            say("Forget {name}?", ["name": toForget?.name ?? ""]),
            isPresented: Binding(get: { toForget != nil }, set: { if !$0 { toForget = nil } }),
            titleVisibility: .visible,
            presenting: toForget
        ) { computer in
            Button(say("Forget"), role: .destructive) { home.forget(computer.id) }
        } message: { _ in
            Text(say("To come back, you need a new code. Remove this device on the computer too, so that it cannot connect anymore."))
        }
    }

    private func row(_ computer: KnownComputer) -> some View {
        let isOpen = computer.id == home.open?.id
        return HStack(spacing: 0) {
            Button {
                home.select(computer.id)
                dismiss()
            } label: {
                Text(computer.name)
                    .face(.semibold, 16)
                    .foregroundStyle(Palette.ink)
                    .frame(maxWidth: .infinity, minHeight: 36, alignment: .leading)
                    .contentShape(.rect)
            }
            .buttonStyle(.plain)
            .accessibilityAddTraits(isOpen ? .isSelected : [])
            SquareButton(symbol: "trash", label: say("Forget {name}", ["name": computer.name])) { toForget = computer }
        }
        .padding(.leading, 14)
        .padding(.trailing, 6)
        .padding(.vertical, 8)
        .background(isOpen ? Palette.chosen : Palette.card, in: .rect(cornerRadius: 10))
    }
}

struct SheetHead: View {
    let title: String
    let close: () -> Void

    var body: some View {
        HStack {
            Text(title)
                .face(.semibold, 20)
                .foregroundStyle(Palette.ink)
                .accessibilityAddTraits(.isHeader)
            Spacer()
            SquareButton(symbol: "xmark", label: say("Close"), action: close)
        }
    }
}
