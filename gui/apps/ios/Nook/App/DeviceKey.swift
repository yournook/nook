import Foundation
import Security

/// The key by which computers know this device. It is only in the Keychain, and never leaves the
/// device, not even in a backup.
enum DeviceKey {
    struct Failure: LocalizedError {
        let status: OSStatus
        var errorDescription: String? {
            let why = SecCopyErrorMessageString(status, nil) as String? ?? "error \(status)"
            return say(
                "The Keychain of this device did not answer: {why} Unlock the device and try again.",
                ["why": why]
            )
        }
    }

    private static var place: [CFString: Any] { [
        kSecClass: kSecClassGenericPassword,
        kSecAttrService: "dev.yournook.nook.device",
        kSecAttrAccount: "key",
    ] }

    static func load() throws -> Data {
        if let key = try stored() { return key }
        let key = try newKey()
        let new = place.merging([
            kSecAttrAccessible: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
            kSecValueData: key,
        ]) { _, new in new }
        let status = SecItemAdd(new as CFDictionary, nil)
        guard status == errSecSuccess else { throw Failure(status: status) }
        return key
    }

    /// `nil` only if there is none. Another failure must not lead to a new key, because every
    /// computer would have to be paired again.
    private static func stored() throws -> Data? {
        let query = place.merging([kSecReturnData: true]) { _, new in new }
        var found: CFTypeRef?
        let status = SecItemCopyMatching(query as CFDictionary, &found)
        switch status {
        case errSecSuccess: return found as? Data
        case errSecItemNotFound: return nil
        default: throw Failure(status: status)
        }
    }
}
