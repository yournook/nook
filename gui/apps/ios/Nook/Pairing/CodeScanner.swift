import AVFoundation
import SwiftUI

struct ScanView: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.openURL) private var openURL
    @State private var isAllowed: Bool?
    let onCode: (String) -> Void

    var body: some View {
        ZStack(alignment: .topTrailing) {
            Color.black.ignoresSafeArea()
            switch isAllowed {
            case true?:
                CodeScanner(onCode: onCode).ignoresSafeArea()
            case false?:
                VStack(spacing: 16) {
                    Text(say("nook may not use the camera. Allow it in Settings, or paste the link."))
                        .face(.regular, 16)
                        .foregroundStyle(.white)
                        .multilineTextAlignment(.center)
                    Button(say("Open Settings")) {
                        openURL(URL(string: UIApplication.openSettingsURLString)!)
                    }
                    .buttonStyle(WideButton(fills: false))
                }
                .padding(32)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            case nil:
                EmptyView()
            }
            SquareButton(symbol: "xmark", label: say("Close")) { dismiss() }
                .padding(12)
        }
        .task { isAllowed = await AVCaptureDevice.requestAccess(for: .video) }
    }
}

struct CodeScanner: UIViewControllerRepresentable {
    static var isPossible: Bool { AVCaptureDevice.default(for: .video) != nil }

    let onCode: (String) -> Void

    func makeUIViewController(context: Context) -> ScannerController {
        ScannerController(onCode: onCode)
    }

    func updateUIViewController(_ controller: ScannerController, context: Context) {}
}

final class ScannerController: UIViewController, AVCaptureMetadataOutputObjectsDelegate {
    private let session = AVCaptureSession()
    private let queue = DispatchQueue(label: "dev.yournook.nook.camera")
    private var preview: AVCaptureVideoPreviewLayer?
    private let onCode: (String) -> Void
    private var isDone = false

    init(onCode: @escaping (String) -> Void) {
        self.onCode = onCode
        super.init(nibName: nil, bundle: nil)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("it is not in a storyboard") }

    override func viewDidLoad() {
        super.viewDidLoad()
        let output = AVCaptureMetadataOutput()
        guard let camera = AVCaptureDevice.default(for: .video),
              let input = try? AVCaptureDeviceInput(device: camera),
              session.canAddInput(input), session.canAddOutput(output)
        else { return }
        session.addInput(input)
        session.addOutput(output)
        output.setMetadataObjectsDelegate(self, queue: .main)
        output.metadataObjectTypes = [.qr]
        let preview = AVCaptureVideoPreviewLayer(session: session)
        preview.videoGravity = .resizeAspectFill
        view.layer.addSublayer(preview)
        self.preview = preview
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        preview?.frame = view.bounds
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        let session = UncheckedSession(session)
        queue.async { session.value.startRunning() }
    }

    override func viewDidDisappear(_ animated: Bool) {
        super.viewDidDisappear(animated)
        let session = UncheckedSession(session)
        queue.async { session.value.stopRunning() }
    }

    nonisolated func metadataOutput(
        _ output: AVCaptureMetadataOutput, didOutput objects: [AVMetadataObject],
        from connection: AVCaptureConnection
    ) {
        let codes = objects.compactMap { ($0 as? AVMetadataMachineReadableCodeObject)?.stringValue }
        // Another code can be in the picture too.
        guard let code = codes.first(where: { $0.hasPrefix("nook://") }) else { return }
        MainActor.assumeIsolated {
            guard !isDone else { return }
            isDone = true
            onCode(code)
        }
    }
}

/// Starting and stopping a session is allowed on any thread, and both wait for the camera.
private struct UncheckedSession: @unchecked Sendable {
    let value: AVCaptureSession
    init(_ value: AVCaptureSession) { self.value = value }
}
