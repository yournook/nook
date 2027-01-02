import SwiftUI

/// Goes back to the newest.
struct LatestButton: View {
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Label(say("Latest"), systemImage: "arrow.down")
                .face(.medium, 14)
                .foregroundStyle(Palette.onInk)
                .padding(.horizontal, 14)
                .frame(minHeight: 44)
                .background(Palette.ink, in: .capsule)
        }
        .buttonStyle(.plain)
        .padding(12)
    }
}
