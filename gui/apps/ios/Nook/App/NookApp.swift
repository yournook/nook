import SwiftUI

@main
struct NookApp: App {
    @State private var home: Home

    init() {
        // Before the first text is asked for.
        _ = Words.shared
        _home = State(initialValue: Home())
    }

    var body: some Scene {
        WindowGroup {
            RootView()
                .environment(home)
        }
    }
}

@MainActor
private func notices(_ name: Notification.Name) -> NotificationCenter.Publisher {
    NotificationCenter.default.publisher(for: name)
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
                ComputerView(computer: open).id("\(open.id) \(home.closings)")
            } else {
                WelcomeView()
            }
        }
        .background(Palette.background)
        .tint(Palette.ink)
        .onOpenURL { home.receive($0.absoluteString) }
        .sheet(item: $home.pending) { InviteView(pending: $0) }
        .alert(
            say("That did not work"),
            isPresented: Binding(get: { home.problem != nil }, set: { if !$0 { home.problem = nil } })
        ) {
            Button("OK") {}
        } message: {
            Text(home.problem ?? "")
        }
        .onChange(of: appearance, initial: true) { appearance.apply() }
        .onChange(of: Words.shared.language) { home.open?.sayAnew() }
        .onChange(of: phase) { _, phase in
            if phase == .active { home.openChosen() }
            switch phase {
            case .background:
                wasAway = true
                home.open?.leave()
            case .active where wasAway:
                wasAway = false
                home.open?.comeBack()
            default: break
            }
        }
        .onReceive(notices(UIApplication.didEnterBackgroundNotification)) { _ in Screen.cover() }
        .onReceive(notices(UIApplication.willEnterForegroundNotification)) { _ in Screen.uncover() }
    }
}
