// Bridge to Apple's on-device Translation framework.
//
// Translation has no Objective-C or C API, so this file exposes a tiny C ABI
// that Rust calls (see src/translate.rs). Everything runs on-device; no text
// leaves the Mac. Requires macOS 26 at runtime; on older systems every call
// answers STATUS_UNAVAILABLE.

import Foundation
import NaturalLanguage
import Translation

public typealias VegaTranslateCallback = @convention(c) (UInt64, Int32, UnsafePointer<CChar>?) -> Void

private let STATUS_OK: Int32 = 0
private let STATUS_NEEDS_DOWNLOAD: Int32 = 1
private let STATUS_UNSUPPORTED: Int32 = 2
private let STATUS_UNAVAILABLE: Int32 = 3
private let STATUS_ERROR: Int32 = 4

private func reply(_ callback: VegaTranslateCallback, _ id: UInt64, _ status: Int32, _ text: String) {
    text.withCString { callback(id, status, $0) }
}

private func detectLanguage(_ text: String) -> String? {
    let recognizer = NLLanguageRecognizer()
    recognizer.processString(text)
    return recognizer.dominantLanguage?.rawValue
}

private func base(_ code: String) -> String {
    String(code.split(whereSeparator: { $0 == "-" || $0 == "_" }).first ?? Substring(code)).lowercased()
}

private enum TranslateFailure: Error {
    case status(Int32)
}

@available(macOS 26.0, *)
private actor Translator {
    static let shared = Translator()

    private var sessions: [String: TranslationSession] = [:]
    private var statuses: [String: LanguageAvailability.Status] = [:]

    func translate(_ text: String, source: String, target: String) async throws -> String {
        let key = "\(source)>\(target)"
        if let session = sessions[key] {
            return try await session.translate(text).targetText
        }
        let from = Locale.Language(identifier: source)
        let to = Locale.Language(identifier: target)
        let status: LanguageAvailability.Status
        if let cached = statuses[key] {
            status = cached
        } else {
            status = await LanguageAvailability().status(from: from, to: to)
            if status != .supported {
                statuses[key] = status
            }
        }
        switch status {
        case .installed:
            let session = TranslationSession(installedSource: from, target: to)
            sessions[key] = session
            return try await session.translate(text).targetText
        case .supported:
            throw TranslateFailure.status(STATUS_NEEDS_DOWNLOAD)
        default:
            throw TranslateFailure.status(STATUS_UNSUPPORTED)
        }
    }

    func forget() {
        sessions.removeAll()
        statuses.removeAll()
    }
}

/// 1 when the running system can translate on-device.
@_cdecl("vega_translation_available")
public func vegaTranslationAvailable() -> Int32 {
    if #available(macOS 26.0, *) {
        return 1
    }
    return 0
}

/// Translates `text` and calls `callback(id, status, text)` on a background
/// thread. `source` may be empty to detect the language. On success `text` is
/// the translation; on STATUS_NEEDS_DOWNLOAD / STATUS_UNSUPPORTED it is
/// "source>target"; on STATUS_ERROR it is the error description.
@_cdecl("vega_translate")
public func vegaTranslate(
    _ id: UInt64,
    _ text: UnsafePointer<CChar>,
    _ source: UnsafePointer<CChar>,
    _ target: UnsafePointer<CChar>,
    _ callback: VegaTranslateCallback
) {
    let text = String(cString: text)
    var source = String(cString: source)
    let target = String(cString: target)
    guard #available(macOS 26.0, *) else {
        reply(callback, id, STATUS_UNAVAILABLE, "")
        return
    }
    if source.isEmpty {
        source = detectLanguage(text) ?? ""
    }
    if source.isEmpty {
        reply(callback, id, STATUS_ERROR, "could not detect the language")
        return
    }
    if base(source) == base(target) {
        reply(callback, id, STATUS_OK, text)
        return
    }
    let pair = "\(source)>\(target)"
    Task.detached {
        do {
            let result = try await Translator.shared.translate(text, source: source, target: target)
            reply(callback, id, STATUS_OK, result)
        } catch TranslateFailure.status(let status) {
            reply(callback, id, status, pair)
        } catch {
            reply(callback, id, STATUS_ERROR, error.localizedDescription)
        }
    }
}

/// Drops cached sessions, e.g. after the user installs a language pack.
@_cdecl("vega_translation_reset")
public func vegaTranslationReset() {
    guard #available(macOS 26.0, *) else { return }
    Task.detached { await Translator.shared.forget() }
}

/// The dominant language of `text` as a BCP 47 code, or NULL. Free the
/// result with `vega_free_string`.
@_cdecl("vega_detect_language")
public func vegaDetectLanguage(_ text: UnsafePointer<CChar>) -> UnsafeMutablePointer<CChar>? {
    guard let code = detectLanguage(String(cString: text)) else { return nil }
    return strdup(code)
}

@_cdecl("vega_free_string")
public func vegaFreeString(_ s: UnsafeMutablePointer<CChar>?) {
    free(s)
}
