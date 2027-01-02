import SwiftUI

/// Whether the marks of what works turn. The person can turn that off for this app, or for the whole
/// device.
enum Motion {
    /// Where it is kept.
    static let key = "motion"
}

struct MotionToggle: View {
    @AppStorage(Motion.key) private var moves = true

    var body: some View {
        Toggle(isOn: $moves) {
            VStack(alignment: .leading, spacing: 2) {
                Text(say("Moving marks")).face(.regular, 16).foregroundStyle(Palette.ink)
                Text(say("The mark of what works turns"))
                    .face(.regular, 14)
                    .foregroundStyle(Palette.dim)
            }
        }
        .tint(Palette.green)
    }
}
