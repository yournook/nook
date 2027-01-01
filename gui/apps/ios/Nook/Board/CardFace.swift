import SwiftUI

/// A task with why it needs the person, and how far it came.
struct CardFace: View {
    let card: CardView
    var isChosen = false

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            Text(card.title)
                .face(.regular, 16)
                .foregroundStyle(Palette.ink)
                .lineLimit(3)
                .multilineTextAlignment(.leading)
            HStack(alignment: .firstTextBaseline, spacing: 7) {
                MarkView(symbol: card.symbol, turns: card.turns, tone: card.tone)
                Text(verbatim: "\(card.number)")
                    .face(.monoMedium, 12.5)
                    .foregroundStyle(Palette.body)
                Text(card.reason)
                    .face(.regular, 14)
                    .foregroundStyle(reasonColor)
                    .lineLimit(1)
                if card.others > 0 {
                    Text(verbatim: "+\(card.others)")
                        .face(.monoBold, 12)
                        .foregroundStyle(Palette.body)
                }
                Spacer(minLength: 4)
                Text(card.age)
                    .face(.regular, 13)
                    .foregroundStyle(Palette.dim)
                    .layoutPriority(1)
            }
            Flow(gap: 8, rowGap: 3) {
                ForEach(card.stages, id: \.name) { stage in
                    HStack(spacing: 1) {
                        MarkView(symbol: stage.symbol, turns: stage.turns, tone: stage.tone, size: 11)
                        Text(stage.name)
                            .face(.monoMedium, 11)
                            .foregroundStyle(stage.tone.color)
                    }
                }
                if let issue = card.issue {
                    Text(verbatim: say("Issue #{number}", ["number": "\(issue)"]))
                        .face(.monoMedium, 11)
                        .foregroundStyle(Palette.body)
                }
            }
            if let name = card.projectName {
                Text(name)
                    .face(.regular, 13)
                    .foregroundStyle(Palette.dim)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 16)
        .padding(.top, 14)
        .padding(.bottom, 15)
        .background(isChosen ? Palette.chosen : Palette.card, in: .rect(cornerRadius: 10))
        .contentShape(.rect)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(card.spoken)
    }

    private var reasonColor: Color {
        if card.tone == .stopped { return Palette.red }
        return card.needsYou ? Palette.body : Palette.muted
    }
}

/// A task in a list that is only looked over.
struct RowFace: View {
    let card: CardView

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            MarkView(symbol: card.symbol, turns: card.turns, tone: card.tone)
                .frame(width: 24, alignment: .leading)
            VStack(alignment: .leading, spacing: 3) {
                Text(card.title)
                    .face(.regular, 16)
                    .foregroundStyle(Palette.ink)
                    .lineLimit(1)
                Text(card.projectName.map { "\($0) · \(card.reason)" } ?? card.reason)
                    .face(.regular, 14)
                    .foregroundStyle(Palette.dim)
                    .lineLimit(1)
            }
            Spacer(minLength: 4)
            VStack(alignment: .trailing, spacing: 6) {
                Text(verbatim: "\(card.number)")
                Text(card.age)
            }
            .face(.mono, 12)
            .foregroundStyle(Palette.dim)
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 13)
        .background(Palette.card, in: .rect(cornerRadius: 10))
        .contentShape(.rect)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(card.spoken)
    }
}

extension CardView {
    var spoken: String {
        let others = others > 0 ? ", " + say("and {count} more", ["count": "\(others)"]) : ""
        let parts = [title, say("task {id}", ["id": "\(number)"]), projectName, reason + others, age]
        return parts.compactMap { $0 }.joined(separator: ", ")
    }
}
