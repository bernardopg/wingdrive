import Foundation
import AppKit
import SwiftRs

struct OpenWithApp: Codable {
    let id: String
    let name: String
    let icon: String?
    let isDefault: Bool

    enum CodingKeys: String, CodingKey {
        case id
        case name
        case icon
        case isDefault = "is_default"
    }
}

func encodeJSON<T: Encodable>(_ value: T, fallback: String) -> SRString {
    let json = (try? JSONEncoder().encode(value)) ?? Data()
    return SRString(String(data: json, encoding: .utf8) ?? fallback)
}

/// Opening a missing file reports the file, like Windows and Linux, instead of a
/// generic failure from Launch Services.
func fileExists(_ url: URL) -> Bool {
    FileManager.default.fileExists(atPath: url.path)
}

enum OpenResult: Codable {
    case success
    case fileNotFound(path: String)
    case appNotFound(appId: String)
    case permissionDenied(path: String)
    case platformError(message: String)
    
    enum CodingKeys: String, CodingKey {
        case status
        case path
        case appId = "app_id"
        case message
    }
    
    func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        
        switch self {
        case .success:
            try container.encode("success", forKey: .status)
        case .fileNotFound(let path):
            try container.encode("file_not_found", forKey: .status)
            try container.encode(path, forKey: .path)
        case .appNotFound(let appId):
            try container.encode("app_not_found", forKey: .status)
            try container.encode(appId, forKey: .appId)
        case .permissionDenied(let path):
            try container.encode("permission_denied", forKey: .status)
            try container.encode(path, forKey: .path)
        case .platformError(let message):
            try container.encode("platform_error", forKey: .status)
            try container.encode(message, forKey: .message)
        }
    }
    
    init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        let status = try container.decode(String.self, forKey: .status)
        
        switch status {
        case "success":
            self = .success
        case "file_not_found":
            let path = try container.decode(String.self, forKey: .path)
            self = .fileNotFound(path: path)
        case "app_not_found":
            let appId = try container.decode(String.self, forKey: .appId)
            self = .appNotFound(appId: appId)
        case "permission_denied":
            let path = try container.decode(String.self, forKey: .path)
            self = .permissionDenied(path: path)
        case "platform_error":
            let message = try container.decode(String.self, forKey: .message)
            self = .platformError(message: message)
        default:
            throw DecodingError.dataCorruptedError(
                forKey: .status,
                in: container,
                debugDescription: "Unknown status: \(status)"
            )
        }
    }
}

@_cdecl("get_apps_for_path")
func getAppsForPath(path: SRString) -> SRString {
    let url = URL(fileURLWithPath: path.toString())

    // macOS 12+: Use modern API
    let appURLs: [URL]
    if #available(macOS 12.0, *) {
        appURLs = NSWorkspace.shared.urlsForApplications(toOpen: url)
    } else {
        // Fallback for older macOS
        appURLs = getAppsLegacy(for: url)
    }
    // The app a double click opens the file with.
    let defaultAppURL = NSWorkspace.shared.urlForApplication(toOpen: url)?.standardizedFileURL

    // Filter to standard app directories
    // /Applications/ - user/admin installed apps
    // /System/Applications/ - system apps (macOS 10.15+)
    // ~/Applications/ - user-specific apps
    // The default app is kept wherever it lives.
    let homeDir = FileManager.default.homeDirectoryForCurrentUser.path
    let validPrefixes = ["/Applications/", "/System/Applications/", "\(homeDir)/Applications/"]

    var seen = Set<String>()
    var apps: [OpenWithApp] = []
    for appURL in appURLs {
        let isDefault = appURL.standardizedFileURL == defaultAppURL
        guard isDefault || validPrefixes.contains(where: { appURL.path.hasPrefix($0) }),
              let bundle = Bundle(url: appURL),
              let bundleId = bundle.bundleIdentifier else {
            continue
        }
        // Launch Services lists every copy of an app; the bundle ID opens one of them.
        guard !seen.contains(bundleId) else {
            if isDefault, let index = apps.firstIndex(where: { $0.id == bundleId }) {
                let app = apps[index]
                apps[index] = OpenWithApp(id: app.id, name: app.name, icon: nil, isDefault: true)
            }
            continue
        }
        seen.insert(bundleId)
        let name = bundle.infoDictionary?["CFBundleDisplayName"] as? String
            ?? bundle.infoDictionary?["CFBundleName"] as? String
            ?? FileManager.default.displayName(atPath: appURL.path)
        apps.append(OpenWithApp(id: bundleId, name: name, icon: nil, isDefault: isDefault))
    }

    // The default first, then the others by name, as on Windows.
    apps.sort { lhs, rhs in
        if lhs.isDefault != rhs.isDefault {
            return lhs.isDefault
        }
        return lhs.name.localizedCaseInsensitiveCompare(rhs.name) == .orderedAscending
    }

    return encodeJSON(apps, fallback: "[]")
}

@_cdecl("open_path_with_default")
func openPathWithDefault(path: SRString) -> SRString {
    let url = URL(fileURLWithPath: path.toString())
    guard fileExists(url) else {
        return encodeJSON(OpenResult.fileNotFound(path: url.path), fallback: "{}")
    }

    let success = NSWorkspace.shared.open(url)
    let result = success
        ? OpenResult.success
        : OpenResult.platformError(message: "Failed to open file")

    return encodeJSON(result, fallback: "{}")
}

@_cdecl("open_path_with_app")
func openPathWithApp(path: SRString, appId: SRString) -> SRString {
    let fileURL = URL(fileURLWithPath: path.toString())
    let bundleId = appId.toString()

    guard let appURL = NSWorkspace.shared.urlForApplication(withBundleIdentifier: bundleId) else {
        return encodeJSON(OpenResult.appNotFound(appId: bundleId), fallback: "{}")
    }
    guard fileExists(fileURL) else {
        return encodeJSON(OpenResult.fileNotFound(path: fileURL.path), fallback: "{}")
    }

    return encodeJSON(open([fileURL], withApplicationAt: appURL), fallback: "{}")
}

@_cdecl("open_paths_with_app")
func openPathsWithApp(paths: SRString, appId: SRString) -> SRString {
    let pathStrings = paths.toString().split(separator: "\0")
    let fileURLs = pathStrings.map { URL(fileURLWithPath: String($0)) }
    let bundleId = appId.toString()

    guard let appURL = NSWorkspace.shared.urlForApplication(withBundleIdentifier: bundleId) else {
        let results = fileURLs.map { _ in OpenResult.appNotFound(appId: bundleId) }
        return encodeJSON(results, fallback: "[]")
    }

    // Missing files are reported one by one; the others open together in one launch.
    let existing = fileURLs.filter(fileExists)
    let openResult = existing.isEmpty ? OpenResult.success : open(existing, withApplicationAt: appURL)

    let results = fileURLs.map { url in
        fileExists(url) ? openResult : OpenResult.fileNotFound(path: url.path)
    }
    return encodeJSON(results, fallback: "[]")
}

/// Opens the files in the app and waits up to 5 seconds for Launch Services to answer.
func open(_ fileURLs: [URL], withApplicationAt appURL: URL) -> OpenResult {
    let config = NSWorkspace.OpenConfiguration()
    var openResult = OpenResult.success
    let semaphore = DispatchSemaphore(value: 0)

    NSWorkspace.shared.open(fileURLs, withApplicationAt: appURL, configuration: config) { _, error in
        if let error = error {
            openResult = OpenResult.platformError(message: error.localizedDescription)
        }
        semaphore.signal()
    }

    // Wait for completion with timeout
    let timeoutResult = semaphore.wait(timeout: .now() + 5)
    if timeoutResult == .timedOut {
        openResult = OpenResult.platformError(message: "Operation timed out after 5 seconds")
    }
    return openResult
}

func getAppsLegacy(for url: URL) -> [URL] {
    // Legacy implementation for macOS < 12
    // For now, return empty array - can implement LSCopyAllRoleHandlersForContentType if needed
    return []
}
