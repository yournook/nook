import SwiftUI

struct WelcomeView: View {
    @Environment(Home.self) private var home

    var body: some View {
        VStack(spacing: 28) {
            Spacer()
            VStack(spacing: 10) {
                Text("nook")
                    .face(.semibold, 34)
                    .foregroundStyle(Palette.ink)
                Text(say("Connect to your computer to see what your agents do and what needs you."))
                    .face(.regular, 16)
                    .foregroundStyle(Palette.muted)
                    .multilineTextAlignment(.center)
            }
            Spacer()
            if let why = home.cannotOpen {
                VStack(spacing: 12) {
                    Notice(text: why, tone: .stopped)
                    Button(say("Try again")) { home.openChosen() }
                        .buttonStyle(WideButton(weight: .strong))
                }
            }
            AddComputer()
        }
        .padding(24)
        .frame(maxWidth: 460)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Palette.background)
    }
}

/// The ways to a code: the camera, or what was copied. A link also opens the app by itself.
struct AddComputer: View {
    @Environment(Home.self) private var home
    @State private var isScanning = false

    var body: some View {
        VStack(spacing: 12) {
            Text(say("In nook on the computer, open Devices and make a code. It works for 5 minutes."))
                .face(.regular, 14)
                .foregroundStyle(Palette.dim)
                .multilineTextAlignment(.center)
            if CodeScanner.isPossible {
                Button(say("Scan the code")) { isScanning = true }
                    .buttonStyle(WideButton(weight: .strong))
            }
            PasteButton(payloadType: String.self) { texts in
                guard let text = texts.first else { return }
                home.receive(text)
            }
            .buttonBorderShape(.roundedRectangle(radius: 9))
            .tint(Palette.dim)
            .accessibilityLabel(say("Paste the link"))
        }
        .fullScreenCover(isPresented: $isScanning) {
            ScanView { code in
                isScanning = false
                home.receive(code)
            }
        }
    }

}

struct InviteView: View {
    @Environment(Home.self) private var home
    @Environment(\.dismiss) private var dismiss
    let pending: PendingInvite
    @State private var name = UIDevice.current.name
    @State private var isConnecting = false
    @State private var problem: String?

    var body: some View {
        FittedSheet(problem: problem) {
            VStack(alignment: .leading, spacing: 18) {
                Text(say("Connect to {computer}?", ["computer": pending.invite.computer]))
                    .face(.semibold, 22)
                    .foregroundStyle(Palette.ink)
                VStack(alignment: .leading, spacing: 6) {
                    Text(say("Name of this device"))
                        .face(.regular, 14)
                        .foregroundStyle(Palette.muted)
                    WritingField(
                        prompt: "iPhone", name: say("Name of this device"), text: $name, isOneLine: true
                    )
                }
                Text(say("Go on only if you made this code yourself."))
                    .face(.regular, 14)
                    .foregroundStyle(Palette.dim)
            }
        } buttons: {
            Button(isConnecting ? say("Close") : say("Cancel")) { dismiss() }
                .buttonStyle(WideButton())
            Button(isConnecting ? say("Connecting") : say("Connect"), action: connect)
                .buttonStyle(WideButton(weight: .strong))
                .disabled(isConnecting)
        }
        .interactiveDismissDisabled(isConnecting)
    }

    private func connect() {
        guard !isConnecting else { return }
        isConnecting = true
        problem = nil
        Task {
            do {
                try await home.accept(pending, deviceName: name)
                dismiss()
            } catch {
                problem = error.says
            }
            isConnecting = false
        }
    }
}
