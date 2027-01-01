import SwiftUI

struct WelcomeView: View {
    var body: some View {
        VStack(spacing: 28) {
            Spacer()
            VStack(spacing: 10) {
                Text("nook")
                    .face(.semibold, 34)
                    .foregroundStyle(Palette.ink)
                Text("Connect to your computer to see what your agents do and what needs you.")
                    .face(.regular, 16)
                    .foregroundStyle(Palette.muted)
                    .multilineTextAlignment(.center)
            }
            Spacer()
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
    @Environment(\.dismiss) private var dismiss
    @State private var isScanning = false

    var body: some View {
        VStack(spacing: 12) {
            Text("In nook on the computer, open Devices and make a code. It works for 5 minutes.")
                .face(.regular, 14)
                .foregroundStyle(Palette.dim)
                .multilineTextAlignment(.center)
            if CodeScanner.isPossible {
                Button("Scan the code") { isScanning = true }
                    .buttonStyle(WideButton(weight: .strong))
            }
            PasteButton(payloadType: String.self) { texts in
                guard let text = texts.first else { return }
                receive(text)
            }
            .buttonBorderShape(.roundedRectangle(radius: 9))
            .tint(Palette.dim)
            .accessibilityLabel("Paste the link")
        }
        .fullScreenCover(isPresented: $isScanning) {
            ScanView { code in
                isScanning = false
                receive(code)
            }
        }
    }

    private func receive(_ link: String) {
        // The question is over the first screen, so that only one sheet is open.
        dismiss()
        Task {
            try? await Task.sleep(for: .milliseconds(600))
            home.receive(link)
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
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                Text("Connect to \(pending.invite.computer)?")
                    .face(.semibold, 22)
                    .foregroundStyle(Palette.ink)
                VStack(alignment: .leading, spacing: 4) {
                    Text(pending.invite.rights)
                        .face(.semibold, 16)
                        .foregroundStyle(Palette.ink)
                    Text(pending.invite.explanation)
                        .face(.regular, 15)
                        .foregroundStyle(Palette.body)
                }
                VStack(alignment: .leading, spacing: 6) {
                    Text("Name of this device")
                        .face(.regular, 14)
                        .foregroundStyle(Palette.muted)
                    WritingField(prompt: "iPhone", text: $name, isOneLine: true)
                }
                Text("Go on only if you made this code yourself.")
                    .face(.regular, 14)
                    .foregroundStyle(Palette.dim)
                if let problem {
                    Notice(text: problem, tone: .stopped)
                }
                HStack(spacing: 10) {
                    Button("Cancel") { dismiss() }
                        .buttonStyle(WideButton())
                    Button(isConnecting ? "Connecting" : "Connect", action: connect)
                        .buttonStyle(WideButton(weight: .strong))
                        .disabled(isConnecting)
                }
            }
            .padding(20)
        }
        .background(Palette.background)
        .presentationDetents([.medium, .large])
        .interactiveDismissDisabled(isConnecting)
    }

    private func connect() {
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
