import SwiftUI

@main
struct NookApp: App {
    @State private var home = Home()

    var body: some Scene {
        WindowGroup {
            RootView()
                .environment(home)
        }
    }
}

struct RootView: View {
    @Environment(Home.self) private var home
    @Environment(\.scenePhase) private var phase
    @AppStorage(Appearance.key) private var appearance = Appearance.system
    @State private var wasAway = false

    var body: some View {
        @Bindable var home = home
        Group {
            if let open = home.open {
                ComputerView(computer: open).id(open.id)
            } else {
                WelcomeView()
            }
        }
        .background(Palette.background)
        .tint(Palette.ink)
        .onOpenURL { home.receive($0.absoluteString) }
        .sheet(item: $home.pending) { InviteView(pending: $0) }
        .alert(
            "That did not work",
            isPresented: Binding(get: { home.problem != nil }, set: { if !$0 { home.problem = nil } })
        ) {
            Button("OK") {}
        } message: {
            Text(home.problem ?? "")
        }
        .onChange(of: appearance, initial: true) { appearance.apply() }
        .onChange(of: phase) { _, phase in
            switch phase {
            case .background: wasAway = true
            case .active where wasAway:
                wasAway = false
                home.open?.comeBack()
            default: break
            }
        }
    }
}
