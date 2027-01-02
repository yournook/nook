import SwiftUI

/// What the person chooses on this device.
struct SettingsView: View {
    @Environment(\.dismiss) private var dismiss
    let computer: OpenComputer
    @State private var taking = Taking()

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                SheetHead(title: say("Settings | of nook")) { dismiss() }
                VStack(spacing: 0) {
                    row(say("Language")) { LanguagePicker() }
                    Divider()
                    row(say("Appearance")) { AppearancePicker() }
                    Divider()
                    MotionToggle().padding(.vertical, 10)
                }
                .padding(.horizontal, 14)
                .background(Palette.card, in: .rect(cornerRadius: 10))
                if let name = computer.board.takeOver {
                    Button(name) { taking.look(at: computer) }
                        .buttonStyle(WideButton())
                        .disabled(taking.isLooking)
                }
                if let problem = taking.problem { Notice(text: problem, tone: .stopped) }
            }
            .padding(20)
        }
        .background(Palette.background)
        .sheet(item: $taking.found) { TakeOverSheet(computer: computer, found: $0) }
    }

    /// With large text, the choice is below its name.
    private func row(_ name: String, @ViewBuilder picker: () -> some View) -> some View {
        let picker = picker().labelsHidden().pickerStyle(.menu).tint(Palette.body)
        let title = Text(name).face(.regular, 16).foregroundStyle(Palette.ink)
        return ViewThatFits(in: .horizontal) {
            HStack {
                title.lineLimit(1)
                Spacer(minLength: 12)
                picker.fixedSize()
            }
            VStack(alignment: .leading, spacing: 0) {
                title
                picker
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .frame(minHeight: 52)
    }
}
