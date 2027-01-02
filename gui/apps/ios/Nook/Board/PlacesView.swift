import SwiftUI

/// The projects in their groups, each with how much needs the person.
struct PlaceList: View {
    let computer: OpenComputer
    var onChoice: () -> Void = {}

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            ForEach(Array(computer.board.places.enumerated()), id: \.offset) { at, place in
                if at == 1 {
                    Text(say("Projects"))
                        .face(.medium, 13)
                        .foregroundStyle(Palette.dim)
                        .padding(.leading, 12)
                        .padding(.top, 20)
                        .padding(.bottom, 4)
                        .accessibilityAddTraits(.isHeader)
                }
                row(place)
            }
        }
    }

    private func row(_ place: PlaceView) -> some View {
        let isOpen = place.place == computer.board.place
        return Button {
            computer.show(place.place)
            onChoice()
        } label: {
            HStack(spacing: 10) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(place.name)
                        .face(.medium, 15)
                        .foregroundStyle(Palette.ink)
                        .lineLimit(1)
                    if let about = place.about {
                        Text(about)
                            .face(.regular, 13)
                            .foregroundStyle(Palette.yellow)
                    }
                }
                Spacer(minLength: 4)
                if place.works {
                    MarkView(symbol: "▸", turns: true, tone: .works, size: 11)
                }
                if place.needsYou > 0 {
                    Text(verbatim: "\(place.needsYou)")
                        .face(.monoBold, 13)
                        .foregroundStyle(Palette.yellow)
                }
            }
            .padding(.leading, place.isUnder ? 30 : 12)
            .padding(.trailing, 12)
            .frame(minHeight: 44)
            .background(isOpen ? Palette.pick : .clear, in: .rect(cornerRadius: 8))
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(
            [place.name, place.about, say(one: "{count} needs you", many: "{count} need you", count: Int(place.needsYou))]
                .compactMap { $0 }.joined(separator: ", ")
        )
        .accessibilityAddTraits(isOpen ? [.isButton, .isSelected] : .isButton)
    }
}

struct PlacesView: View {
    @Environment(\.dismiss) private var dismiss
    let computer: OpenComputer

    var body: some View {
        ScrollView {
            PlaceList(computer: computer) { dismiss() }
                .padding(14)
                .padding(.top, 10)
        }
        .background(Palette.rail)
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
    }
}

/// Tasks that are merged, dropped, or cleaned.
struct ClosedView: View {
    @Environment(\.dismiss) private var dismiss
    let computer: OpenComputer
    @State private var cards: [CardView] = []

    var body: some View {
        VStack(spacing: 0) {
            SheetHead(title: computer.board.closedTitle) { dismiss() }
                .padding(.horizontal, 16)
                .padding(.vertical, 12)
            ScrollView {
                LazyVStack(spacing: 10) {
                    if cards.isEmpty {
                        Text(say("No closed tasks."))
                            .face(.regular, 15)
                            .foregroundStyle(Palette.dim)
                            .padding(.top, 48)
                    }
                    ForEach(cards, id: \.key) { card in
                        Button {
                            dismiss()
                            computer.openTask(card.project, card.number)
                        } label: {
                            RowFace(card: card)
                        }
                        .buttonStyle(.plain)
                    }
                }
                .padding(12)
            }
        }
        .background(Palette.background)
        .task { cards = computer.core.closed(place: computer.board.place) }
    }
}
